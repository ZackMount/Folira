use super::{EntryId, VolumeIndex};
use rayon::prelude::*;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortColumn {
    Name,
    Path,
    LogicalSize,
    AllocSize,
    Modified,
    Extension,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortOrder {
    Asc,
    Desc,
}
#[derive(Default)]
pub(super) struct SortedViews {
    recent: Mutex<Vec<(SortColumn, Arc<Vec<EntryId>>)>>,
    explicit_warm: bool,
}
#[derive(Clone)]
pub struct Rows {
    ids: Arc<Vec<EntryId>>,
    order: SortOrder,
}
impl Rows {
    #[must_use]
    pub fn shared(&self) -> Arc<Vec<EntryId>> {
        self.ids.clone()
    }
    #[must_use]
    pub fn len(&self) -> usize {
        self.ids.len()
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
    #[must_use]
    pub fn at(&self, row: usize) -> EntryId {
        self.ids[if self.order == SortOrder::Asc {
            row
        } else {
            self.len() - 1 - row
        }]
    }
}
// Revision stamps distinguish membership/name changes from independent metadata keys.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Changes {
    pub entries: u64,
    pub logical: u64,
    pub allocated: u64,
    pub modified: u64,
    pub dataless: u64,
}
impl Changes {
    #[must_use]
    pub fn affects(self, old: Self, column: SortColumn) -> bool {
        self.entries != old.entries
            || match column {
                SortColumn::LogicalSize => self.logical != old.logical,
                SortColumn::AllocSize => self.allocated != old.allocated,
                SortColumn::Modified => self.modified != old.modified,
                _ => false,
            }
    }
}
// Each worker owns its scatter buffer. Disjoint output buckets can then
// gather slices in parallel without shared writes or an unsafe scatter.
fn radix(rows: &mut [EntryId], key: &(impl Fn(EntryId) -> u64 + Sync)) {
    if rows.len() < 32768 {
        radsort::sort_by_key(rows, |&id| key(id));
        return;
    }
    let (min, max) = rows
        .par_iter()
        .map(|&id| {
            let k = key(id);
            (k, k)
        })
        .reduce(|| (u64::MAX, 0), |(a, b), (c, d)| (a.min(c), b.max(d)));
    if min == max {
        return;
    }
    let shift = (min ^ max).ilog2().saturating_sub(7);
    let digit = |id| ((key(id) >> shift) & 255) as usize;
    let chunks: Vec<_> = rows
        .par_chunks(32768)
        .map(|chunk| {
            let mut offsets = [0usize; 257];
            for &id in chunk {
                offsets[digit(id) + 1] += 1;
            }
            for i in 1..257 {
                offsets[i] += offsets[i - 1];
            }
            let mut next = offsets;
            let mut packed = vec![EntryId::NONE; chunk.len()];
            for &id in chunk {
                let pos = &mut next[digit(id)];
                packed[*pos] = id;
                *pos += 1;
            }
            (offsets, packed)
        })
        .collect();
    let mut rest = rows;
    let mut buckets = Vec::with_capacity(256);
    for i in 0..256 {
        let len = chunks.iter().map(|(o, _)| o[i + 1] - o[i]).sum();
        let (bucket, tail) = rest.split_at_mut(len);
        rest = tail;
        buckets.push(bucket);
    }
    buckets.par_iter_mut().enumerate().for_each(|(i, out)| {
        let mut start = 0;
        for (offsets, packed) in &chunks {
            let part = &packed[offsets[i]..offsets[i + 1]];
            out[start..start + part.len()].copy_from_slice(part);
            start += part.len();
        }
    });
    drop(chunks);
    if shift != 0 {
        buckets
            .into_par_iter()
            .filter(|x| x.len() > 1)
            .for_each(|part| radix(part, key));
    }
}
impl VolumeIndex {
    pub fn sort_ids(&self, ids: &mut [EntryId], column: SortColumn) {
        use SortColumn::{AllocSize, Extension, LogicalSize, Modified, Name, Path};
        match column {
            Name => ids.par_sort_unstable_by_key(|&n| self.lower(n)),
            Path => {
                // Share parent prefixes across siblings. Comparisons stream the
                // prefix and leaf without allocating a full path for every file.
                let prefixes: rustc_hash::FxHashMap<_, _> = self
                    .dirs
                    .keys()
                    .map(|&dir| {
                        let mut prefix = Vec::new();
                        self.write_path(dir, true, &mut prefix);
                        if !prefix.ends_with(b"/") {
                            prefix.push(b'/');
                        }
                        (dir, prefix)
                    })
                    .collect();
                let parts = |id| {
                    if id == EntryId::ROOT {
                        (&self.names.mount[..], &[][..])
                    } else {
                        (&prefixes[&self.parent(id)][..], self.lower(id))
                    }
                };
                ids.par_sort_unstable_by(|&a, &b| {
                    let (left, x) = parts(a);
                    let (right, y) = parts(b);
                    if left == right {
                        x.cmp(y)
                    } else {
                        left.iter().chain(x).cmp(right.iter().chain(y))
                    }
                });
            }
            _ => {
                let mut ranks = vec![];
                if column == Extension {
                    ranks.extend(0..self.names.stats.len());
                    let mut order = ranks.clone();
                    order.sort_unstable_by_key(|&i| self.extension(i as u16));
                    for (rank, i) in order.into_iter().enumerate() {
                        ranks[i] = rank;
                    }
                }
                let key = |n| match column {
                    Modified => self.modified(n).cast_unsigned() ^ (1 << 63),
                    LogicalSize => self.logical(n),
                    AllocSize => self.allocated(n),
                    Extension => ranks[self.ext(n) as usize] as u64,
                    _ => unreachable!(),
                };
                radix(ids, &key);
            }
        }
    }
    #[must_use]
    pub fn changes(&self) -> Changes {
        self.changes
    }
    pub(super) fn changed(&mut self) {
        self.changes.entries = self.generation + 1;
        self.invalidate();
    }
    /// Mutation count for checkpoint scheduling, independent of publication batches.
    #[must_use]
    pub fn edits(&self) -> u64 {
        self.edits
    }
    pub(super) fn invalidate(&mut self) {
        self.edits += 1;
        if let Some(batch) = &mut self.batch {
            batch.changed = true;
            return;
        }
        self.publish_changes();
    }
    pub(super) fn publish_changes(&mut self) {
        let prior = self.generation;
        let changes = self.changes;
        self.views
            .recent
            .get_mut()
            .expect("exclusive sort cache")
            .retain(|(column, _)| {
                changes.entries <= prior
                    && match column {
                        SortColumn::LogicalSize => changes.logical <= prior,
                        SortColumn::AllocSize => changes.allocated <= prior,
                        SortColumn::Modified => changes.modified <= prior,
                        _ => true,
                    }
            });
        self.generation += 1;
    }
    /// # Panics
    /// A previous panic poisoned the sort cache.
    pub fn sorted(&self, column: SortColumn, order: SortOrder) -> Rows {
        if let Some(rows) = self.cached(column, order) {
            return rows;
        }
        let mut ids = Vec::with_capacity(self.count());
        ids.extend(self.ids());
        self.sort_ids(&mut ids, column);
        let ids = Arc::new(ids);
        let mut recent = self.views.recent.lock().expect("sort cache");
        recent.retain(|(key, _)| *key != column);
        recent.push((column, ids.clone()));
        // Explicit warm_numeric callers retain three numeric views plus one text view.
        if recent.len() > if self.views.explicit_warm { 4 } else { 2 } {
            recent.remove(0);
        }
        Rows { ids, order }
    }
    /// # Panics
    /// A previous panic poisoned the sort cache.
    #[must_use]
    pub fn cached(&self, column: SortColumn, order: SortOrder) -> Option<Rows> {
        let mut recent = self.views.recent.lock().expect("sort cache");
        let i = recent.iter().position(|(key, _)| *key == column)?;
        let entry = recent.remove(i);
        let ids = entry.1.clone();
        recent.push(entry);
        Some(Rows { ids, order })
    }
    pub fn warm_numeric(&mut self) {
        self.views.explicit_warm = true;
        for col in [
            SortColumn::LogicalSize,
            SortColumn::AllocSize,
            SortColumn::Modified,
        ] {
            self.sorted(col, SortOrder::Desc);
        }
    }
}
