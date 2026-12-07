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
    recent: Vec<MergedOrder>,
}
struct MergedOrder {
    column: SortColumn,
    order: SortOrder,
    sources: Vec<Source>,
    root: Arc<Node>,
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
// Each merge level records one source bit per result and the rank at each
// word boundary. Paging an older view never compares mutable names or paths.
struct Word {
    right: u64,
    before: usize,
}
enum Node {
    Leaf(Source),
    Pair {
        left: Arc<Node>,
        right: Arc<Node>,
        words: Vec<Word>,
        len: usize,
    },
}
impl Node {
    fn len(&self) -> usize {
        match self {
            Self::Leaf(source) => source.ids.len(),
            Self::Pair { len, .. } => *len,
        }
    }
    fn at(&self, i: usize) -> Key {
        match self {
            Self::Leaf(source) => source.at(i),
            Self::Pair {
                left, right, words, ..
            } => {
                let word = &words[i / 64];
                let bit = 1u64 << (i % 64);
                let rank = word.before + (word.right & (bit - 1)).count_ones() as usize;
                if word.right & bit == 0 {
                    left.at(i - rank)
                } else {
                    right.at(rank)
                }
            }
        }
    }
    fn for_each_source(&self, f: &mut impl FnMut(VolumeId, &[EntryId])) {
        match self {
            Self::Leaf(source) => f(source.volume, &source.ids),
            Self::Pair { left, right, .. } => {
                left.for_each_source(f);
                right.for_each_source(f);
            }
        }
    }
}
struct Merge<'a> {
    indices: HashMap<VolumeId, &'a VolumeIndex>,
    column: SortColumn,
    order: SortOrder,
    left: Vec<u8>,
    right: Vec<u8>,
    generation: &'a Generation,
    ticket: u64,
}
impl Merge<'_> {
    fn compare(&mut self, left: Key, right: Key) -> Ordering {
        let a = self.indices[&left.volume];
        let b = self.indices[&right.volume];
        let (x, y) = (left.entry, right.entry);
        let cmp = match self.column {
            SortColumn::Name => a.lower(x).cmp(b.lower(y)),
            SortColumn::Path => {
                a.write_path(x, true, &mut self.left);
                b.write_path(y, true, &mut self.right);
                self.left.cmp(&self.right)
            }
            SortColumn::Extension => a.extension(a.ext(x)).cmp(b.extension(b.ext(y))),
            SortColumn::LogicalSize => a.logical(x).cmp(&b.logical(y)),
            SortColumn::AllocSize => a.allocated(x).cmp(&b.allocated(y)),
            SortColumn::Modified => a.modified(x).cmp(&b.modified(y)),
        };
        let ordered = if self.order == SortOrder::Asc {
            cmp
        } else {
            cmp.reverse()
        };
        ordered.then_with(|| left.volume.cmp(&right.volume))
    }
    fn build(&mut self, sources: &[Source]) -> Result<Arc<Node>, Cancelled> {
        if let [only] = sources {
            return Ok(Arc::new(Node::Leaf(only.clone())));
        }
        let (a, b) = sources.split_at(sources.len() / 2);
        let left = self.build(a)?;
        let right = self.build(b)?;
        let len = left.len() + right.len();
        let mut words = Vec::with_capacity(len.div_ceil(64));
        let (mut x, mut y) = (0, 0);
        for start in (0..len).step_by(64) {
            if start % 8192 == 0 {
                self.generation.check(self.ticket)?;
            }
            let mut word = Word {
                right: 0,
                before: y,
            };
            for bit in 0..(len - start).min(64) {
                if x == left.len()
                    || y < right.len() && self.compare(left.at(x), right.at(y)).is_gt()
                {
                    word.right |= 1 << bit;
                    y += 1;
                } else {
                    x += 1;
                }
            }
            words.push(word);
        }
        Ok(Arc::new(Node::Pair {
            left,
            right,
            words,
            len,
        }))
    }
}
#[derive(Default)]
pub struct MergedRows {
    root: Option<Arc<Node>>,
}
impl MergedRows {
    #[must_use]
    pub fn len(&self) -> usize {
        self.root.as_ref().map_or(0, |r| r.len())
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// # Panics
    /// A nonempty page must have a merge root.
    pub fn page<'a, F: Fn(VolumeId) -> &'a VolumeIndex>(
        &self,
        range: Range<usize>,
        _index: F,
    ) -> impl Iterator<Item = Key> + use<F> {
        let root = self.root.clone();
        let end = range.end.min(self.len());
        (range.start..end).map(move |i| root.as_ref().expect("nonempty page").at(i))
    }
    pub fn for_each_source(&self, mut f: impl FnMut(VolumeId, &[EntryId])) {
        if let Some(root) = &self.root {
            root.for_each_source(&mut f);
        }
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
        let mut volumes = HashMap::new();
        for index in indices {
            let volume = index.volume.id;
            volumes.insert(volume, index);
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
        // A cached per-volume permutation has stable Arc identity. Reuse the
        // interleaving only when every source (including direction) still matches.
        self.recent.retain(|entry| {
            entry.sources.len() == sources.len()
                && entry
                    .sources
                    .iter()
                    .zip(&sources)
                    .all(|(a, b)| a.volume == b.volume)
        });
        let root = match sources.as_slice() {
            [] => None,
            [only] => Some(Arc::new(Node::Leaf(only.clone()))),
            _ => {
                let hit = self.recent.iter().position(|entry| {
                    entry.column == column
                        && entry.order == order
                        && entry
                            .sources
                            .iter()
                            .zip(&sources)
                            .all(|(a, b)| a.reverse == b.reverse && Arc::ptr_eq(&a.ids, &b.ids))
                });
                let root = if let Some(i) = hit {
                    self.recent.remove(i).root
                } else {
                    Merge {
                        indices: volumes,
                        column,
                        order,
                        left: vec![],
                        right: vec![],
                        generation,
                        ticket,
                    }
                    .build(&sources)?
                };
                self.recent
                    .retain(|entry| entry.column != column || entry.order != order);
                self.recent.push(MergedOrder {
                    column,
                    order,
                    sources,
                    root: root.clone(),
                });
                if self.recent.len() > 2 {
                    self.recent.remove(0);
                }
                Some(root)
            }
        };
        Ok(MergedRows { root })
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
