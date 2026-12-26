use super::{EntryId, VolumeIndex};
use rayon::prelude::*;
use std::{
    cmp::Ordering,
    collections::VecDeque,
    sync::{Arc, Mutex},
};
mod name;
mod path;

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortColumn {
    Name,
    Path,
    LogicalSize,
    AllocSize,
    Modified,
    Created,
    Extension,
}
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortOrder {
    Asc,
    Desc,
}
#[derive(Default)]
pub(super) struct SortedViews {
    recent: Mutex<Vec<View>>,
    retired: Mutex<Vec<Arc<Vec<EntryId>>>>,
    changes: VecDeque<(u64, EntryId)>,
    pub(super) floor: u64,
    defer_drop: bool,
    explicit_warm: bool,
}
struct View {
    column: SortColumn,
    files_only: bool,
    revision: u64,
    ids: Arc<Vec<EntryId>>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("sorting cancelled")]
pub struct Cancelled;

fn check(cancel: &(impl Fn() -> bool + Sync)) -> Result<(), Cancelled> {
    if cancel() { Err(Cancelled) } else { Ok(()) }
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
    pub created: u64,
    pub dataless: u64,
    pub flags: u64,
}
impl Changes {
    #[must_use]
    pub fn affects(self, old: Self, column: SortColumn) -> bool {
        self.entries != old.entries
            || match column {
                SortColumn::LogicalSize => self.logical != old.logical,
                SortColumn::AllocSize => self.allocated != old.allocated,
                SortColumn::Modified => self.modified != old.modified,
                SortColumn::Created => self.created != old.created,
                _ => false,
            }
    }
}
// Each worker owns its scatter buffer. Disjoint output buckets can then
// gather slices in parallel without shared writes or an unsafe scatter.
fn radix(
    rows: &mut [EntryId],
    key: &(impl Fn(EntryId) -> u64 + Sync),
    cancel: &(impl Fn() -> bool + Sync),
) -> Result<(), Cancelled> {
    check(cancel)?;
    if rows.len() < 32768 {
        radsort::sort_by_key(rows, |&id| key(id));
        return Ok(());
    }
    let (min, max) = rows
        .par_chunks(8192)
        .map(|chunk| {
            check(cancel)?;
            Ok(chunk
                .iter()
                .map(|&id| key(id))
                .fold((u64::MAX, 0), |(a, b), k| (a.min(k), b.max(k))))
        })
        .try_reduce(|| (u64::MAX, 0), |(a, b), (c, d)| Ok((a.min(c), b.max(d))))?;
    if min == max {
        return Ok(());
    }
    let shift = (min ^ max).ilog2().saturating_sub(7);
    let digit = |id| ((key(id) >> shift) & 255) as usize;
    let chunks: Vec<_> = rows
        .par_chunks(32768)
        .map(|chunk| {
            check(cancel)?;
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
            Ok((offsets, packed))
        })
        .collect::<Result<_, Cancelled>>()?;
    let mut rest = rows;
    let mut buckets = Vec::with_capacity(256);
    for i in 0..256 {
        let len = chunks.iter().map(|(o, _)| o[i + 1] - o[i]).sum();
        let (bucket, tail) = rest.split_at_mut(len);
        rest = tail;
        buckets.push(bucket);
    }
    buckets
        .par_iter_mut()
        .enumerate()
        .try_for_each(|(i, out)| {
            check(cancel)?;
            let mut start = 0;
            for (offsets, packed) in &chunks {
                let part = &packed[offsets[i]..offsets[i + 1]];
                out[start..start + part.len()].copy_from_slice(part);
                start += part.len();
            }
            Ok(())
        })?;
    drop(chunks);
    if shift != 0 {
        buckets
            .into_par_iter()
            .filter(|x| x.len() > 1)
            .try_for_each(|part| radix(part, key, cancel))?;
    }
    check(cancel)
}
impl VolumeIndex {
    /// # Panics
    /// Panics if the sort cache mutex was poisoned or the index invariants fail.
    pub fn sort_ids(&self, ids: &mut [EntryId], column: SortColumn) {
        self.try_sort_ids(ids, column, &|| false)
            .expect("uncancelled sort");
    }
    /// # Errors
    /// Stops at the next bounded chunk after cancellation.
    pub fn try_sort_ids(
        &self,
        ids: &mut [EntryId],
        column: SortColumn,
        cancel: &(impl Fn() -> bool + Sync),
    ) -> Result<(), Cancelled> {
        check(cancel)?;
        match column {
            SortColumn::Name => name::sort_names(self, ids, cancel),
            SortColumn::Path if ids.len() <= 4096 => path::sort_sparse(self, ids, cancel),
            SortColumn::Path => {
                let paths = path::Prefixes::build(self, cancel)?;
                text_sort(
                    ids,
                    |a, b| paths.compare(self, a, b).then(a.cmp(&b)),
                    cancel,
                )
            }
            SortColumn::Modified => {
                if !ids.is_sorted() {
                    radsort::sort_by_key(ids, |id| id.0);
                }
                radix(
                    ids,
                    &|n| self.modified(n).cast_unsigned() ^ (1 << 63),
                    cancel,
                )
            }
            SortColumn::Created => {
                if !ids.is_sorted() {
                    radsort::sort_by_key(ids, |id| id.0);
                }
                radix(
                    ids,
                    &|n| self.created_raw(n).cast_unsigned() ^ (1 << 63),
                    cancel,
                )
            }
            SortColumn::LogicalSize => {
                if !ids.is_sorted() {
                    radsort::sort_by_key(ids, |id| id.0);
                }
                radix(ids, &|n| self.logical(n), cancel)
            }
            SortColumn::AllocSize => {
                if !ids.is_sorted() {
                    radsort::sort_by_key(ids, |id| id.0);
                }
                radix(ids, &|n| self.allocated(n), cancel)
            }
            SortColumn::Extension => {
                // A narrow search should not sort a whole high-cardinality dictionary.
                if ids.len() < self.names.stats.len() / 8 {
                    return text_sort(ids, |a, b| self.compare_key(column, a, b), cancel);
                }
                let mut order: Vec<_> = (0..self.names.stats.len() as u32).collect();
                text_sort(
                    &mut order,
                    |a, b| self.extension(a).cmp(self.extension(b)),
                    cancel,
                )?;
                let mut ranks = vec![0u32; order.len()];
                for (rank, i) in order.into_iter().enumerate() {
                    if rank % 8192 == 0 {
                        check(cancel)?;
                    }
                    ranks[i as usize] = rank as u32;
                }
                if !ids.is_sorted() {
                    radsort::sort_by_key(ids, |id| id.0);
                }
                radix(ids, &|n| u64::from(ranks[self.ext(n) as usize]), cancel)
            }
        }
    }
    #[must_use]
    pub fn dirty_since(&self, revision: (u64, u64)) -> Option<Vec<EntryId>> {
        if revision.0 != self.identity || revision.1 < self.views.floor {
            return None;
        }
        let mut ids: Vec<_> = self
            .views
            .changes
            .iter()
            .filter(|(r, _)| *r > revision.1)
            .map(|&(_, id)| id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        Some(ids)
    }
    pub(super) fn mark_dirty(&mut self, id: EntryId) {
        let revision = self.generation + 1;
        if self.views.floor == revision {
            return;
        }
        if self.views.changes.len() == 4096 {
            let (first, _) = self.views.changes.pop_front().expect("full journal");
            self.views.floor = first;
            while self.views.changes.front().is_some_and(|(r, _)| *r == first) {
                self.views.changes.pop_front();
            }
            if first == revision {
                return;
            }
        }
        self.views.changes.push_back((revision, id));
    }
    pub(super) fn mark_all_dirty(&mut self) {
        self.views.floor = self.generation + 1;
        self.views.changes.clear();
    }
    pub fn defer_sort_drop(&mut self) {
        self.views.defer_drop = true;
    }
    /// # Panics
    /// Panics if the sort cache mutex was poisoned or the index invariants fail.
    pub fn take_retired_sorts(&self) -> Vec<Arc<Vec<EntryId>>> {
        std::mem::take(&mut *self.views.retired.lock().expect("retired views"))
    }
    #[must_use]
    pub fn compare_key(&self, column: SortColumn, a: EntryId, b: EntryId) -> Ordering {
        match column {
            SortColumn::Name => self.lower(a).cmp(self.lower(b)),
            SortColumn::Path => path::compare_names(self, a, b),
            SortColumn::LogicalSize => self.logical(a).cmp(&self.logical(b)),
            SortColumn::AllocSize => self.allocated(a).cmp(&self.allocated(b)),
            SortColumn::Modified => self.modified(a).cmp(&self.modified(b)),
            SortColumn::Created => self.created_raw(a).cmp(&self.created_raw(b)),
            SortColumn::Extension => self.extension(self.ext(a)).cmp(self.extension(self.ext(b))),
        }
        .then(a.cmp(&b))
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
        self.generation += 1;
    }
    /// # Panics
    /// Panics if the sort cache mutex was poisoned or the index invariants fail.
    pub fn sorted(&self, column: SortColumn, order: SortOrder) -> Rows {
        self.try_sorted(column, order, &|| false)
            .expect("uncancelled sort")
    }
    /// # Panics
    /// Panics if the sort cache mutex was poisoned or the index invariants fail.
    /// # Errors
    /// Cancelled views are never added to the cache.
    pub fn try_sorted(
        &self,
        column: SortColumn,
        order: SortOrder,
        cancel: &(impl Fn() -> bool + Sync),
    ) -> Result<Rows, Cancelled> {
        self.try_sorted_scope(column, order, false, cancel)
    }
    /// # Panics
    /// Panics if the sort cache mutex was poisoned or the index invariants fail.
    /// # Errors
    /// Cancelled views are never added to the cache.
    pub fn try_sorted_files(
        &self,
        column: SortColumn,
        order: SortOrder,
        cancel: &(impl Fn() -> bool + Sync),
    ) -> Result<Rows, Cancelled> {
        self.try_sorted_scope(column, order, true, cancel)
    }
    fn try_sorted_scope(
        &self,
        column: SortColumn,
        order: SortOrder,
        files_only: bool,
        cancel: &(impl Fn() -> bool + Sync),
    ) -> Result<Rows, Cancelled> {
        check(cancel)?;
        if let Some(rows) = self.cached_scope(column, order, files_only) {
            return Ok(rows);
        }
        let old = self
            .views
            .recent
            .lock()
            .expect("sort cache")
            .iter()
            .find(|v| v.column == column && v.files_only == files_only)
            .map(|v| (v.revision, v.ids.clone()));
        let ids = if let Some((revision, old)) = old
            && let Some(dirty) = self.dirty_since((self.identity, revision))
        {
            self.merge_sort(&old, dirty, column, files_only, cancel)?
        } else if files_only && let Some(all) = self.cached_scope(column, SortOrder::Asc, false) {
            // Preserve the already-sorted all-entries permutation without re-sorting.
            let mut ids = Vec::with_capacity(all.ids.len());
            for page in all.ids.chunks(8192) {
                check(cancel)?;
                ids.extend(page.iter().copied().filter(|&id| !self.is_dir(id)));
            }
            ids
        } else if column == SortColumn::Path {
            let mut ids = vec![EntryId::NONE; self.count()];
            path::walk_order(self, &mut ids, cancel)?;
            if files_only {
                ids.retain(|&id| !self.is_dir(id));
            }
            ids
        } else {
            let mut ids = Vec::with_capacity(self.count());
            for page in (0..self.slots()).step_by(8192) {
                check(cancel)?;
                ids.extend(
                    (page..(page + 8192).min(self.slots()))
                        .map(|i| EntryId(i as u32))
                        .filter(|&id| self.live(id) && (!files_only || !self.is_dir(id))),
                );
            }
            self.try_sort_ids(&mut ids, column, cancel)?;
            ids
        };
        check(cancel)?;
        let ids = Arc::new(ids);
        let mut recent = self.views.recent.lock().expect("sort cache");
        let previous = recent
            .iter()
            .position(|v| v.column == column && v.files_only == files_only)
            .map(|i| recent.remove(i));
        recent.push(View {
            column,
            files_only,
            revision: self.generation,
            ids: ids.clone(),
        });
        let limit = if self.views.explicit_warm { 4 } else { 2 };
        let oldest = (recent.len() > limit).then(|| recent.remove(0));
        drop(recent);
        if self.views.defer_drop {
            self.views
                .retired
                .lock()
                .expect("retired views")
                .extend(previous.into_iter().chain(oldest).map(|v| v.ids));
        }
        Ok(Rows { ids, order })
    }
    fn merge_sort(
        &self,
        old: &[EntryId],
        dirty: Vec<EntryId>,
        col: SortColumn,
        files_only: bool,
        cancel: &(impl Fn() -> bool + Sync),
    ) -> Result<Vec<EntryId>, Cancelled> {
        let mut mask = vec![0u64; self.slots().div_ceil(64)];
        for &id in &dirty {
            mask[id.i() / 64] |= 1 << (id.i() % 64);
        }
        let mut changed: Vec<_> = dirty
            .into_iter()
            .filter(|&id| self.live(id) && (!files_only || !self.is_dir(id)))
            .collect();
        changed.sort_unstable_by(|&a, &b| self.compare_key(col, a, b));
        let mut ids = Vec::with_capacity(self.count());
        let mut tail = old;
        for new in changed {
            check(cancel)?;
            let mut lo = 0;
            let mut hi = tail.len();
            while lo < hi {
                let mid = usize::midpoint(lo, hi);
                // Dirty positions have no sortable key. Compare the next
                // surviving key in the search interval, if one exists.
                let mut pivot = mid;
                while pivot < hi && marked(&mask, tail[pivot]) {
                    pivot += 1;
                }
                if pivot == hi {
                    hi = mid;
                    continue;
                }
                if self.compare_key(col, tail[pivot], new).is_lt() {
                    lo = pivot + 1;
                } else {
                    hi = mid;
                }
            }
            extend_clean(&mut ids, &tail[..lo], &mask, cancel)?;
            ids.push(new);
            tail = &tail[lo..];
        }
        extend_clean(&mut ids, tail, &mask, cancel)?;
        Ok(ids)
    }
    /// # Panics
    /// Panics if the sort cache mutex was poisoned or the index invariants fail.
    #[must_use]
    pub fn cached(&self, column: SortColumn, order: SortOrder) -> Option<Rows> {
        self.cached_scope(column, order, false)
    }
    fn cached_scope(&self, column: SortColumn, order: SortOrder, files_only: bool) -> Option<Rows> {
        let mut recent = self.views.recent.lock().expect("sort cache");
        let i = recent
            .iter()
            .position(|v| v.column == column && v.files_only == files_only)?;
        let v = &recent[i];
        let r = v.revision;
        if self.changes.affects(
            Changes {
                entries: self.changes.entries.min(r),
                logical: self.changes.logical.min(r),
                allocated: self.changes.allocated.min(r),
                modified: self.changes.modified.min(r),
                created: self.changes.created.min(r),
                dataless: 0,
                flags: 0,
            },
            column,
        ) {
            return None;
        }
        let v = recent.remove(i);
        let ids = v.ids.clone();
        recent.push(v);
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

// Bounded leaf sorts preserve comparator ordering even when a newer request
// arrives. Cancellation is checked between leaves and merge blocks.
fn text_sort<T: Copy + Send + Sync>(
    ids: &mut [T],
    cmp: impl Fn(T, T) -> Ordering + Sync,
    cancel: &(impl Fn() -> bool + Sync),
) -> Result<(), Cancelled> {
    const RUN: usize = 2048;
    if ids.len() <= RUN {
        check(cancel)?;
        ids.sort_unstable_by(|&a, &b| cmp(a, b));
        return check(cancel);
    }
    ids.par_chunks_mut(RUN).try_for_each(|chunk| {
        check(cancel)?;
        chunk.sort_unstable_by(|&a, &b| cmp(a, b));
        Ok(())
    })?;
    let mut scratch = ids.to_vec();
    let len = ids.len();
    for width in std::iter::successors(Some(RUN), |w| w.checked_mul(2)).take_while(|&w| w < len) {
        scratch
            .par_chunks_mut(width * 2)
            .zip(ids.par_chunks(width * 2))
            .try_for_each(|(out, input)| {
                let (left, right) = input.split_at(width.min(input.len()));
                let (mut a, mut b) = (0, 0);
                for (i, slot) in out.iter_mut().enumerate() {
                    if i % 2048 == 0 {
                        check(cancel)?;
                    }
                    if b == right.len() || a < left.len() && !cmp(left[a], right[b]).is_gt() {
                        *slot = left[a];
                        a += 1;
                    } else {
                        *slot = right[b];
                        b += 1;
                    }
                }
                Ok(())
            })?;
        for (out, source) in ids.chunks_mut(8192).zip(scratch.chunks(8192)) {
            check(cancel)?;
            out.copy_from_slice(source);
        }
    }
    check(cancel)
}

fn marked(mask: &[u64], id: EntryId) -> bool {
    mask[id.i() / 64] & (1 << (id.i() % 64)) != 0
}
fn extend_clean(
    out: &mut Vec<EntryId>,
    ids: &[EntryId],
    mask: &[u64],
    cancel: &(impl Fn() -> bool + Sync),
) -> Result<(), Cancelled> {
    for page in ids.chunks(8192) {
        check(cancel)?;
        out.extend(page.iter().copied().filter(|&id| !marked(mask, id)));
    }
    Ok(())
}
