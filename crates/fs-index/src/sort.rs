use super::{EntryId, VolumeIndex};
use rayon::prelude::*;
use std::sync::{Arc, OnceLock};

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
    columns: [OnceLock<Arc<Vec<EntryId>>>; 6],
}
#[derive(Clone, Copy)]
pub struct Rows<'a> {
    ids: &'a Arc<Vec<EntryId>>,
    order: SortOrder,
}
impl Rows<'_> {
    #[must_use]
    pub fn shared(self) -> Arc<Vec<EntryId>> {
        Arc::clone(self.ids)
    }
    #[must_use]
    pub fn len(self) -> usize {
        self.ids.len()
    }
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.ids.is_empty()
    }
    #[must_use]
    pub fn at(self, row: usize) -> EntryId {
        self.ids[if self.order == SortOrder::Asc {
            row
        } else {
            self.len() - 1 - row
        }]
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
    pub(super) fn changed(&mut self) {
        self.generation += 1;
        for column in &mut self.views.columns {
            if column.get().is_some() {
                column.take();
            }
        }
    }
    pub(super) fn metadata_changed(&mut self, logical: bool, allocated: bool, modified: bool) {
        self.generation += 1;
        for (changed, column) in [
            (logical, SortColumn::LogicalSize),
            (allocated, SortColumn::AllocSize),
            (modified, SortColumn::Modified),
        ] {
            if changed {
                self.views.columns[column as usize].take();
            }
        }
    }
    pub fn sorted(&self, column: SortColumn, order: SortOrder) -> Rows<'_> {
        let ids = self.views.columns[column as usize].get_or_init(|| {
            let mut ids = Vec::with_capacity(self.count());
            ids.extend(self.ids());
            self.sort_ids(&mut ids, column);
            Arc::new(ids)
        });
        Rows { ids, order }
    }
    #[must_use]
    pub fn cached(&self, column: SortColumn, order: SortOrder) -> Option<Rows<'_>> {
        self.views.columns[column as usize]
            .get()
            .map(|ids| Rows { ids, order })
    }
    pub fn warm_numeric(&mut self) {
        for col in [
            SortColumn::LogicalSize,
            SortColumn::AllocSize,
            SortColumn::Modified,
        ] {
            self.sorted(col, SortOrder::Desc);
        }
    }
}
