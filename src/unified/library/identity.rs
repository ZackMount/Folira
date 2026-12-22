use super::{Definition, EditError, Library, SearchState};
use crate::unified::Scope;
use std::collections::{HashMap, HashSet};

pub(crate) fn name_key(name: &str) -> Vec<u8> {
    fs_index::fold(name.trim().as_bytes())
}

// Compare the stored language, never a time-dependent query evaluated "now".
// Case-sensitive operands, escapes and whitespace within quotes must survive.
fn expression_key(text: &str) -> String {
    let text = text.trim();
    if !text.contains(['"', '\\']) {
        if let Some((key, value)) = text.split_once(':')
            && (key.eq_ignore_ascii_case("ext") || key.eq_ignore_ascii_case("type"))
            && !value.contains(['(', ')', '|'])
            && !value.contains(char::is_whitespace)
        {
            let mut exts: Vec<_> = value
                .split([',', ';'])
                .map(|e| folded(e.trim_start_matches('.')))
                .collect();
            exts.sort_unstable();
            exts.dedup();
            return format!("ext:{}", exts.join(";"));
        }
        let mut compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !compact.contains(':') {
            compact = folded(&compact);
        }
        return compact;
    }
    text.to_owned()
}

fn folded(text: &str) -> String {
    String::from_utf8(fs_index::fold(text.as_bytes())).expect("folded UTF-8")
}

// A conservative shortcut for already validated modifiers. Never resolve
// relative dates or compile regexes to compare saved queries.
fn only_explicit_fields(input: &str) -> bool {
    !input.contains(['"', '\\'])
        && input
            .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '|'))
            .map(|part| part.trim_start_matches('!'))
            .filter(|part| !part.is_empty())
            .all(|part| {
                part.split_once(':')
                    .is_some_and(|(key, _)| !key.is_empty() && !key.eq_ignore_ascii_case("typo"))
            })
}

fn single_conjunct(text: &str) -> bool {
    if !text.contains('|') {
        return true;
    }
    if text.contains(['"', '\\']) {
        return false;
    }
    let mut depth = 0;
    for byte in text.bytes() {
        match byte {
            b'(' => depth += 1,
            b')' | b'|' if depth == 0 => return false,
            b')' => depth -= 1,
            _ => {}
        }
    }
    depth == 0
}

impl Definition {
    /// Reapplying a shortcut after removing some of its chips must not
    /// append the remaining clauses twice. Match whole top-level conjuncts
    /// in order, keeping negations, quoted values and alternatives intact.
    pub(super) fn covers_conditions(&self, conditions: &str) -> bool {
        use fs_query::parser::{Syntax, syntax};
        if conditions.is_empty() || self.expression.is_empty() {
            return false;
        }
        let Ok(Syntax::All(terms)) = syntax(&self.expression) else {
            return false;
        };
        let Ok(existing) = syntax(conditions) else {
            return false;
        };
        let mut terms = terms.iter();
        match existing {
            Syntax::All(rest) => rest.iter().all(|item| terms.any(|term| term == item)),
            single => terms.any(|term| *term == single),
        }
    }
}

impl SearchState {
    pub(crate) fn library_key(&self) -> Self {
        let mut key = self.clone();
        // Applying an expression from the sidebar or from the visual editor
        // should produce a single history entry. Keep the saved snapshot intact.
        if key.advanced.is_empty()
            && let Some(filter) = key.filter.take()
        {
            key.options = self.effective_options();
            key.advanced = filter.expression;
        }
        if !key.options.case && !key.options.regex {
            // A hand-typed conjunction and the same conditions applied from
            // the editor should have a single history entry. Preserve the
            // boundary when options or an alternation can affect its meaning.
            if !key.advanced.is_empty()
                && ((!key.options.fuzzy && !key.options.typo.is_enabled())
                    || only_explicit_fields(&key.advanced))
                && (key.text.trim().is_empty()
                    || (single_conjunct(&key.text) && single_conjunct(&key.advanced)))
            {
                if key.text.trim().is_empty() {
                    key.text = std::mem::take(&mut key.advanced);
                } else {
                    key.text.push(' ');
                    key.text.push_str(&key.advanced);
                    key.advanced.clear();
                }
            }
            key.text = expression_key(&key.text);
        }
        key.advanced = expression_key(&key.advanced);
        if let Some(f) = &mut key.filter {
            f.name.clear();
            f.expression = expression_key(&f.expression);
        }
        if let Scope::Volumes(roots) = &mut key.scope {
            roots.sort_unstable();
            roots.dedup();
        }
        key
    }
}

