mod plan;
mod scope;
use scope::Candidates;
pub use scope::Domain;

use crate::{
    parser::{Expr, Query},
    path_filter::PathScratch,
    relevance,
};
use fs_index::{
    EntryId as Id, VolumeIndex as Index,
    sort::{Rows, SortColumn, SortOrder},
};
use plan::{CompileCtx, Plan, has_duplicate, implies};
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
#[derive(Default)]
pub struct Generation {
    ticket: AtomicU64,
    suspended: AtomicBool,
}
impl Generation {
    pub fn set_suspended(&self, suspended: bool) {
        self.suspended.store(suspended, Ordering::Release);
    }
    pub fn next(&self) -> u64 {
        self.ticket.fetch_add(1, Ordering::Relaxed) + 1
    }
    /// # Errors
    /// Returns cancellation for a superseded request.
    pub fn check(&self, ticket: u64) -> Result<(), Cancelled> {
        if self.ticket.load(Ordering::Relaxed) == ticket && !self.suspended.load(Ordering::Acquire)
        {
            Ok(())
        } else {
            Err(Cancelled)
        }
    }
}
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("superseded query")]
pub struct Cancelled;
/// Query-level sort specification.
///
/// [`SearchSort::Column`] uses static per-column sort caches on [`Index`];
/// [`SearchSort::Relevance`] computes query-specific match quality scores on demand
/// without polluting static index sort caches.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SearchSort {
    Column(SortColumn, SortOrder),
    Relevance,
}

pub enum Matches {
    Cached(Rows),
    Filtered(Arc<Vec<Id>>),
    Scored {
        ids: Arc<Vec<Id>>,
        scores: Arc<Vec<u32>>,
    },
}
struct Previous {
    revision: (u64, u64),
    trash_epoch: u64,
    query: Query,
    ids: Arc<Vec<Id>>,
    scores: Option<Arc<Vec<u32>>>,
    sort: SearchSort,
}
#[derive(Default)]
pub struct Search {
    candidates: Option<Candidates>,
    previous: Option<Previous>,
}
fn is_files_only_query(expr: &Expr) -> bool {
    match expr {
        Expr::Dir(false) => true,
        Expr::All(xs) if !xs.is_empty() => {
            let mut saw_file = false;
            for x in xs {
                match x {
                    Expr::Dir(false) => saw_file = true,
                    Expr::All(inner) if inner.is_empty() => {}
                    _ => return false,
                }
            }
            saw_file
        }
        _ => false,
    }
}

fn try_cached(
    index: &Index,
    expr: &Expr,
    col: SortColumn,
    order: SortOrder,
    generation: &Generation,
    ticket: u64,
) -> Option<Result<Matches, Cancelled>> {
    let files_only = if matches!(expr, Expr::All(xs) if xs.is_empty()) {
        false
    } else if is_files_only_query(expr) {
        true
    } else {
        return None;
    };
    let cancel = || generation.check(ticket).is_err();
    let res = if files_only {
        index.try_sorted_files(col, order, &cancel)
    } else {
        index.try_sorted(col, order, &cancel)
    };
    Some(res.map(Matches::Cached).map_err(|_| Cancelled))
}

impl Search {
    /// Select one domain for an aggregate without allocating a sort permutation
    /// or computing relevance scores that the caller will discard.
    /// # Errors
    /// Returns cancellation for an obsolete domain or an interrupted search.
    pub fn matching_ids(
        index: &Index,
        domain: Domain,
        query: &Query,
        generation: &Generation,
        ticket: u64,
    ) -> Result<Vec<Id>, Cancelled> {
        generation.check(ticket)?;
        let mut search = Self::default();
        search.bind(index, domain, generation, ticket)?;
        if matches!(&query.expr, Expr::All(items) if items.is_empty())
            && let Some(candidates) = search.candidates.take()
        {
            return Ok(candidates.ids);
        }
        search.collect_candidates(
            index,
            query,
            None,
            &FxHashSet::default(),
            generation,
            ticket,
        )
    }

    /// # Errors
    /// Returns cancellation when another keystroke supersedes this generation.
    pub fn run(
        &mut self,
        index: &Index,
        query: &Query,
        col: SortColumn,
        order: SortOrder,
        generation: &Generation,
        ticket: u64,
    ) -> Result<Matches, Cancelled> {
        self.run_sorted(
            index,
            query,
            SearchSort::Column(col, order),
            generation,
            ticket,
        )
    }

