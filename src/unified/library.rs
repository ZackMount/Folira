use super::SearchState;
use fs_query::{
    lint::{self, LintReport},
    parser::{self, Options, ParseError},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};
use ui_kit::theme::TreemapCategory as Category;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FilterId {
    All,
    Applications,
    Documents,
    Images,
    Audio,
    Videos,
    Archives,
    Folders,
    Custom(u64),
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Definition {
    pub id: FilterId,
    pub name: String,
    pub expression: String,
}
impl FilterId {
    fn builtin(self) -> Definition {
        let ext = |category: Category| format!("ext:{}", category.default_extensions().join(";"));
        let (name, expression) = match self {
            Self::All => ("All", String::new()),
            Self::Applications => ("Applications", "folder: *.app".into()),
            Self::Documents => ("Documents", ext(Category::Document)),
            Self::Images => ("Images", ext(Category::Image)),
            Self::Audio => ("Audio", ext(Category::Audio)),
            Self::Videos => ("Videos", ext(Category::Video)),
            Self::Archives => ("Archives", ext(Category::Archive)),
            Self::Folders => ("Folders", "folder:".into()),
            Self::Custom(_) => unreachable!(),
        };
        Definition {
            id: self,
            name: name.into(),
            expression,
        }
    }
    pub fn defaults() -> Vec<Definition> {
        [
            Self::All,
            Self::Applications,
            Self::Documents,
            Self::Images,
            Self::Audio,
            Self::Videos,
            Self::Archives,
            Self::Folders,
        ]
        .map(Self::builtin)
        .into()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: u64,
    pub name: String,
    pub state: SearchState,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterStatus {
    All,
    Current,
    Changed,
    Deleted,
    Invalid,
}
#[derive(Debug)]
pub enum Edit {
    CreateFilter { name: String, expression: String },
    UpdateFilter(Definition),
    DeleteFilter(FilterId),
    MoveFilter(FilterId, usize),
    ResetBuiltins,
    Record(SearchState),
    DeleteHistory(usize),
    ClearHistory,
    History { enabled: bool, limit: usize },
    CreateBookmark { name: String, state: SearchState },
    UpdateBookmark(u64, SearchState),
    RenameBookmark(u64, String),
    DeleteBookmark(u64),
    MoveBookmark(u64, usize),
}
#[derive(Debug)]
pub enum EditError {
    InvalidName,
    InvalidExpression(ParseError),
    Lint(LintReport),
    InvalidIndex,
    Reserved,
    IdExhausted,
    Write(io::Error),
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    version: u32,
    next: u64,
    filters: Vec<Definition>,
    history: Vec<SearchState>,
    bookmarks: Vec<Bookmark>,
    recording: bool,
    limit: usize,
}
impl Default for Library {
    fn default() -> Self {
        Self {
            version: 1,
            next: 1,
            filters: FilterId::defaults(),
            history: vec![],
            bookmarks: vec![],
            recording: true,
            limit: 100,
        }
    }
}

#[must_use]
pub fn diagnose(expression: &str) -> LintReport {
    lint::lint(expression, Options::default())
}

fn validate_name(name: &str) -> Result<(), EditError> {
    if name.trim().is_empty() {
        return Err(EditError::InvalidName);
    }
    Ok(())
}
fn validate_filter(f: &Definition) -> Result<(), EditError> {
    validate_name(&f.name)?;
    if f.id == FilterId::All && !f.expression.is_empty() {
        return Err(EditError::Reserved);
    }
    parser::parse(&f.expression).map_err(EditError::InvalidExpression)?;
    let report = diagnose(&f.expression);
    if report.has_errors() {
        return Err(EditError::Lint(report));
    }
    Ok(())
}
fn position<T>(items: &[T], test: impl Fn(&T) -> bool) -> Result<usize, EditError> {
    items.iter().position(test).ok_or(EditError::InvalidIndex)
}
fn reorder<T>(items: &mut Vec<T>, from: usize, to: usize) -> Result<(), EditError> {
    if to >= items.len() {
        return Err(EditError::InvalidIndex);
    }
    let moved = items.remove(from);
    items.insert(to, moved);
    Ok(())
}
impl Library {
    #[must_use]
    pub fn filters(&self) -> &[Definition] {
        &self.filters
    }
    #[must_use]
    pub fn history(&self) -> &[SearchState] {
        &self.history
    }
    #[must_use]
    pub fn bookmarks(&self) -> &[Bookmark] {
        &self.bookmarks
    }
    #[must_use]
    pub fn history_settings(&self) -> (bool, usize) {
        (self.recording, self.limit)
    }
    #[must_use]
    pub fn status(&self, state: &SearchState) -> FilterStatus {
        let Some(f) = &state.filter else {
            return FilterStatus::All;
        };
        if parser::parse(&f.expression).is_err() {
            return FilterStatus::Invalid;
        }
        match self.filters.iter().find(|d| d.id == f.id) {
            Some(d) if d == f => FilterStatus::Current,
            Some(_) => FilterStatus::Changed,
            None => FilterStatus::Deleted,
        }
    }
    /// # Errors
    /// Rejects missing or invalid definitions.
    pub fn activate(&self, state: &mut SearchState, id: FilterId) -> Result<(), EditError> {
        let active = &self.filters[self.filter_pos(id)?];
        validate_filter(active)?;
        state.filter = (id != FilterId::All).then(|| active.clone());
        Ok(())
    }
    /// # Errors
    /// Rejects an unknown bookmark ID.
    pub fn bookmark(&self, id: u64) -> Result<&SearchState, EditError> {
        Ok(&self.bookmarks[self.bookmark_pos(id)?].state)
    }
    fn bookmark_pos(&self, id: u64) -> Result<usize, EditError> {
        position(&self.bookmarks, |b| b.id == id)
    }
    fn filter_pos(&self, id: FilterId) -> Result<usize, EditError> {
        position(&self.filters, |d| d.id == id)
    }
    fn allocate(&mut self) -> Result<u64, EditError> {
        let id = self.next;
        self.next = id.checked_add(1).ok_or(EditError::IdExhausted)?;
        Ok(id)
    }
    fn edit(&mut self, change: Edit) -> Result<bool, EditError> {
        match change {
            Edit::CreateFilter { name, expression } => {
                let f = Definition {
                    id: FilterId::Custom(self.allocate()?),
                    name,
                    expression,
                };
                validate_filter(&f)?;
                self.filters.push(f);
            }
            Edit::UpdateFilter(f) => {
                let i = self.filter_pos(f.id)?;
                validate_filter(&f)?;
                self.filters[i] = f;
            }
            Edit::DeleteFilter(id) => {
                if id == FilterId::All {
                    return Err(EditError::Reserved);
                }
                let i = self.filter_pos(id)?;
                self.filters.remove(i);
            }
            Edit::MoveFilter(id, to) => {
                let i = self.filter_pos(id)?;
                reorder(&mut self.filters, i, to)?;
            }
            Edit::ResetBuiltins => {
                let mut defs = FilterId::defaults();
                defs.extend(
                    self.filters
                        .drain(..)
                        .filter(|d| matches!(d.id, FilterId::Custom(_))),
                );
                self.filters = defs;
            }
            Edit::Record(state) => {
                if !self.recording || self.limit == 0 || self.history.first() == Some(&state) {
                    return Ok(false);
                }
                self.history.retain(|s| s != &state);
                self.history.insert(0, state);
                self.history.truncate(self.limit);
            }
            Edit::DeleteHistory(i) => {
                if i >= self.history.len() {
                    return Err(EditError::InvalidIndex);
                }
                self.history.remove(i);
            }
            Edit::ClearHistory => self.history.clear(),
            Edit::History { enabled, limit } => {
                self.recording = enabled;
                self.limit = limit;
                if enabled {
                    self.history.truncate(limit);
                }
            }
            Edit::CreateBookmark { name, state } => {
                validate_name(&name)?;
                let id = self.allocate()?;
                self.bookmarks.push(Bookmark { id, name, state });
            }
            Edit::RenameBookmark(id, name) => {
                validate_name(&name)?;
                let i = self.bookmark_pos(id)?;
                self.bookmarks[i].name = name;
            }
            Edit::UpdateBookmark(id, state) => {
                let i = self.bookmark_pos(id)?;
                self.bookmarks[i].state = state;
            }
            Edit::DeleteBookmark(id) => {
                let i = self.bookmark_pos(id)?;
                self.bookmarks.remove(i);
            }
            Edit::MoveBookmark(id, to) => {
                let i = self.bookmark_pos(id)?;
                reorder(&mut self.bookmarks, i, to)?;
            }
        }
        Ok(true)
    }
    fn valid(&self) -> bool {
        let mut filters = HashSet::new();
        let mut ids = HashSet::new();
        let mut unique = |id| id > 0 && id < self.next && ids.insert(id);
        self.next > 0
            && self.filters.iter().all(|f| {
                filters.insert(f.id)
                    && match f.id {
                        FilterId::All => f.expression.is_empty(),
                        FilterId::Custom(id) => unique(id),
                        _ => true,
                    }
            })
            && filters.contains(&FilterId::All)
            && self.bookmarks.iter().all(|b| unique(b.id))
    }
}

#[derive(Debug)]
pub enum Recovery {
    Corrupt(PathBuf),
    Unreadable(io::ErrorKind),
    Unsupported(u32),
}
pub struct Store {
    path: PathBuf,
    library: Library,
    pub recovery: Option<Recovery>,
}
impl Store {
    #[must_use]
    pub fn open(home: &Path) -> Self {
        let path = home.join("Library/Application Support/Folira/search.json");
        let mut store = Self {
            path,
            library: Library::default(),
            recovery: None,
        };
        store.recovery = match fs::read(&store.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => Some(Recovery::Unreadable(e.kind())),
            Ok(data) => match serde_json::from_slice::<Library>(&data) {
                Ok(lib) if lib.version != 1 => Some(Recovery::Unsupported(lib.version)),
                Ok(lib) if lib.valid() => {
                    store.library = lib;
                    None
                }
                _ => {
                    let backup = store.path.with_extension("json.damaged");
                    match fs::hard_link(&store.path, &backup) {
                        Ok(()) => Some(Recovery::Corrupt(backup)),
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                            match fs::read(&backup) {
                                Ok(previous) if previous == data => Some(Recovery::Corrupt(backup)),
                                Ok(_) => Some(Recovery::Unreadable(e.kind())),
                                Err(read) => Some(Recovery::Unreadable(read.kind())),
                            }
                        }
                        Err(e) => Some(Recovery::Unreadable(e.kind())),
                    }
                }
            },
        };
        store
    }
    #[must_use]
    pub fn data(&self) -> &Library {
        &self.library
    }
    /// # Errors
    /// Reports invalid edits and persistence errors.
    pub fn apply(&mut self, change: Edit) -> Result<(), EditError> {
        if matches!(
            self.recovery,
            Some(Recovery::Unsupported(_) | Recovery::Unreadable(_))
        ) {
            return Err(EditError::Reserved);
        }
        let mut next = self.library.clone();
        if next.edit(change)? {
            self.save(&next).map_err(EditError::Write)?;
            self.library = next;
        }
        Ok(())
    }
    fn save(&self, next: &Library) -> io::Result<()> {
        let parent = self.path.parent().expect("support folder");
        fs::create_dir_all(parent)?;
        let file = tempfile::NamedTempFile::new_in(parent)?;
        let bytes = serde_json::to_vec(next)?;
        file.as_file().write_all_at(&bytes, 0)?;
        file.as_file().sync_all()?;
        file.persist(&self.path).map_err(|e| e.error)?;
        Ok(())
    }
}
use std::os::unix::fs::FileExt;
