use crate::{
    executor::{Cancelled, Domain, Generation, Matches, Search, SearchSort},
    parser::Query,
};
use fs_index::{
    EntryId, GlobalEntryId as Key, IndexStore, VolumeId, VolumeIndex,
    sort::{SortColumn, SortOrder},
};
use std::{cmp::Ordering, collections::HashMap, ops::Range, sync::Arc};
mod visibility;
pub use visibility::Removed;

#[derive(Default)]
pub struct VolumeSearch {
    sessions: HashMap<VolumeId, Search>,
    recent: Vec<MergedOrder>,
}
struct MergedOrder {
    sort: SearchSort,
    sources: Vec<Source>,
    root: Arc<Node>,
}
#[derive(Clone)]
struct Source {
    volume: VolumeId,
    ids: Arc<Vec<EntryId>>,
    scores: Option<Arc<Vec<u32>>>,
    reverse: bool,
}
impl Source {
    fn index(&self, i: usize) -> usize {
        if self.reverse {
            self.ids.len() - 1 - i
        } else {
            i
        }
    }
    fn at(&self, i: usize) -> Key {
        Key {
            volume: self.volume,
            entry: self.ids[self.index(i)],
        }
    }
    fn at_scored(&self, i: usize) -> (Key, u32) {
        let idx = self.index(i);
        let key = Key {
            volume: self.volume,
            entry: self.ids[idx],
        };
        let score = self.scores.as_ref().map_or(0, |s| s[idx]);
        (key, score)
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
    fn at_scored(&self, i: usize) -> (Key, u32) {
        match self {
            Self::Leaf(source) => source.at_scored(i),
            Self::Pair {
                left, right, words, ..
            } => {
                let word = &words[i / 64];
                let bit = 1u64 << (i % 64);
                let rank = word.before + (word.right & (bit - 1)).count_ones() as usize;
                if word.right & bit == 0 {
                    left.at_scored(i - rank)
                } else {
                    right.at_scored(rank)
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
    sort: SearchSort,
    left: Vec<u8>,
    right: Vec<u8>,
    generation: &'a Generation,
    ticket: u64,
}
impl Merge<'_> {
    fn compare(&mut self, left: Key, left_score: u32, right: Key, right_score: u32) -> Ordering {
        let a = self.indices[&left.volume];
        let b = self.indices[&right.volume];
        let (x, y) = (left.entry, right.entry);
        match self.sort {
            SearchSort::Relevance => right_score
                .cmp(&left_score)
                .then_with(|| a.lower(x).cmp(b.lower(y)))
                .then_with(|| left.volume.cmp(&right.volume))
                .then_with(|| x.cmp(&y)),
            SearchSort::Column(column, order) => {
                let cmp = match column {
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
                    SortColumn::Created => a.created_raw(x).cmp(&b.created_raw(y)),
                };
                let ordered = if order == SortOrder::Asc {
                    cmp
                } else {
                    cmp.reverse()
                };
                ordered.then_with(|| left.volume.cmp(&right.volume))
            }
        }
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
                let take_right = if x == left.len() {
                    true
                } else if y < right.len() {
                    let (lk, ls) = left.at_scored(x);
                    let (rk, rs) = right.at_scored(y);
                    self.compare(lk, ls, rk, rs).is_gt()
                } else {
                    false
                };
                if take_right {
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
#[derive(Default, Clone)]
pub struct MergedRows {
    root: Option<Arc<Node>>,
    hidden: Arc<Vec<usize>>,
}
impl MergedRows {
    #[must_use]
    pub fn len(&self) -> usize {
        self.root.as_ref().map_or(0, |r| r.len()) - self.hidden.len()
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
        let end = range.end.min(self.len());
        let rows = self.clone();
        let mut skipped = rows.skipped_before(range.start);
        (range.start..end).map(move |i| {
            if rows.hidden.get(skipped) == Some(&(i + skipped)) {
                // A deleted directory can leave millions of consecutive holes
                // between two visible rows. Jump to the next live rank.
                skipped += 1;
                if rows.hidden.get(skipped) == Some(&(i + skipped)) {
                    skipped = rows.skipped_before(i);
                }
            }
            rows.root.as_ref().expect("nonempty page").at(i + skipped)
        })
    }
    pub fn for_each_source(&self, mut f: impl FnMut(VolumeId, &[EntryId])) {
        self.for_each_partition(|volume, ids, hidden| {
            if hidden.is_empty() {
                f(volume, ids);
            } else {
                let mask = Removed::new(hidden);
                let visible: Vec<_> = ids
                    .iter()
                    .copied()
                    .filter(|id| !mask.contains(*id))
                    .collect();
                f(volume, &visible);
            }
        });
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
        self.prepare_sorted(
            indices,
            query,
            SearchSort::Column(column, order),
            generation,
            ticket,
        )
    }

    /// Prepare a multi-volume merged view using either a column sort or query-context
    /// [`SearchSort::Relevance`].
    ///
    /// # Errors
    /// Returns cancellation if superseded during a volume search or cross-volume merge.
    pub fn prepare_sorted<'a>(
        &mut self,
        indices: impl IntoIterator<Item = &'a VolumeIndex>,
        query: &Query,
        sort: SearchSort,
        generation: &Generation,
        ticket: u64,
    ) -> Result<MergedRows, Cancelled> {
        self.prepare_domains(
            indices.into_iter().map(|v| (v, Domain::Volume)),
            query,
            sort,
            generation,
            ticket,
        )
    }

    /// # Errors
    /// Returns cancellation if superseded or a resolved domain was invalidated.
    pub fn prepare_domains<'a>(
        &mut self,
        indices: impl IntoIterator<Item = (&'a VolumeIndex, Domain)>,
        query: &Query,
        sort: SearchSort,
        generation: &Generation,
        ticket: u64,
    ) -> Result<MergedRows, Cancelled> {
        generation.check(ticket)?;
        let mut sources = vec![];
        let mut volumes = HashMap::new();
        let desc_cached = matches!(sort, SearchSort::Column(_, SortOrder::Desc));
        for (index, domain) in indices {
            let volume = index.volume.id;
            volumes.insert(volume, index);
            let (ids, scores, reverse) = match self
                .sessions
                .entry(volume)
                .or_default()
                .run_in(index, query, sort, generation, ticket, domain)?
            {
                Matches::Cached(rows) => (rows.shared(), None, desc_cached),
                Matches::Filtered(ids) => (ids, None, false),
                Matches::Scored { ids, scores } => (ids, Some(scores), false),
            };
            sources.push(Source {
                volume,
                ids,
                scores,
                reverse,
            });
        }
        self.sessions
            .retain(|id, _| sources.iter().any(|s| s.volume == *id));
        // A cached per-volume permutation has stable Arc identity. Reuse the
        // interleaving only when every source (including direction and scores) still matches.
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
                    entry.sort == sort
                        && entry.sources.iter().zip(&sources).all(|(a, b)| {
                            a.reverse == b.reverse
                                && Arc::ptr_eq(&a.ids, &b.ids)
                                && match (&a.scores, &b.scores) {
                                    (Some(sa), Some(sb)) => Arc::ptr_eq(sa, sb),
                                    (None, None) => true,
                                    _ => false,
                                }
                        })
                });
                let root = if let Some(i) = hit {
                    self.recent.remove(i).root
                } else {
                    Merge {
                        indices: volumes,
                        sort,
                        left: vec![],
                        right: vec![],
                        generation,
                        ticket,
                    }
                    .build(&sources)?
                };
                self.recent.retain(|entry| entry.sort != sort);
                self.recent.push(MergedOrder {
                    sort,
                    sources,
                    root: root.clone(),
                });
                if self.recent.len() > 2 {
                    self.recent.remove(0);
                }
                Some(root)
            }
        };
        Ok(MergedRows {
            root,
            ..MergedRows::default()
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
    /// # Errors
    /// Returns cancellation before publishing any partial result.
    pub fn run_sorted<'a>(
        &mut self,
        store: &'a IndexStore,
        query: &Query,
        sort: SearchSort,
        generation: &Generation,
        ticket: u64,
    ) -> Result<impl Iterator<Item = Key> + 'a, Cancelled> {
        let rows = self.prepare_sorted(store.values(), query, sort, generation, ticket)?;
        Ok(rows.page(0..rows.len(), |id| &store[&id]))
    }
}
