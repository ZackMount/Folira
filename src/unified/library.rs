mod identity;
use super::SearchState;
mod presets;
use fs_query::{
    lint::{self, LintReport},
    parser::{self, Options, ParseError},
};
pub(crate) use identity::name_key;
pub use presets::{Cleanup, Definition, FilterId};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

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
    CreateFilter {
        name: String,
        expression: String,
    },
    UpdateFilter(Definition),
    DeleteFilter(FilterId),
    MoveFilter(FilterId, usize),
    ResetBuiltins,
    Record(SearchState),
    DeleteHistory(usize),
    ClearHistory,
    History {
        enabled: bool,
        limit: usize,
    },
    CreateBookmark {
        name: String,
        state: SearchState,
    },
    UpdateBookmark(u64, SearchState),
    ReplaceBookmark {
        id: u64,
        name: String,
        state: SearchState,
    },
    RenameBookmark(u64, String),
    DeleteBookmark(u64),
    MoveBookmark(u64, usize),
}
#[derive(Debug)]
pub enum EditError {
    InvalidName,
    DuplicateName,
    DuplicateFilter,
    DuplicateBookmark,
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
    #[serde(default = "first_id")]
    next: u64,
    #[serde(default = "FilterId::types")]
    filters: Vec<Definition>,
    #[serde(default)]
    cleanup_installed: bool,
    #[serde(skip)]
    by_expression: OnceLock<Arc<HashMap<String, usize>>>,
    history: Vec<SearchState>,
    #[serde(skip)]
    history_revision: u64,
    #[serde(skip)]
    filter_revision: u64,
    #[serde(skip)]
    revision: u64,
    bookmarks: Vec<Bookmark>,
    recording: bool,
    limit: usize,
}
const fn first_id() -> u64 {
    1
}
impl Default for Library {
    fn default() -> Self {
        Self {
            version: 1,
            next: first_id() + Cleanup::ALL.len() as u64,
            filters: FilterId::defaults(),
            cleanup_installed: true,
            by_expression: OnceLock::new(),
            history: vec![],
            history_revision: 0,
            filter_revision: 0,
            revision: 0,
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
    if f.id != FilterId::All && f.expression.trim().is_empty() {
        return Err(EditError::InvalidExpression(ParseError {
            offset: 0,
            message: "empty filter".into(),
        }));
    }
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
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }
    #[must_use]
    pub(crate) fn history_revision(&self) -> u64 {
        self.history_revision
    }
    #[must_use]
    pub(crate) fn filter_revision(&self) -> u64 {
        self.filter_revision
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
        // Replace only an entire matching predicate, never a component of
        // an unrelated query or a regular expression in the search box.
        if state.filter.is_none()
            && (self.inline_filter(state).is_some() || active.covers_conditions(&state.advanced))
        {
            if state.advanced.is_empty() {
                state.text.clear();
            } else {
                state.advanced.clear();
            }
        }
        // The original space cleanup shortcut included build directories.
        // Only set the initial mode for the unmodified template.
        if state.options.directories == Some(false) && active.opens_with_folders() {
            state.options.directories = None;
        }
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
    fn update_bookmark(
        &mut self,
        id: u64,
        name: Option<&str>,
        state: Option<SearchState>,
    ) -> Result<bool, EditError> {
        let i = self.bookmark_pos(id)?;
        let current = &self.bookmarks[i];
        let name = name.map(str::trim).filter(|&n| n != current.name);
        if let Some(name) = name {
            validate_name(name)?;
            if self.bookmark_name_taken(name, Some(id)) {
                return Err(EditError::DuplicateName);
            }
        }
        if let Some(state) = &state {
            state.check_query()?;
            let key = state.library_key();
            if self
                .bookmarks
                .iter()
                .any(|b| b.id != id && b.state.library_key() == key)
            {
                return Err(EditError::DuplicateBookmark);
            }
        }
        if name.is_none() && state.as_ref().is_none_or(|s| s == &current.state) {
            return Ok(false);
        }
        if let Some(name) = name {
            name.clone_into(&mut self.bookmarks[i].name);
        }
        if let Some(state) = state {
            self.bookmarks[i].state = state;
        }
        Ok(true)
    }
    fn save_filter(&mut self, filter: &Definition, at: Option<usize>) -> Result<bool, EditError> {
        let filter = Definition {
            id: filter.id,
            preset: at.and_then(|i| self.filters[i].preset),
            name: filter.name.trim().to_owned(),
            expression: filter.expression.trim().to_owned(),
        };
        if at.is_some_and(|i| self.filters[i] == filter) {
            return Ok(false);
        }
        validate_filter(&filter)?;
        if let Some(reason) = self.filter_conflict(&filter) {
            return Err(reason);
        }
        if let Some(i) = at {
            self.filters[i] = filter;
        } else {
            self.allocate()?;
            self.filters.push(filter);
        }
        Ok(true)
    }
    fn record(&mut self, state: SearchState) -> bool {
        if !self.recording
            || self.limit == 0
            || !state.recordable()
            || !state.valid_query()
            || self.history.first() == Some(&state)
        {
            return false;
        }
        let key = state.library_key();
        if let Some(i) = self.history.iter().position(|s| s.library_key() == key) {
            self.history.remove(i);
        }
        self.history.insert(0, state);
        self.history.truncate(self.limit);
        true
    }
    fn edit(&mut self, change: Edit) -> Result<bool, EditError> {
        if matches!(
            change,
            Edit::CreateFilter { .. }
                | Edit::UpdateFilter(_)
                | Edit::DeleteFilter(_)
                | Edit::MoveFilter(..)
                | Edit::ResetBuiltins
        ) {
            self.by_expression = OnceLock::new();
            self.filter_revision = self.filter_revision.wrapping_add(1);
        }
        match change {
            Edit::CreateFilter { name, expression } => {
                let f = Definition {
                    id: FilterId::Custom(self.next),
                    preset: None,
                    name,
                    expression,
                };
                return self.save_filter(&f, None);
            }
            Edit::UpdateFilter(f) => {
                if f.id == FilterId::All {
                    return Err(EditError::Reserved);
                }
                let i = self.filter_pos(f.id)?;
                return self.save_filter(&f, Some(i));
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
                if i == to {
                    return Ok(false);
                }
                reorder(&mut self.filters, i, to)?;
            }
            Edit::ResetBuiltins => self.restore_defaults()?,
            Edit::Record(state) => return Ok(self.record(state)),
            Edit::DeleteHistory(i) => {
                if i >= self.history.len() {
                    return Err(EditError::InvalidIndex);
                }
                self.history.remove(i);
            }
            Edit::ClearHistory if self.history.is_empty() => return Ok(false),
            Edit::ClearHistory => self.history.clear(),
            Edit::History { enabled, limit } => {
                if self.recording == enabled && self.limit == limit {
                    return Ok(false);
                }
                self.recording = enabled;
                self.limit = limit;
                if enabled {
                    self.history.truncate(limit);
                }
            }
            Edit::CreateBookmark { name, state } => {
                validate_name(&name)?;
                state.check_query()?;
                if self.saved_search(&state).is_some() {
                    return Ok(false);
                }
                if self.bookmark_name_taken(&name, None) {
                    return Err(EditError::DuplicateName);
                }
                let id = self.allocate()?;
                self.bookmarks.push(Bookmark {
                    id,
                    name: name.trim().to_owned(),
                    state,
                });
            }
            Edit::RenameBookmark(id, name) => return self.update_bookmark(id, Some(&name), None),
            Edit::UpdateBookmark(id, state) => return self.update_bookmark(id, None, Some(state)),
            Edit::ReplaceBookmark { id, name, state } => {
                return self.update_bookmark(id, Some(&name), Some(state));
            }
            Edit::DeleteBookmark(id) => {
                let i = self.bookmark_pos(id)?;
                self.bookmarks.remove(i);
            }
            Edit::MoveBookmark(id, to) => {
                let i = self.bookmark_pos(id)?;
                if i == to {
                    return Ok(false);
                }
                reorder(&mut self.bookmarks, i, to)?;
            }
        }
        Ok(true)
    }
    fn valid(&self) -> bool {
        let mut filters = HashSet::new();
        let mut presets = HashSet::new();
        let mut ids = HashSet::new();
        let mut unique = |id| id > 0 && id < self.next && ids.insert(id);
        self.next > 0
            && self.filters.iter().all(|f| {
                filters.insert(f.id)
                    && f.preset
                        .is_none_or(|p| matches!(f.id, FilterId::Custom(_)) && presets.insert(p))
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
                Ok(mut lib) if lib.valid() => {
                    lib.coalesce();
                    lib.install_cleanup();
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
    /// Follow the definition only when the live search had its current
    /// version. Older bookmark and history snapshots stay as recorded.
    pub(crate) fn apply_linked(
        &mut self,
        edit: Edit,
        live: &mut SearchState,
    ) -> Result<bool, EditError> {
        let active = match &edit {
            Edit::UpdateFilter(_) | Edit::DeleteFilter(_) | Edit::ResetBuiltins
                if live.filter.is_some() || !live.advanced.is_empty() =>
            {
                self.library
                    .selected(live)
                    .filter(|f| f.id != FilterId::All)
                    .cloned()
            }
            _ => None,
        };
        self.apply(edit)?;
        let Some(previous) = active else {
            return Ok(false);
        };
        let next = self.library.definition(previous.id);
        if next == Some(&previous) {
            return Ok(false);
        }
        if live.filter.is_some() {
            live.filter = next.cloned();
            return Ok(true);
        }
        // A visual match may follow an edit, but deleting its saved shortcut
        // must not erase the user's independent conditions or typed text.
        if let Some(next) = next
            && previous.expression != next.expression
        {
            live.advanced.clone_from(&next.expression);
            return Ok(true);
        }
        Ok(false)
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
        let history_change = matches!(
            change,
            Edit::ClearHistory | Edit::History { .. } | Edit::DeleteHistory(_) | Edit::Record(_)
        );
        if next.edit(change)? {
            next.revision = next.revision.wrapping_add(1);
            if history_change {
                next.history_revision = next.history_revision.wrapping_add(1);
            }
            self.save(&next).map_err(EditError::Write)?;
            self.library = next;
        }
        Ok(())
    }
    fn save(&self, next: &Library) -> io::Result<()> {
        crate::persistence::replace(&self.path, &serde_json::to_vec(next)?)
    }
}

#[cfg(test)]
mod tests;