    fn collect_candidates(
        &self,
        index: &Index,
        query: &Query,
        prior: Option<&Previous>,
        changed: &FxHashSet<Id>,
        generation: &Generation,
        ticket: u64,
    ) -> Result<Vec<Id>, Cancelled> {
        let scope = self.candidates.as_ref().map(|c| c.ids.as_slice());
        let prior_ids = prior.map(|old| old.ids.as_slice()).or(scope);
        let len = prior_ids.map_or_else(|| index.slots(), <[Id]>::len);
        let plan = Plan::compile(
            &query.expr,
            prior.map(|old| &old.query.expr),
            CompileCtx {
                index,
                generation,
                ticket,
                scope,
                candidates: len,
                allow_dir_table: true,
            },
        )?;
        let chunks: Vec<Vec<Id>> = (0..len.div_ceil(8192))
            .into_par_iter()
            .map_init(PathScratch::default, |scratch, block| {
                generation.check(ticket)?;
                let mut out = Vec::new();
                for i in block * 8192..len.min((block + 1) * 8192) {
                    let id = prior_ids.map_or_else(|| Id(i as u32), |xs| xs[i]);
                    if !changed.contains(&id)
                        && (prior_ids.is_some() || index.live(id))
                        && plan.test(index, id, scratch, None)
                    {
                        out.push(id);
                    }
                }
                Ok(out)
            })
            .collect::<Result<_, Cancelled>>()?;
        let mut ids = Vec::with_capacity(chunks.iter().map(Vec::len).sum());
        for chunk in chunks {
            ids.extend_from_slice(&chunk);
        }
        if !changed.is_empty() {
            let updated = Plan::compile(
                &query.expr,
                None,
                CompileCtx {
                    index,
                    generation,
                    ticket,
                    scope: None,
                    candidates: changed.len(),
                    allow_dir_table: false,
                },
            )?;
            let mut scratch = PathScratch::default();
            ids.extend(
                changed
                    .iter()
                    .copied()
                    .filter(|&id| index.live(id) && updated.test(index, id, &mut scratch, None)),
            );
        }
        Ok(ids)
    }

    /// Execute `query` against `index` with either a static column sort or query-context
    /// [`SearchSort::Relevance`].
    ///
    /// # Errors
    /// Returns cancellation when another keystroke supersedes this generation.
    pub fn run_sorted(
        &mut self,
        index: &Index,
        query: &Query,
        sort: SearchSort,
        generation: &Generation,
        ticket: u64,
    ) -> Result<Matches, Cancelled> {
        self.run_in(index, query, sort, generation, ticket, Domain::Volume)
    }

