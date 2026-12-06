use crate::{
    executor::{Cancelled, Generation, Matches, Search},
    parser::Query,
};
use fs_index::{
    EntryId, GlobalEntryId as Key, IndexStore, VolumeId, VolumeIndex,
    sort::{SortColumn, SortOrder},
};
use std::{cmp::Ordering, collections::HashMap, ops::Range, sync::Arc};

#[derive(Default)]
pub struct VolumeSearch {
    sessions: HashMap<VolumeId, Search>,
}
#[derive(Clone)]
struct Source {
    volume: VolumeId,
    ids: Arc<Vec<EntryId>>,
    reverse: bool,
}
impl Source {
    fn at(&self, i: usize) -> Key {
        Key {
            volume: self.volume,
            entry: self.ids[if self.reverse {
                self.ids.len() - 1 - i
            } else {
                i
            }],
        }
    }
}
pub struct MergedRows {
    sources: Vec<Source>,
    column: SortColumn,
    order: SortOrder,
}
impl Default for MergedRows {
    fn default() -> Self {
        Self {
            sources: vec![],
            column: SortColumn::Name,
            order: SortOrder::Asc,
        }
    }
}
struct Cursor<'a> {
    source: Source,
    index: &'a VolumeIndex,
    range: Range<usize>,
}
struct Merge<'a> {
    cursors: Vec<Cursor<'a>>,
    column: SortColumn,
    order: SortOrder,
    left: Vec<u8>,
    right: Vec<u8>,
}
impl Merge<'_> {
    fn compare(&mut self, first: usize, row_a: usize, second: usize, row_b: usize) -> Ordering {
        if first == second {
            return row_a.cmp(&row_b);
        }
        let a = &self.cursors[first];
        let b = &self.cursors[second];
        let left = a.source.at(row_a);
        let right = b.source.at(row_b);
        let (id_a, id_b) = (left.entry, right.entry);
        let cmp = match self.column {
            SortColumn::Name => a.index.lower(id_a).cmp(b.index.lower(id_b)),
            SortColumn::Path => {
                a.index.write_path(id_a, true, &mut self.left);
                b.index.write_path(id_b, true, &mut self.right);
                self.left.cmp(&self.right)
            }
            SortColumn::Extension => a
                .index
                .extension(a.index.ext(id_a))
                .cmp(b.index.extension(b.index.ext(id_b))),
            SortColumn::LogicalSize => a.index.logical(id_a).cmp(&b.index.logical(id_b)),
            SortColumn::AllocSize => a.index.allocated(id_a).cmp(&b.index.allocated(id_b)),
            SortColumn::Modified => a.index.modified(id_a).cmp(&b.index.modified(id_b)),
        };
        let ordered = if self.order == SortOrder::Asc {
            cmp
        } else {
            cmp.reverse()
        };
        ordered.then_with(|| left.volume.cmp(&right.volume))
    }
    fn seek(&mut self, mut skip: usize) {
        // Partition every sorted slice at a pivot from the widest remaining slice.
        // Discard a whole prefix or suffix each round. A volume tie-break gives
        // equal-sized files an unambiguous rank without changing local order.
        let mut cuts = vec![0; self.cursors.len()];
        while skip > 0 {
            let pivot = (0..self.cursors.len())
                .max_by_key(|&i| self.cursors[i].range.len())
                .expect("nonempty page");
            let r = &self.cursors[pivot].range;
            let mid = r.start + r.len() / 2;
            let mut below = 0;
            for (i, cut) in cuts.iter_mut().enumerate() {
                let range = self.cursors[i].range.clone();
                let (mut lo, mut hi) = (range.start, range.end);
                while lo < hi {
                    let m = lo + (hi - lo) / 2;
                    if self.compare(i, m, pivot, mid).is_lt() {
                        lo = m + 1;
                    } else {
                        hi = m;
                    }
                }
                *cut = lo;
                below += lo - range.start;
            }
            if below <= skip {
                for (cursor, &cut) in self.cursors.iter_mut().zip(&cuts) {
                    cursor.range.start = cut;
                }
                if below == skip {
                    break;
                }
                self.cursors[pivot].range.start += 1;
                skip -= below + 1;
            } else {
                for (cursor, &cut) in self.cursors.iter_mut().zip(&cuts) {
                    cursor.range.end = cut;
                }
            }
        }
        // Suffixes excluded during rank selection still follow the requested row.
        for cursor in &mut self.cursors {
            cursor.range.end = cursor.source.ids.len();
        }
    }
}
impl Iterator for Merge<'_> {
    type Item = Key;
    fn next(&mut self) -> Option<Key> {
        let mut best: Option<usize> = None;
        for i in 0..self.cursors.len() {
            if self.cursors[i].range.is_empty() {
                continue;
            }
            if best.is_none_or(|j| {
                self.compare(
                    i,
                    self.cursors[i].range.start,
                    j,
                    self.cursors[j].range.start,
                )
                .is_lt()
            }) {
                best = Some(i);
            }
        }
        let cursor = &mut self.cursors[best?];
        let row = cursor.range.next()?;
        Some(cursor.source.at(row))
    }
}
impl MergedRows {
    #[must_use]
    pub fn requires_comparison(&self) -> bool {
        self.sources.len() > 1
    }
    #[must_use]
    pub fn len(&self) -> usize {
        self.sources.iter().map(|s| s.ids.len()).sum()
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sources.iter().all(|s| s.ids.is_empty())
    }
    /// For merged volumes supply the original revisions. Single-volume pages only
    /// slice the shared IDs and let the caller resolve live entries.
    pub fn page<'a, F: Fn(VolumeId) -> &'a VolumeIndex>(
        &self,
        range: Range<usize>,
        index: F,
    ) -> impl Iterator<Item = Key> + 'a + use<'a, F> {
        let cursors = self
            .sources
            .iter()
            .map(|s| Cursor {
                source: s.clone(),
                index: index(s.volume),
                range: 0..s.ids.len(),
            })
            .collect();
        let mut merge = Merge {
            cursors,
            column: self.column,
            order: self.order,
            left: vec![],
            right: vec![],
        };
        if let [only] = merge.cursors.as_mut_slice() {
            only.range.start = range.start;
        } else if !range.is_empty() {
            merge.seek(range.start);
        }
        merge.take(range.len())
    }
}
impl VolumeSearch {
    /// # Errors
    /// Returns cancellation if superseded during a volume search.
    pub fn prepare<'a>(
        &mut self,
        indices: impl IntoIterator<Item = &'a VolumeIndex>,
        query: &Query,
        column: SortColumn,
        order: SortOrder,
        generation: &Generation,
        ticket: u64,
    ) -> Result<MergedRows, Cancelled> {
        generation.check(ticket)?;
        let mut sources = vec![];
        for index in indices {
            let volume = index.volume.id;
            let (ids, reverse) = match self
                .sessions
                .entry(volume)
                .or_default()
                .run(index, query, column, order, generation, ticket)?
            {
                Matches::Cached(rows) => (rows.shared(), order == SortOrder::Desc),
                Matches::Filtered(ids) => (ids, false),
            };
            sources.push(Source {
                volume,
                ids,
                reverse,
            });
        }
        self.sessions
            .retain(|id, _| sources.iter().any(|s| s.volume == *id));
        Ok(MergedRows {
            sources,
            column,
            order,
        })
    }
    /// # Errors
    /// Returns cancellation before publishing any partial result.
    pub fn run<'a>(
        &mut self,
        store: &'a IndexStore,
        query: &Query,
        col: SortColumn,
        order: SortOrder,
        generation: &Generation,
        ticket: u64,
    ) -> Result<impl Iterator<Item = Key> + 'a, Cancelled> {
        let rows = self.prepare(store.values(), query, col, order, generation, ticket)?;
        Ok(rows.page(0..rows.len(), |id| &store[&id]))
    }
}
