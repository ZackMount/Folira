use super::SelectionSummary;
use fs_index::{EntryId as Id, VolumeIndex as Index};
use std::collections::HashSet;

pub(super) fn bits_get(words: &[u64], id: Id) -> bool {
    let idx = id.0 as usize;
    words
        .get(idx >> 6)
        .is_some_and(|w| (w >> (idx & 63)) & 1 != 0)
}

pub(super) fn bits_set(words: &mut Vec<u64>, id: Id) -> bool {
    let idx = id.0 as usize;
    let word_idx = idx >> 6;
    if word_idx >= words.len() {
        words.resize(word_idx + 1, 0);
    }
    let mask = 1u64 << (idx & 63);
    let was_set = words[word_idx] & mask != 0;
    words[word_idx] |= mask;
    !was_set
}

pub(super) fn bits_clear(words: &mut [u64], id: Id) -> bool {
    let idx = id.0 as usize;
    let Some(word) = words.get_mut(idx >> 6) else {
        return false;
    };
    let mask = 1u64 << (idx & 63);
    let was_set = *word & mask != 0;
    *word &= !mask;
    was_set
}

pub(super) fn has_selected_ancestor_in_bits(v: &Index, words: &[u64], mut id: Id) -> bool {
    while id != Id::ROOT {
        let parent = v.parent(id);
        if parent == Id::NONE || parent == id {
            break;
        }
        if bits_get(words, parent) {
            return true;
        }
        id = parent;
    }
    false
}

pub(super) fn mark_ancestors(v: &Index, mut id: Id, out: &mut HashSet<Id>) {
    while id != Id::ROOT {
        let parent = v.parent(id);
        if parent == Id::NONE || parent == id {
            break;
        }
        if !out.insert(parent) {
            break;
        }
        id = parent;
    }
}

pub(super) fn all_selected_bytes(v: &Index, excluded: &HashSet<Id>) -> (u64, u64) {
    let mut has_ex_desc = HashSet::new();
    for &ex in excluded {
        mark_ancestors(v, ex, &mut has_ex_desc);
    }
    let mut logical = 0u64;
    let mut allocated = 0u64;
    visit_all_top_level(v, excluded, &has_ex_desc, Id::ROOT, &mut |id| {
        logical = logical.saturating_add(v.logical(id));
        allocated = allocated.saturating_add(v.allocated(id));
        true
    });
    (logical, allocated)
}

pub(super) fn visit_all_top_level(
    v: &Index,
    excluded: &HashSet<Id>,
    has_ex_desc: &HashSet<Id>,
    id: Id,
    visit: &mut impl FnMut(Id) -> bool,
) -> bool {
    if !excluded.contains(&id) && !has_ex_desc.contains(&id) {
        return visit(id);
    }
    !v.is_dir(id)
        || v.children(id)
            .all(|child| visit_all_top_level(v, excluded, has_ex_desc, child, visit))
}

pub(super) fn bits_selected_summary(v: &Index, words: &[u64], has_dirs: bool) -> SelectionSummary {
    let mut out = SelectionSummary::default();
    for (wi, &word) in words.iter().enumerate() {
        let mut w = word;
        while w != 0 {
            let bit = w.trailing_zeros() as usize;
            w &= w - 1;
            let id = Id((wi * 64 + bit) as u32);
            if (id.0 as usize) >= v.slots() || !v.live(id) {
                continue;
            }
            out.count += 1;
            if v.is_dir(id) {
                out.dirs += 1;
            } else {
                out.files += 1;
            }
            if !has_dirs || !has_selected_ancestor_in_bits(v, words, id) {
                out.logical = out.logical.saturating_add(v.logical(id));
                out.allocated = out.allocated.saturating_add(v.allocated(id));
            }
        }
    }
    out
}
