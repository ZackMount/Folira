mod bits;

use bits::{
    all_selected_bytes, bits_clear, bits_get, bits_selected_summary, bits_set,
    collect_all_top_level, has_selected_ancestor_in_bits, mark_ancestors,
};
use fs_index::{EntryId as Id, GlobalEntryId as Key, VolumeId, VolumeIndex as Index};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelectionSummary {
    pub count: usize,
    pub files: usize,
    pub dirs: usize,
    pub logical: u64,
    pub allocated: u64,
}

impl SelectionSummary {
    pub(super) fn merge(&mut self, other: Self) {
        self.count = self.count.saturating_add(other.count);
        self.files = self.files.saturating_add(other.files);
        self.dirs = self.dirs.saturating_add(other.dirs);
        self.logical = self.logical.saturating_add(other.logical);
        self.allocated = self.allocated.saturating_add(other.allocated);
    }
}

/// Compact per-volume selection store for unlimited `Cmd+A` and large `Shift+Click` ranges.
#[derive(Clone)]
pub(super) enum VolumeSet {
    /// Every live entry on the volume (except `excluded`) is selected in `O(1)` memory.
    All {
        identity: u64,
        reuse: u64,
        excluded: HashSet<Id>,
        slots: usize,
    },
    /// Dense `1 bit / EntryId` bitset (`~512 KB` for 4M entries) with `O(1)` lookup and toggle.
    Bits {
        identity: u64,
        reuse: u64,
        words: Vec<u64>,
        count: usize,
        files: usize,
        dirs: usize,
        logical_sum: u64,
        allocated_sum: u64,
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
                reuse: v.reuse_epoch(),
                excluded: HashSet::new(),
                slots: v.slots(),
            });
        }
        let mut words = vec![0u64; v.slots().div_ceil(64)];
        let mut count = 0usize;
        let mut files = 0usize;
        let mut dirs = 0usize;
        let mut logical_sum = 0u64;
        let mut allocated_sum = 0u64;
        for &id in ids {
            if (id.0 as usize) < v.slots() && v.live(id) && bits_set(&mut words, id) {
                count += 1;
                if v.is_dir(id) {
                    dirs += 1;
                } else {
                    files += 1;
                }
                logical_sum = logical_sum.saturating_add(v.logical(id));
                allocated_sum = allocated_sum.saturating_add(v.allocated(id));
            }
        }
        (count > 0).then_some(Self::Bits {
            identity: v.revision().0,
            reuse: v.reuse_epoch(),
            words,
            count,
            files,
            dirs,
            logical_sum,
            allocated_sum,
            has_dirs: dirs > 0,
        })
    }

    pub(super) fn empty_bits(v: &Index) -> Self {
        Self::Bits {
            identity: v.revision().0,
            reuse: v.reuse_epoch(),
            words: vec![0u64; v.slots().div_ceil(64)],
            count: 0,
            files: 0,
            dirs: 0,
            logical_sum: 0,
            allocated_sum: 0,
            has_dirs: false,
        }
    }

    pub(super) fn clear_in_place(&mut self, v: &Index) {
        match self {
            Self::All { .. } => *self = Self::empty_bits(v),
            Self::Bits {
                identity,
                reuse,
                words,
                count,
                files,
                dirs,
                logical_sum,
                allocated_sum,
                has_dirs,
            } => {
                *identity = v.revision().0;
                *reuse = v.reuse_epoch();
                let needed = v.slots().div_ceil(64);
                words.fill(0);
                if words.len() < needed {
                    words.resize(needed, 0);
                }
                *count = 0;
                *files = 0;
                *dirs = 0;
                *logical_sum = 0;
                *allocated_sum = 0;
                *has_dirs = false;
            }
        }
    }

    pub(super) fn identity(&self) -> u64 {
        match self {
            Self::All { identity, .. } | Self::Bits { identity, .. } => *identity,
        }
    }

    pub(super) fn current(&self, v: &Index) -> bool {
        v.revision().0 == self.identity()
            && match self {
                Self::All { slots, reuse, .. } => *slots == v.slots() && *reuse == v.reuse_epoch(),
                Self::Bits { reuse, .. } => *reuse == v.reuse_epoch(),
            }
    }
    pub(super) fn contains(&self, id: Id) -> bool {
        match self {
            Self::All {
                excluded, slots, ..
            } => (id.0 as usize) < *slots && !excluded.contains(&id),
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
                files,
                dirs,
                logical_sum,
                allocated_sum,
                has_dirs,
                ..
            } => {
                if bits_set(words, id) {
                    *count += 1;
                    if v.is_dir(id) {
                        *dirs += 1;
                        *has_dirs = true;
                    } else {
                        *files += 1;
                    }
                    *logical_sum = logical_sum.saturating_add(v.logical(id));
                    *allocated_sum = allocated_sum.saturating_add(v.allocated(id));
                }
            }
        }
    }

    pub(super) fn remove(&mut self, v: Option<&Index>, id: Id) {
        match self {
            Self::All { excluded, .. } => {
                excluded.insert(id);
            }
            Self::Bits {
                words,
                count,
                files,
                dirs,
                logical_sum,
                allocated_sum,
                has_dirs,
                ..
            } => {
                if bits_clear(words, id) {
                    *count = count.saturating_sub(1);
                    if let Some(index) = v
                        && (id.0 as usize) < index.slots()
                    {
                        if index.is_dir(id) {
                            *dirs = dirs.saturating_sub(1);
                            if *dirs == 0 {
                                *has_dirs = false;
                            }
                        } else {
                            *files = files.saturating_sub(1);
                        }
                        *logical_sum = logical_sum.saturating_sub(index.logical(id));
                        *allocated_sum = allocated_sum.saturating_sub(index.allocated(id));
                    }
                }
            }
        }
    }

    pub(super) fn retain(&mut self, v: &Index) -> bool {
        if v.revision().0 != self.identity() {
            return false;
        }
        if let Self::All {
            slots,
            reuse,
            excluded,
            ..
        } = self
            && (*slots != v.slots() || *reuse != v.reuse_epoch())
        {
            let mut words = vec![u64::MAX; slots.div_ceil(64)];
            if !slots.is_multiple_of(64) {
                *words.last_mut().expect("partial word") = (1 << (*slots % 64)) - 1;
            }
            for &id in excluded.iter() {
                bits_clear(&mut words, id);
            }
            *self = Self::Bits {
                identity: v.revision().0,
                reuse: *reuse,
                words,
                count: 0,
                files: 0,
                dirs: 0,
                logical_sum: 0,
                allocated_sum: 0,
                has_dirs: false,
            };
        }
        if let Self::Bits { words, reuse, .. } = self {
            let Some(ids) = v.reused_since(*reuse) else {
                return false;
            };
            for id in ids {
                bits_clear(words, id);
            }
            *reuse = v.reuse_epoch();
        }
        match self {
            Self::All { excluded, .. } => {
                excluded.retain(|&id| (id.0 as usize) < v.slots() && v.live(id));
                excluded.len() < v.count()
            }
            Self::Bits {
                words,
                count,
                files,
                dirs,
                logical_sum,
                allocated_sum,
                has_dirs,
                ..
            } => {
                let mut live_count = 0usize;
                let mut live_files = 0usize;
                let mut live_dirs = 0usize;
                let mut live_logical = 0u64;
                let mut live_allocated = 0u64;
                for (wi, word) in words.iter_mut().enumerate() {
                    let mut w = *word;
                    while w != 0 {
                        let bit = w.trailing_zeros() as usize;
                        w &= w - 1;
                        let id = Id((wi * 64 + bit) as u32);
                        if (id.0 as usize) < v.slots() && v.live(id) {
                            live_count += 1;
                            if v.is_dir(id) {
                                live_dirs += 1;
                            } else {
                                live_files += 1;
                            }
                            live_logical = live_logical.saturating_add(v.logical(id));
                            live_allocated = live_allocated.saturating_add(v.allocated(id));
                        } else {
                            *word &= !(1u64 << bit);
                        }
                    }
                }
                *count = live_count;
                *files = live_files;
                *dirs = live_dirs;
                *logical_sum = live_logical;
                *allocated_sum = live_allocated;
                *has_dirs = live_dirs > 0;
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

    pub(super) fn summary(&self, v: &Index) -> SelectionSummary {
        match self {
            Self::All { excluded, .. } => {
                let count = v.count().saturating_sub(excluded.len());
                if count == 0 {
                    return SelectionSummary::default();
                }
                let root = v.totals(Id::ROOT);
                let mut files = root.files as usize;
                let mut dirs = v.count().saturating_sub(files);
                if excluded.is_empty() {
                    return SelectionSummary {
                        count,
                        files,
                        dirs,
                        logical: root.logical,
                        allocated: root.allocated,
                    };
                }
                for &id in excluded {
                    if (id.0 as usize) < v.slots() && v.live(id) {
                        if v.is_dir(id) {
                            dirs = dirs.saturating_sub(1);
                        } else {
                            files = files.saturating_sub(1);
                        }
                    }
                }
                let (logical, allocated) = all_selected_bytes(v, excluded);
                SelectionSummary {
                    count: files + dirs,
                    files,
                    dirs,
                    logical,
                    allocated,
                }
            }
            Self::Bits {
                words,
                count,
                files,
                dirs,
                logical_sum,
                allocated_sum,
                has_dirs,
                ..
            } => {
                if *count == 0 {
                    return SelectionSummary::default();
                }
                if !*has_dirs {
                    return SelectionSummary {
                        count: *count,
                        files: *files,
                        dirs: *dirs,
                        logical: *logical_sum,
                        allocated: *allocated_sum,
                    };
                }
                bits_selected_summary(v, words, true)
            }
        }
    }

    /// O(1) summary used during high-frequency live marquee drags; exact ancestor deduplication
    /// runs once when the drag ends via [`Self::summary`].
    pub(super) fn fast_summary(&self, v: &Index) -> SelectionSummary {
        match self {
            Self::All { .. } => self.summary(v),
            Self::Bits {
                count,
                files,
                dirs,
                logical_sum,
                allocated_sum,
                ..
            } => SelectionSummary {
                count: *count,
                files: *files,
                dirs: *dirs,
                logical: *logical_sum,
                allocated: *allocated_sum,
            },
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
        assert_eq!(
            full.summary(&index),
            SelectionSummary {
                count: n + 3,
                files: n,
                dirs: 3,
                logical: (n as u64) * 4096,
                allocated: (n as u64) * 4096,
            }
        );

        // Excluding one file decrements both count and exact byte total.
        let last = *files.last().unwrap();
        full.remove(Some(&index), last);
        assert!(!full.contains(last));
        assert_eq!(
            full.summary(&index),
            SelectionSummary {
                count: n + 2,
                files: n - 1,
                dirs: 3,
                logical: ((n - 1) as u64) * 4096,
                allocated: ((n - 1) as u64) * 4096,
            }
        );

        // Excluding root leaves dir_a (whole) plus dir_b's remaining children (without `last`).
        full.remove(Some(&index), Id::ROOT);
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
        assert_eq!(
            subset.summary(&index),
            SelectionSummary {
                count: n,
                files: n,
                dirs: 0,
                logical: (n as u64) * 4096,
                allocated: (n as u64) * 4096,
            }
        );
        assert!(!subset.contains(dir_a));
        assert!(subset.contains(last));
    }
}