    /// Execute with absolute path semantics on a domain resolved against this index.
    /// # Errors
    /// Returns cancellation if superseded or the domain no longer exists.
    pub fn run_in(
        &mut self,
        index: &Index,
        query: &Query,
        sort: SearchSort,
        generation: &Generation,
        ticket: u64,
        domain: Domain,
    ) -> Result<Matches, Cancelled> {
        generation.check(ticket)?;
        self.bind(index, domain, generation, ticket)?;
        let ranker = match sort {
            SearchSort::Relevance => relevance::Scorer::compile(query),
            SearchSort::Column(..) => None,
        };
        let fallback_col = match sort {
            SearchSort::Column(col, order) => (col, order),
            SearchSort::Relevance => (SortColumn::Name, SortOrder::Asc),
        };
        if self.candidates.is_none()
            && ranker.is_none()
            && let Some(cached) = try_cached(
                index,
                &query.expr,
                fallback_col.0,
                fallback_col.1,
                generation,
                ticket,
            )
        {
            self.previous = None;
            return cached;
        }
        let trash_epoch = index.trash_epoch();
        let dirty = self
            .previous
            .as_ref()
            .filter(|old| {
                (old.trash_epoch == trash_epoch
                    || (!query.depends_on_trash() && !old.query.depends_on_trash()))
                    && implies(&query.expr, &old.query.expr)
            })
            .and_then(|old| {
                if old.revision == index.revision() {
                    return Some(Vec::new());
                }
                if has_duplicate(&query.expr) || has_duplicate(&old.query.expr) {
                    return None;
                }
                index.dirty_since(old.revision)
            });
        let prior = self.previous.as_ref().filter(|_| dirty.is_some());
        let changed: FxHashSet<_> = dirty.iter().flatten().copied().collect();
        if ranker.is_some()
            && changed.is_empty()
            && let Some(old) = prior
            && old.sort == SearchSort::Relevance
            && old.query.expr == query.expr
            && let Some(cached_scores) = &old.scores
        {
            return Ok(Matches::Scored {
                ids: old.ids.clone(),
                scores: cached_scores.clone(),
            });
        }
        let ordered = ranker.is_none()
            && changed.is_empty()
            && prior
                .is_some_and(|old| old.sort == SearchSort::Column(fallback_col.0, fallback_col.1));
        let mut ids = self.collect_candidates(index, query, prior, &changed, generation, ticket)?;
        generation.check(ticket)?;
        if let Some(ranker) = &ranker {
            let (sorted_ids, sorted_scores) =
                relevance::score_and_sort(index, &ids, ranker, generation, ticket)?;
            generation.check(ticket)?;
            let ids = Arc::new(sorted_ids);
            let scores = Arc::new(sorted_scores);
            self.previous = Some(Previous {
                revision: index.revision(),
                trash_epoch,
                query: query.clone(),
                ids: ids.clone(),
                scores: Some(scores.clone()),
                sort: SearchSort::Relevance,
            });
            return Ok(Matches::Scored { ids, scores });
        }
        if !ordered {
            index
                .try_sort_ids(&mut ids, fallback_col.0, &|| {
                    generation.check(ticket).is_err()
                })
                .map_err(|_| Cancelled)?;
            if fallback_col.1 == SortOrder::Desc {
                ids.reverse();
            }
        }
        generation.check(ticket)?;
        let ids = Arc::new(ids);
        let stored_sort = SearchSort::Column(fallback_col.0, fallback_col.1);
        self.previous = Some(Previous {
            revision: index.revision(),
            trash_epoch,
            query: query.clone(),
            ids: ids.clone(),
            scores: None,
            sort: stored_sort,
        });
        Ok(Matches::Filtered(ids))
    }
}

/// The caller supplies a descendant of root. Only the visible suffix is materialized.
pub fn relative_path(index: &Index, root: Id, mut id: Id, fold: bool, out: &mut Vec<u8>) {
    out.clear();
    while id != root {
        let part = if fold {
            index.lower(id)
        } else {
            index.name(id)
        };
        out.extend(part.iter().rev());
        out.push(b'/');
        id = index.parent(id);
    }
    if out.is_empty() {
        out.push(b'/');
    }
    out.reverse();
}
/// Evaluate all predicates, including duplicate groups, inside one subtree.
/// # Errors
/// Returns cancellation at traversal and matching block boundaries.
pub fn subtree(
    index: &Index,
    root: Id,
    query: &Query,
    (column, order): (SortColumn, SortOrder),
    generation: &Generation,
    include: impl Fn(Id) -> bool,
    prefix: usize,
) -> Result<Vec<Id>, Cancelled> {
    let mut ids = Vec::new();
    let mut dirs = vec![root];
    while let Some(parent) = dirs.pop() {
        for id in index.children(parent) {
            if ids.len() % 8192 == 0 {
                generation.check(0)?;
            }
            if include(id) {
                ids.push(id);
                if index.is_dir(id) {
                    dirs.push(id);
                }
            }
        }
    }
    let plan = Plan::compile(
        &query.expr,
        None,
        CompileCtx {
            index,
            generation,
            ticket: 0,
            scope: Some(&ids),
            candidates: ids.len(),
            allow_dir_table: false,
        },
    )?;
    let chunks: Vec<Vec<Id>> = ids
        .par_chunks(8192)
        .map_init(PathScratch::default, |scratch, chunk| {
            generation.check(0)?;
            Ok(chunk
                .iter()
                .copied()
                .filter(|&id| plan.test(index, id, scratch, Some(root)))
                .collect())
        })
        .collect::<Result<_, Cancelled>>()?;
    let mut hits: Vec<_> = chunks.into_iter().flatten().collect();
    generation.check(0)?;
    if prefix < hits.len() {
        hits.select_nth_unstable_by(prefix, |&a, &b| {
            let key = index.compare_key(column, a, b);
            if order == SortOrder::Desc {
                key.reverse()
            } else {
                key
            }
        });
        hits.truncate(prefix);
    }
    index
        .try_sort_ids(&mut hits, column, &|| generation.check(0).is_err())
        .map_err(|_| Cancelled)?;
    if order == SortOrder::Desc {
        hits.reverse();
    }
    Ok(hits)
}
