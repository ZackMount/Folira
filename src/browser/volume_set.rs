mod bits;
mod top_level;

use bits::{all_selected_bytes, bits_clear, bits_get, bits_selected_summary, bits_set};
use fs_index::{EntryId as Id, GlobalEntryId as Key, VolumeId, VolumeIndex as Index};
use std::{cell::Cell, collections::HashSet};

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

#[derive(Default, Clone)]
pub(super) struct BulkCache {
    revision: Option<u64>,
    covered: Cell<Option<SelectionSummary>>,
    trash: Cell<Option<top_level::TrashMix>>,
}

impl BulkCache {
    fn at(v: &Index) -> Self {
        Self {
            revision: Some(v.revision().1),
            ..Self::default()
        }
    }
}

/// Compact per-volume selection store for unlimited `Cmd+A` and large `Shift+Click` ranges.
#[derive(Clone)]
pub(super) enum VolumeSet {
    /// Every live entry on the volume (except `excluded`) is selected in `O(1)` memory.
    All {
        identity: u64,
        reuse: u64,
        cache: BulkCache,
        excluded: HashSet<Id>,
        slots: usize,
    },
    /// Dense `1 bit / EntryId` bitset (`~512 KB` for 4M entries) with `O(1)` lookup and toggle.
    Bits {
        identity: u64,
        reuse: u64,
        cache: BulkCache,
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
        Self::from_partition(v, ids, &[])
    }

