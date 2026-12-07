use fs_index::{EntryId as Id, GlobalEntryId as Key, VolumeId, VolumeIndex as Index};
use std::collections::HashSet;

/// Compact per-volume selection store for unlimited `Cmd+A` and large `Shift+Click` ranges.
#[derive(Clone)]
pub(super) enum VolumeSet {
    /// Every live entry on the volume (except `excluded`) is selected in `O(1)` memory.
    All {
        identity: u64,
        excluded: HashSet<Id>,
    },
    /// Dense `1 bit / EntryId` bitset (`~512 KB` for 4M entries) with `O(1)` lookup and toggle.
    Bits {
        identity: u64,
        words: Vec<u64>,
        count: usize,
        has_dirs: bool,
    },
}

impl VolumeSet {
    pub(super) fn from_ids(v: &Index, ids: &[Id]) -> Option<Self> {
        if ids.is_empty() || v.count() == 0 {
            return None;
        }
        if ids.len() == v.count() {
            return Some(Self::All {
                identity: v.revision().0,
                excluded: HashSet::new(),
            });
        }
        let mut words = vec![0u64; v.slots().div_ceil(64)];
        let mut count = 0usize;
        let mut has_dirs = false;
        for &id in ids {
            if (id.0 as usize) < v.slots() && v.live(id) && bits_set(&mut words, id) {
                count += 1;
                has_dirs |= v.is_dir(id);
            }
        }
        (count > 0).then_some(Self::Bits {
            identity: v.revision().0,
            words,
            count,
            has_dirs,
        })
    }

    pub(super) fn empty_bits(v: &Index) -> Self {
        Self::Bits {
            identity: v.revision().0,
            words: vec![0u64; v.slots().div_ceil(64)],
            count: 0,
            has_dirs: false,
        }
    }

    pub(super) fn identity(&self) -> u64 {
        match self {
            Self::All { identity, .. } | Self::Bits { identity, .. } => *identity,
        }
    }

    pub(super) fn contains(&self, id: Id) -> bool {
        match self {
            Self::All { excluded, .. } => !excluded.contains(&id),
            Self::Bits { words, .. } => bits_get(words, id),
        }
    }

    pub(super) fn insert(&mut self, v: &Index, id: Id) {
        match self {
            Self::All { excluded, .. } => {
                excluded.remove(&id);
            }
            Self::Bits {
                words,
                count,
                has_dirs,
                ..
            } => {
                if bits_set(words, id) {
                    *count += 1;
                    *has_dirs |= v.is_dir(id);
                }
            }
        }
    }

    pub(super) fn remove(&mut self, id: Id) {
        match self {
            Self::All { excluded, .. } => {
                excluded.insert(id);
            }
            Self::Bits { words, count, .. } => {
                if bits_clear(words, id) {
                    *count = count.saturating_sub(1);
                }
            }
        }
    }

    pub(super) fn retain(&mut self, v: &Index) -> bool {
        if v.revision().0 != self.identity() {
            return false;
        }
        match self {
            Self::All { excluded, .. } => {
                excluded.retain(|&id| (id.0 as usize) < v.slots() && v.live(id));
                excluded.len() < v.count()
            }
            Self::Bits {
                words,
                count,
                has_dirs,
                ..
            } => {
                let mut live_count = 0usize;
                let mut any_dir = false;
                for (wi, word) in words.iter_mut().enumerate() {
                    let mut w = *word;
                    while w != 0 {
                        let bit = w.trailing_zeros() as usize;
                        w &= w - 1;
                        let id = Id((wi * 64 + bit) as u32);
                        if (id.0 as usize) < v.slots() && v.live(id) {
                            live_count += 1;
                            any_dir |= v.is_dir(id);
                        } else {
                            *word &= !(1u64 << bit);
                        }
                    }
                }
                *count = live_count;
                *has_dirs = any_dir;
                live_count > 0
            }
        }
    }

    pub(super) fn is_empty_for(&self, v: &Index) -> bool {
        match self {
            Self::All { excluded, .. } => excluded.len() >= v.count(),
            Self::Bits { count, .. } => *count == 0,
        }
    }

    pub(super) fn first_live(&self, v: &Index) -> Option<Id> {
        match self {
            Self::All { excluded, .. } => (0..v.slots()).find_map(|raw| {
                let id = Id(raw as u32);
                (v.live(id) && !excluded.contains(&id)).then_some(id)
            }),
            Self::Bits { words, .. } => {
                for (wi, &word) in words.iter().enumerate() {
                    let mut w = word;
                    while w != 0 {
                        let bit = w.trailing_zeros() as usize;
                        w &= w - 1;
                        let id = Id((wi * 64 + bit) as u32);
                        if (id.0 as usize) < v.slots() && v.live(id) {
                            return Some(id);
                        }
                    }
                }
                None
            }
        }
    }