impl Library {
    pub(crate) fn filter_with_expression(&self, expr: &str) -> Option<usize> {
        let index = self.by_expression.get_or_init(|| {
            let mut keys = HashMap::with_capacity(self.filters.len());
            for (i, definition) in self.filters.iter().enumerate() {
                let key = expression_key(&definition.expression);
                if key != definition.expression {
                    keys.entry(definition.expression.clone()).or_insert(i);
                }
                keys.entry(key).or_insert(i);
            }
            std::sync::Arc::new(keys)
        });
        index
            .get(expr)
            .or_else(|| index.get(&expression_key(expr)))
            .copied()
    }

    pub(super) fn inline_filter(&self, state: &SearchState) -> Option<&Definition> {
        let source = if !state.advanced.is_empty() {
            &state.advanced
        } else if !state.options.regex
            && !state.options.case
            && state.text.contains(':')
            && ((!state.options.fuzzy && !state.options.typo.is_enabled())
                || only_explicit_fields(&state.text))
        {
            &state.text
        } else {
            return None;
        };
        self.filter_with_expression(source)
            .map(|index| &self.filters[index])
    }
    /// All is represented by no filter. A changed or deleted snapshot has
    /// no matching live definition, even if its ID is still present.
    #[must_use]
    pub(crate) fn selected(&self, state: &SearchState) -> Option<&Definition> {
        if let Some(filter) = &state.filter {
            return self.filters.iter().find(|f| *f == filter);
        }
        self.inline_filter(state)
            .or_else(|| self.definition(super::FilterId::All))
    }

    #[must_use]
    pub(crate) fn definition(&self, id: super::FilterId) -> Option<&Definition> {
        self.filters.iter().find(|f| f.id == id)
    }
    pub(crate) fn saved_search(&self, state: &SearchState) -> Option<usize> {
        let key = state.library_key();
        self.bookmarks
            .iter()
            .position(|b| b.state.library_key() == key)
    }

    pub(crate) fn bookmark_name_taken(&self, name: &str, except: Option<u64>) -> bool {
        let key = name_key(name);
        self.bookmarks
            .iter()
            .any(|b| Some(b.id) != except && name_key(&b.name) == key)
    }

    pub(super) fn filter_conflict(&self, candidate: &Definition) -> Option<EditError> {
        let name = name_key(&candidate.name);
        let expression = expression_key(&candidate.expression);
        for f in self.filters.iter().filter(|f| f.id != candidate.id) {
            if expression_key(&f.expression) == expression {
                return Some(EditError::DuplicateFilter);
            }
            if name_key(&f.name) == name {
                return Some(EditError::DuplicateName);
            }
        }
        None
    }

    // Older libraries allowed exact copies. Retain distinct user labels and
    // snapshots, and keep existing IDs stable. Opening a file never rewrites it.
    pub(super) fn coalesce(&mut self) {
        let mut filters = HashMap::new();
        let mut aliases = HashMap::new();
        self.filters.retain(|f| {
            let key = (name_key(&f.name), expression_key(&f.expression));
            let original = *filters.entry(key).or_insert(f.id);
            if original != f.id && f.is_custom() {
                aliases.insert(f.id, (original, f.clone()));
                return false;
            }
            true
        });
        for state in self
            .history
            .iter_mut()
            .chain(self.bookmarks.iter_mut().map(|b| &mut b.state))
        {
            if let Some(f) = &mut state.filter
                && let Some((id, saved)) = aliases.get(&f.id)
                && saved == f
            {
                f.id = *id;
            }
        }
        let mut seen = HashSet::new();
        self.history.retain(|s| seen.insert(s.library_key()));
        if self.recording {
            self.history.truncate(self.limit);
        }
        let mut saved = HashSet::new();
        self.bookmarks
            .retain(|b| saved.insert((name_key(&b.name), b.state.library_key())));
    }
}