    pub(super) fn from_partition(v: &Index, ids: &[Id], hidden: &[Id]) -> Option<Self> {
        let visible = ids.len() - hidden.len();
        if visible == 0 || v.count() == 0 {
            return None;
        }
        if visible == v.count() {
            return Some(Self::All {
                identity: v.revision().0,
                reuse: v.reuse_epoch(),
                cache: BulkCache::at(v),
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
        let removed = fs_query::volumes::Removed::new(hidden);
        for &id in ids {
            if !removed.contains(id)
                && (id.0 as usize) < v.slots()
                && v.live(id)
                && bits_set(&mut words, id)
            {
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
            cache: BulkCache::at(v),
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
            cache: BulkCache::at(v),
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
                cache,
                words,
                count,
                files,
                dirs,
                logical_sum,
                allocated_sum,
                has_dirs,
            } => {
                *cache = BulkCache::at(v);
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

    fn cache(&self) -> &BulkCache {
        match self {
            Self::All { cache, .. } | Self::Bits { cache, .. } => cache,
        }
    }

    pub(super) fn insert(&mut self, v: &Index, id: Id) {
        self.membership_change(Some(v), id, true);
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
        self.membership_change(v, id, false);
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

    // Selection is a snapshot: extending the index must never silently
    // select newly created entries or recycled slots.
    fn materialize_if_grown(&mut self, v: &Index) {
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
                cache: BulkCache::default(),
                words,
                count: 0,
                files: 0,
                dirs: 0,
                logical_sum: 0,
                allocated_sum: 0,
                has_dirs: false,
            };
        }
    }

    pub(super) fn retain(&mut self, v: &Index) -> bool {
        if v.revision().0 != self.identity() {
            return false;
        }
        self.materialize_if_grown(v);
        if self.cache().revision == Some(v.revision().1) {
            return !self.is_empty_for(v);
        }
        if let Self::Bits {
            words,
            reuse,
            cache,
            count,
            ..
        } = self
        {
            let Some(ids) = v.reused_since(*reuse) else {
                return false;
            };
            let mut removed = false;
            for id in ids {
                removed |= bits_clear(words, id);
            }
            *reuse = v.reuse_epoch();
            // The index journal includes ancestors for size changes and descendants
            // for moves. A gap in that journal requires a full reconciliation.
            if !removed
                && let Some(previous) = cache.revision
                && let Some(changes) = v.dirty_since((v.revision().0, previous))
                && !changes.iter().any(|&id| bits_get(words, id))
            {
                cache.revision = Some(v.revision().1);
                return *count > 0;
            }
        }
        match self {
            Self::All {
                excluded, cache, ..
            } => {
                *cache = BulkCache::at(v);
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
                cache,
                ..
            } => {
                *cache = BulkCache::at(v);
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
        let cache = self.cache();
        if cache.revision == Some(v.revision().1)
            && let Some(value) = cache.covered.get()
        {
            return value;
        }
        let value = self.exact_summary(v);
        cache.covered.set(Some(value));
        value
    }
    fn exact_summary(&self, v: &Index) -> SelectionSummary {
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
    fn bulk_cache_skips_unrelated_journal_edits_but_tracks_covered_children_and_reuse() {
        let (mut v, a, b, files) = build_large_index(10_000);
        let mut ids: Vec<_> = files.iter().step_by(2).copied().collect();
        ids.push(a);
        let mut set = VolumeSet::from_ids(&v, &ids).unwrap();
        let before = set.summary(&v);
        assert_eq!(set.trash_mix(&v), (false, true));
        for i in 1..64 {
            v.update(files[1], file_meta(101, i));
            assert!(set.retain(&v));
            assert_eq!(set.cache().covered.get(), Some(before));
            assert!(set.cache().trash.get().is_some());
        }
        let child = v.insert(a, b"inside.rs", file_meta(50000, 100)).unwrap();
        assert!(set.retain(&v));
        assert!(set.cache().covered.get().is_none());
        assert_eq!(set.summary(&v).allocated, before.allocated + 100);
        assert!(!set.contains(child));
        v.move_entry(child, b, b"moved.rs").unwrap();
        assert!(set.retain(&v));
        assert_eq!(set.summary(&v), before);
        v.remove(files[0]);
        let fresh = v.insert(a, b"reused.rs", file_meta(50001, 9)).unwrap();
        assert_eq!(files[0], fresh);
        assert!(set.retain(&v));
        assert!(!set.contains(fresh));
        let final_summary = set.summary(&v);
        assert_eq!(final_summary.count, before.count - 1);
        assert_eq!(final_summary.allocated, before.allocated - 4096 + 9);
    }

    #[test]
    fn menu_updates_incrementally_and_ignores_selected_descendants() {
        let (mut v, a, _, files) = build_large_index(6000);
        let tail = files[5998];
        assert!(v.set_trashed_single(tail, true));
        let mut set = VolumeSet::from_ids(&v, &files[..5000]).unwrap();
        assert_eq!(set.trash_mix(&v), (false, true));
        set.insert(&v, tail);
        assert!(set.cache().trash.get().is_some());
        assert_eq!(set.trash_mix(&v), (true, true));
        set.remove(Some(&v), files[3500]);
        assert!(set.cache().trash.get().is_some());
        set.remove(Some(&v), tail);
        assert!(set.cache().trash.get().is_none());
        assert_eq!(set.trash_mix(&v), (false, true));
        set.insert(&v, a);
        assert_eq!(set.trash_mix(&v), (false, true));
        set.insert(&v, tail);
        assert_eq!(set.trash_mix(&v), (false, true));
        set.remove(Some(&v), a);
        assert_eq!(set.trash_mix(&v), (true, true));
    }

    #[test]
    fn journal_overflow_forces_exact_recount() {
        let (mut v, _, _, files) = build_large_index(12_000);
        let mut set = VolumeSet::from_ids(&v, &files[..10_000]).unwrap();
        let before = set.summary(&v);
        let stamp = v.revision();
        v.update(files[0], file_meta(100, 5));
        for i in 1..=4200 {
            v.update(files[10_000], file_meta(10_100, i));
        }
        assert!(v.dirty_since(stamp).is_none());
        assert!(set.retain(&v));
        assert_eq!(set.summary(&v).logical, before.logical - 4096 + 5);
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
