//! Application contracts shared by search, disk navigation and background consumers.
mod export;
mod jobs;
pub use export::*;
mod navigation;
pub use navigation::*;
mod library;
mod stats;
pub use jobs::*;
pub use stats::*;
mod scope;
use fs_index::sort::{SortColumn, SortOrder};
use fs_query::{SearchSort, parser::Options};
pub use library::*;
pub use scope::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Origin {
    #[default]
    Results,
    Volume,
    Folder,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Extension {
    pub origin: Origin,
    pub value: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchState {
    pub text: String,
    pub options: Options,
    pub sort: SearchSort,
    pub scope: Scope,
    pub filter: Option<Definition>,
    pub extension: Option<Extension>,
}
impl Default for SearchState {
    fn default() -> Self {
        Self {
            text: String::new(),
            options: Options::default(),
            sort: SearchSort::Column(SortColumn::AllocSize, SortOrder::Desc),
            scope: Scope::Global,
            filter: None,
            extension: None,
        }
    }
}
impl SearchState {
    #[must_use]
    pub fn expression(&self) -> &str {
        self.filter.as_ref().map_or("", |f| f.expression.as_str())
    }
    #[must_use]
    pub fn effective_options(&self) -> Options {
        let mut options = self.options;
        if options.directories == Some(false)
            && self
                .filter
                .as_ref()
                .is_some_and(|f| matches!(f.id, FilterId::Applications | FilterId::Folders))
        {
            options.directories = None;
        }
        options
    }
    pub fn set_scope(&mut self, scope: Scope) {
        self.scope = scope;
        self.extension = None;
    }
    #[must_use]
    pub fn browse(folder: Location, depth: Depth, column: SortColumn) -> Self {
        Self {
            scope: Scope::Folder(folder, depth),
            sort: SearchSort::Column(column, SortOrder::Desc),
            options: Options {
                directories: Some(false),
                ..Options::default()
            },
            ..Self::default()
        }
    }
    #[must_use]
    pub fn exact(target: Location) -> Self {
        Self {
            scope: Scope::Exact(target),
            ..Self::default()
        }
    }
}

/// # Errors
/// Propagates a disconnected query worker.
pub fn apply(files: &mut crate::app::files::Files, state: SearchState) -> anyhow::Result<u64> {
    if let SearchSort::Column(col, order) = state.sort {
        files.last_column_sort = (col, order);
    }
    files.model.filter.state = state;
    files.query()?;
    Ok(files.model.ticket)
}
/// # Errors
/// Propagates search library write errors.
pub fn record(files: &mut crate::app::files::Files) -> Result<(), EditError> {
    let state = &files.model.filter.state;
    if state.text.trim().is_empty()
        && state.filter.is_none()
        && state.extension.is_none()
        && state.scope == Scope::Global
    {
        return Ok(());
    }
    files.searches.apply(Edit::Record(state.clone()))
}

#[cfg(test)]
mod tests;
