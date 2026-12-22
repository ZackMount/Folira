//! A v1 reader sees the complete predicate in its existing filter snapshot.
//! The optional split lets newer clients edit it independently of the toolbar.
use super::{Definition, Extension, FilterId, Options, Scope, SearchSort, SearchState};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Split {
    base: Option<Definition>,
    conditions: String,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Saved {
    text: String,
    options: Options,
    sort: SearchSort,
    scope: Scope,
    filter: Option<Definition>,
    extension: Option<Extension>,
    // v1 applies the toolbar mode even to a custom predicate explicitly
    // requesting the opposite kind. Store the effective mode for v1 while
    // retaining the user's preference for when the filter is removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    suspended_mode: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    visual: Option<Split>,
}

impl Default for Saved {
    fn default() -> Self {
        SearchState::default().into()
    }
}

fn snapshot(base: Option<&Definition>, conditions: &str) -> Definition {
    if let Some(base) = base {
        Definition {
            id: base.id,
            preset: base.preset,
            name: base.name.clone(),
            expression: super::combine(&base.expression, conditions).into_owned(),
        }
    } else {
        // Library ids start at 1. Zero is never the identity of an editable saved filter.
        Definition {
            id: FilterId::Custom(0),
            preset: None,
            name: conditions.into(),
            expression: conditions.into(),
        }
    }
}

impl From<SearchState> for Saved {
    fn from(state: SearchState) -> Self {
        let options = state.effective_options();
        let suspended_mode = state
            .options
            .directories
            .filter(|_| options.directories.is_none());
        let SearchState {
            text,
            options: _,
            sort,
            scope,
            filter,
            extension,
            advanced,
        } = state;
        let (filter, visual) = if advanced.is_empty() {
            (filter, None)
        } else {
            (
                Some(snapshot(filter.as_ref(), &advanced)),
                Some(Split {
                    base: filter,
                    conditions: advanced,
                }),
            )
        };
        Self {
            text,
            options,
            sort,
            scope,
            filter,
            extension,
            suspended_mode,
            visual,
        }
    }
}
impl From<Saved> for SearchState {
    fn from(saved: Saved) -> Self {
        let Saved {
            text,
            mut options,
            suspended_mode,
            sort,
            scope,
            mut filter,
            extension,
            visual,
        } = saved;
        if options.directories.is_none() {
            options.directories = suspended_mode;
        }
        let mut advanced = String::new();
        let legacy = visual.is_none();
        if let Some(Split { base, conditions }) = visual
            && filter.as_ref() == Some(&snapshot(base.as_ref(), &conditions))
        {
            filter = base;
            advanced = conditions;
        } else if legacy
            && let Some(f) = &filter
            && f.id == FilterId::Custom(0)
            && !f.expression.is_empty()
            && f.name == f.expression
        {
            // v1 discards the optional split when rewriting the whole library.
            // This reserved snapshot is unambiguous even after such a save.
            advanced = filter.take().expect("inline snapshot").expression;
        }
        Self {
            advanced,
            text,
            options,
            sort,
            scope,
            filter,
            extension,
        }
    }
}
