use super::{Document, Field, Issue, Node, Part, Problem};
use crate::unified::{Scope, SearchState};
use fs_query::{parser, time::LocalTimeSource};

/// Raw global modes consume the entire search box. A visual predicate must
/// never be concatenated into a regular expression or a case-sensitive literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Text,
    Linked,
    Conditions,
    Filter,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Draft {
    pub state: SearchState,
    pub target: Target,
    pub document: Document,
}

#[derive(Debug, Clone)]
pub(crate) struct Validation {
    pub expression: String,
    pub state: SearchState,
    pub conflict: bool,
}

impl Node {
    fn independent(&self) -> bool {
        match &self.part {
            Part::Group(_, children) => children.iter().all(Self::independent),
            Part::Test(rule) => !matches!(rule.field, Field::Name | Field::Raw | Field::Typo),
        }
    }
}

impl SearchState {
    /// Extra conditions have their own editor when layered on a named
    /// filter. Otherwise the named expression itself is editable in place.
    pub(crate) fn conditions(&self) -> &str {
        if self.advanced.is_empty()
            && let Some(filter) = &self.filter
        {
            &filter.expression
        } else {
            &self.advanced
        }
    }

    pub(crate) fn clear_conditions(&mut self) {
        if self.advanced.is_empty() {
            self.filter = None;
        } else {
            self.advanced.clear();
        }
    }

    pub(crate) fn remove_condition(&mut self, id: u64) -> Result<(), Issue> {
        let mut draft = Draft::search(self, &mut 1);
        if draft.chips().len() == 1 && draft.chips()[0].id == id {
            self.clear_conditions();
        } else {
            draft.remove(id);
            *self = draft.validate()?.state;
        }
        Ok(())
    }
}

impl Draft {
    fn search_target(state: &SearchState) -> Target {
        if state.advanced.is_empty() && state.filter.is_some() {
            Target::Linked
        } else if state.advanced.is_empty()
            && !state.options.case
            && !state.options.regex
            && (!state.text.trim().is_empty()
                || state.options.fuzzy
                || state.options.typo.is_enabled())
        {
            Target::Text
        } else {
            Target::Conditions
        }
    }

    pub fn search(state: &SearchState, next: &mut u64) -> Self {
        let target = Self::search_target(state);
        let source = match target {
            Target::Text => &state.text,
            Target::Linked | Target::Conditions => state.conditions(),
            Target::Filter => unreachable!("library drafts use Draft::filter"),
        };
        Self {
            document: Document::from_input(source, next),
            state: state.clone(),
            target,
        }
    }
    pub fn filter(expression: &str, next: &mut u64) -> Self {
        Self {
            state: SearchState::default(),
            target: Target::Filter,
            document: Document::from_input(expression, next),
        }
    }
    pub fn reset(&mut self, next: &mut u64) {
        if self.target != Target::Filter {
            self.state.set_scope(Scope::Global);
            self.state.text.clear();
            self.state.filter = None;
            self.state.options.directories = None;
            self.state.advanced.clear();
            self.target = Self::search_target(&self.state);
        }
        self.document = Document::from_input("", next);
    }

    pub fn validate(&self) -> Result<Validation, Issue> {
        // The initial empty name field is a placeholder: choosing only
        // a location or the item kind must also be a valid search.
        let root = &self.document.root;
        let placeholder = self.target != Target::Filter
            && self.document.original().is_empty()
            && !root.negative
            && matches!(&root.part, Part::Group(super::Join::All, items) if matches!(items.as_slice(),[item] if *item==Node::row(item.id, Field::Name)));
        let expression = if placeholder {
            String::new()
        } else {
            self.document.expression()?
        };
        let mut state = self.state.clone();
        let invalid = |problem| Issue {
            id: self.document.root.id,
            problem,
        };
        match self.target {
            Target::Text => state.text.clone_from(&expression),
            Target::Conditions => state.advanced.clone_from(&expression),
            Target::Linked => {
                // Applying a draft edits this search only. The library and
                // any bookmarks still own their original expression.
                if state
                    .filter
                    .as_ref()
                    .is_none_or(|f| f.expression != expression)
                {
                    state.options = state.effective_options();
                    state.filter = None;
                    state.advanced.clone_from(&expression);
                }
            }
            Target::Filter => {
                if expression.trim().is_empty() {
                    return Err(invalid(Problem::Missing));
                }
                state.advanced.clone_from(&expression);
            }
        }
        let query = parser::combined_at(
            &state.text,
            state.effective_options(),
            &state.expression(),
            state.extension.as_ref().map(|e| e.value.as_slice()),
            &LocalTimeSource,
        )
        .map_err(|err| invalid(Problem::syntax(&err.error)))?;
        Ok(Validation {
            expression,
            state,
            conflict: query.contradiction(),
        })
    }
    /// Only split a top-level conjunction, preserving the order of its
    /// operands. In particular, a fuzzy keyword must stay in the text layer.
    pub fn applied(&self, valid: &Validation) -> SearchState {
        let mut state = valid.state.clone();
        if self.target != Target::Text || valid.expression.trim().is_empty() {
            return state;
        }
        let doc = &self.document;
        let (keyword, extra) = if doc.root.independent() {
            (String::new(), valid.expression.clone())
        } else if let Part::Group(super::Join::All, children) = &doc.root.part
            && !doc.root.negative
        {
            let cut = children
                .iter()
                .rposition(|n| !n.independent())
                .map_or(0, |i| i + 1);
            if cut == children.len() {
                return state;
            }
            let join = |items: &[Node]| {
                items
                    .iter()
                    .map(|n| doc.render(n, false))
                    .collect::<Result<Vec<_>, _>>()
                    .map(|s| s.join(" "))
            };
            let (Ok(a), Ok(b)) = (join(&children[..cut]), join(&children[cut..])) else {
                return state;
            };
            (a, b)
        } else {
            return state;
        };
        let projected = SearchState {
            text: keyword,
            advanced: extra,
            ..state.clone()
        };
        // A legacy filter plus extra parentheses can reach the grammar's
        // nesting limit. Prefer the valid single expression in that case.
        if projected.valid_query() {
            state = projected;
        }
        state
    }
    pub fn add(&mut self, parent: u64, field: Option<Field>, next: &mut u64) -> u64 {
        let id = *next;
        *next += 1;
        let node = if let Some(field) = field {
            Node::row(id, field)
        } else {
            let mut group = Node::group(id);
            group.push(Node::row(*next, Field::Name));
            *next += 1;
            group
        };
        if let Some(parent) = self.document.root.find_mut(parent) {
            parent.push(node);
        }
        id
    }
    pub fn remove(&mut self, id: u64) {
        self.document.root.remove(id);
    }
    pub fn chips(&self) -> &[Node] {
        let root = &self.document.root;
        if root.negative || matches!(root.part, Part::Group(super::Join::Any, _)) {
            std::slice::from_ref(root)
        } else {
            root.children()
        }
    }
}