    pub(super) fn summary(&self, v: &Index) -> (usize, u64) {
        match self {
            Self::All { excluded, .. } => {
                let count = v.count().saturating_sub(excluded.len());
                if count == 0 {
                    return (0, 0);
                }
                if excluded.is_empty() {
                    return (count, v.allocated(Id::ROOT));
                }
                (count, all_selected_bytes(v, excluded))
            }
            Self::Bits {
                words,
                count,
                has_dirs,
                ..
            } => {
                if *count == 0 {
                    return (0, 0);
                }
                (*count, bits_selected_bytes(v, words, *has_dirs))
            }
        }
    }

    pub(super) fn collect_live_limit(
        &self,
        v: &Index,
        volume: VolumeId,
        limit: usize,
        out: &mut Vec<Key>,
    ) {
        if out.len() >= limit {
            return;
        }
        match self {
            Self::All { excluded, .. } => {
                for raw in 0..v.slots() {
                    if out.len() >= limit {
                        break;
                    }
                    let id = Id(raw as u32);
                    if v.live(id) && !excluded.contains(&id) {
                        out.push(Key { volume, entry: id });
                    }
                }
            }
            Self::Bits { words, .. } => {
                for (wi, &word) in words.iter().enumerate() {
                    let mut w = word;
                    while w != 0 {
                        if out.len() >= limit {
                            return;
                        }
                        let bit = w.trailing_zeros() as usize;
                        w &= w - 1;
                        let id = Id((wi * 64 + bit) as u32);
                        if (id.0 as usize) < v.slots() && v.live(id) {
                            out.push(Key { volume, entry: id });
                        }
                    }
                }
            }
        }
    }

    pub(super) fn collect_live(&self, v: &Index, volume: VolumeId, out: &mut Vec<Key>) {
        match self {
            Self::All { excluded, .. } => {
                out.reserve(v.count().saturating_sub(excluded.len()));
                for raw in 0..v.slots() {
                    let id = Id(raw as u32);
                    if v.live(id) && !excluded.contains(&id) {
                        out.push(Key { volume, entry: id });
                    }
                }
            }
            Self::Bits { words, count, .. } => {
                out.reserve(*count);
                for (wi, &word) in words.iter().enumerate() {
                    let mut w = word;
                    while w != 0 {
                        let bit = w.trailing_zeros() as usize;
                        w &= w - 1;
                        let id = Id((wi * 64 + bit) as u32);
                        if (id.0 as usize) < v.slots() && v.live(id) {
                            out.push(Key { volume, entry: id });
                        }
                    }
                }
            }
        }
    }

    pub(super) fn collect_top_level(&self, v: &Index, volume: VolumeId, out: &mut Vec<(Key, u64)>) {
        match self {
            Self::All { excluded, .. } => {
                let mut has_ex_desc = HashSet::new();
                for &ex in excluded {
                    mark_ancestors(v, ex, &mut has_ex_desc);
                }
                collect_all_top_level(v, volume, excluded, &has_ex_desc, Id::ROOT, out);
            }
            Self::Bits {
                words, has_dirs, ..
            } => {
                for (wi, &word) in words.iter().enumerate() {
                    let mut w = word;
                    while w != 0 {
                        let bit = w.trailing_zeros() as usize;
                        w &= w - 1;
                        let id = Id((wi * 64 + bit) as u32);
                        if (id.0 as usize) >= v.slots() || !v.live(id) {
                            continue;
                        }
                        if !*has_dirs || !has_selected_ancestor_in_bits(v, words, id) {
                            out.push((Key { volume, entry: id }, v.allocated(id)));
                        }
                    }
                }
            }
        }
    }
}

fn bits_get(words: &[u64], id: Id) -> bool {
    let idx = id.0 as usize;
    words
        .get(idx >> 6)
        .is_some_and(|w| (w >> (idx & 63)) & 1 != 0)
}

