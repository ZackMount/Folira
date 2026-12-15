use super::{Definition, EditError, FilterId, Library, SearchState};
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

impl SearchState {
    pub(crate) fn library_key(&self) -> Self {
        let mut key = self.clone();
        if !key.options.case && !key.options.regex {
            key.text = expression_key(&key.text);
        }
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

    pub(super) fn check_filter(&self, candidate: &Definition) -> Result<(), EditError> {
        let name = name_key(&candidate.name);
        let expression = expression_key(&candidate.expression);
        for f in self.filters.iter().filter(|f| f.id != candidate.id) {
            if expression_key(&f.expression) == expression {
                return Err(EditError::DuplicateFilter);
            }
            if name_key(&f.name) == name {
                return Err(EditError::DuplicateName);
            }
        }
        Ok(())
    }

    // Older libraries allowed exact copies. Retain distinct user labels and
    // snapshots, and keep existing IDs stable. Opening a file never rewrites it.
    pub(super) fn coalesce(&mut self) {
        let mut filters = HashMap::new();
        let mut aliases = HashMap::new();
        self.filters.retain(|f| {
            let key = (name_key(&f.name), expression_key(&f.expression));
            let original = *filters.entry(key).or_insert(f.id);
            if original != f.id && matches!(f.id, FilterId::Custom(_)) {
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