fn bits_set(words: &mut Vec<u64>, id: Id) -> bool {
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

fn bits_clear(words: &mut [u64], id: Id) -> bool {
    let idx = id.0 as usize;
    let Some(word) = words.get_mut(idx >> 6) else {
        return false;
    };
    let mask = 1u64 << (idx & 63);
    let was_set = *word & mask != 0;
    *word &= !mask;
    was_set
}

fn has_selected_ancestor_in_bits(v: &Index, words: &[u64], mut id: Id) -> bool {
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

fn mark_ancestors(v: &Index, mut id: Id, out: &mut HashSet<Id>) {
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

fn all_selected_bytes(v: &Index, excluded: &HashSet<Id>) -> u64 {
    let mut has_ex_desc = HashSet::new();
    for &ex in excluded {
        mark_ancestors(v, ex, &mut has_ex_desc);
    }
    bytes_in_all(v, excluded, &has_ex_desc, Id::ROOT)
}

fn bytes_in_all(v: &Index, excluded: &HashSet<Id>, has_ex_desc: &HashSet<Id>, id: Id) -> u64 {
    if !excluded.contains(&id) && !has_ex_desc.contains(&id) {
        return v.allocated(id);
    }
    if !v.is_dir(id) {
        return 0;
    }
    let mut total = 0u64;
    for child in v.children(id) {
        total = total.saturating_add(bytes_in_all(v, excluded, has_ex_desc, child));
    }
    total
}

fn collect_all_top_level(
    v: &Index,
    volume: VolumeId,
    excluded: &HashSet<Id>,
    has_ex_desc: &HashSet<Id>,
    id: Id,
    out: &mut Vec<(Key, u64)>,
) {
    if !excluded.contains(&id) && !has_ex_desc.contains(&id) {
        out.push((Key { volume, entry: id }, v.allocated(id)));
        return;
    }
    if !v.is_dir(id) {
        return;
    }
    for child in v.children(id) {
        collect_all_top_level(v, volume, excluded, has_ex_desc, child, out);
    }
}

fn bits_selected_bytes(v: &Index, words: &[u64], has_dirs: bool) -> u64 {
    let mut total = 0u64;
    for (wi, &word) in words.iter().enumerate() {
        let mut w = word;
        while w != 0 {
            let bit = w.trailing_zeros() as usize;
            w &= w - 1;
            let id = Id((wi * 64 + bit) as u32);
            if (id.0 as usize) >= v.slots() || !v.live(id) {
                continue;
            }
            if !has_dirs || !has_selected_ancestor_in_bits(v, words, id) {
                total = total.saturating_add(v.allocated(id));
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs_index::{EntryFlags, Metadata, Volume};
    use std::path::PathBuf;

    fn file_meta(inode: u64, size: u64) -> Metadata {
        Metadata {
            inode,
            logical: size,
            allocated: size,
            modified: 1_700_000_000,
            created: 1_700_000_000,
            flags: EntryFlags::empty(),
        }
    }

    fn dir_meta(inode: u64) -> Metadata {
        Metadata {
            inode,
            logical: 0,
            allocated: 0,
            modified: 1_700_000_000,
            created: 1_700_000_000,
            flags: EntryFlags::IS_DIR,
        }
    }

    fn build_large_index(file_count: usize) -> (Index, Id, Id, Vec<Id>) {
        let vol = Volume {
            id: VolumeId(1),
            mount: PathBuf::from("/"),
            name: "Macintosh HD".into(),
            uuid: "test-vol".into(),
        };
        let mut index = Index::new(vol, dir_meta(1)).unwrap();
        let dir_a = index.insert(Id::ROOT, b"dir_a", dir_meta(10)).unwrap();
        let dir_b = index.insert(Id::ROOT, b"dir_b", dir_meta(11)).unwrap();
        let mut files = Vec::with_capacity(file_count);
        for i in 0..file_count {
            let parent = if i % 2 == 0 { dir_a } else { dir_b };
            let name = format!("item-{i:06}.rlib");
            files.push(
                index
                    .insert(parent, name.as_bytes(), file_meta(100 + i as u64, 4096))
                    .unwrap(),
            );
        }
        (index, dir_a, dir_b, files)
    }

    #[test]
    fn volume_set_handles_100k_full_and_filtered_sets_with_exact_deduplicated_bytes() {
        let n = 100_000usize;
        let (index, dir_a, dir_b, files) = build_large_index(n);
        let vol = VolumeId(1);
        let mut all_ids = Vec::with_capacity(n + 3);
        all_ids.push(Id::ROOT);
        all_ids.push(dir_a);
        all_ids.push(dir_b);
        all_ids.extend_from_slice(&files);

        // Full-volume selection uses O(1) `All` variant and exact deduplicated root bytes.
        let mut full = VolumeSet::from_ids(&index, &all_ids).unwrap();
        assert!(matches!(full, VolumeSet::All { .. }));
        assert_eq!(full.summary(&index), (n + 3, (n as u64) * 4096));

        // Excluding one file decrements both count and exact byte total.
        let last = *files.last().unwrap();
        full.remove(last);
        assert!(!full.contains(last));
        assert_eq!(full.summary(&index), (n + 2, ((n - 1) as u64) * 4096));

        // Excluding root leaves dir_a (whole) plus dir_b's remaining children (without `last`).
        full.remove(Id::ROOT);
        let mut top = Vec::new();
        full.collect_top_level(&index, vol, &mut top);
        assert!(top.iter().any(|&(k, _)| k.entry == dir_a));
        assert!(!top.iter().any(|&(k, _)| k.entry == last));
        assert_eq!(
            top.iter().map(|&(_, b)| b).sum::<u64>(),
            ((n - 1) as u64) * 4096
        );

        let mut keys = Vec::new();
        full.collect_live(&index, vol, &mut keys);
        assert_eq!(keys.len(), n + 1);

        // Filtered subset (all 100k files without dirs) uses dense bitset with exact totals.
        let subset = VolumeSet::from_ids(&index, &files).unwrap();
        assert!(matches!(subset, VolumeSet::Bits { .. }));
        assert_eq!(subset.summary(&index), (n, (n as u64) * 4096));
        assert!(!subset.contains(dir_a));
        assert!(subset.contains(last));
    }
}
