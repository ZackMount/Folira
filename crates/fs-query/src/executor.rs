use crate::{
    glob::Glob,
    parser::{Expr, Field, Query, Target},
};
use fs_index::{
    EntryFlags, EntryId as Id, VolumeIndex as Index,
    sort::{Rows, SortColumn, SortOrder},
};
use memchr::memmem::Finder;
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
pub enum Matches {
    Cached(Rows),
    Filtered(Arc<Vec<Id>>),
}
struct Previous {
    revision: (u64, u64),
    query: Query,
    ids: Arc<Vec<Id>>,
    column: SortColumn,
    order: SortOrder,
}
#[derive(Default)]
pub struct Search {
    previous: Option<Previous>,
}
fn implies(new: &Expr, old: &Expr) -> bool {
    if new == old {
        return true;
    }
    match (new, old) {
        (Expr::All(a), Expr::All(b)) => b.iter().all(|y| a.iter().any(|x| implies(x, y))),
        (Expr::All(a), b) => a.iter().any(|x| implies(x, b)),
        (Expr::Text(target, a), Expr::Text(u, b)) => target == u && a.starts_with(b),
        _ => false,
    }
}
fn has_duplicate(expr: &Expr) -> bool {
    match expr {
        Expr::Dup(_) => true,
        Expr::All(xs) | Expr::Any(xs) => xs.iter().any(has_duplicate),
        Expr::Not(x) => has_duplicate(x),
        _ => false,
    }
}
enum Plan<'a> {
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
    Flag(EntryFlags, bool),
    Ext(Vec<u16>),
    Number(Field, i128, i128),
    Text(Target, Finder<'a>),
    Glob(Target, &'a Glob),
    Regex(&'a regex::bytes::Regex),
    Dup(FxHashSet<Id>),
}
impl<'a> Plan<'a> {
    fn cost(&self) -> u8 {
        match self {
            Self::Flag(..) => 0,
            Self::Ext(_)
            | Self::Number(Field::Size | Field::Alloc | Field::Modified, ..)
            | Self::Dup(_) => 1,
            Self::Text(Target::Name | Target::Case, _)
            | Self::Glob(Target::Name | Target::Case, _) => 2,
            Self::Not(x) => x.cost(),
            _ => 3,
        }
    }
    fn compile(
        e: &'a Expr,
        known: Option<&Expr>,
        index: &Index,
        generation: &Generation,
        ticket: u64,
        scope: Option<&[Id]>,
    ) -> Result<Self, Cancelled> {
        let sub = |x| Self::compile(x, None, index, generation, ticket, scope);
        Ok(match e {
            Expr::All(xs) => {
                // Only top-level conjuncts are guaranteed for every previous hit.
                let mut plans = xs
                    .iter()
                    .filter(|term| !known.is_some_and(|old| implies(old, term)))
                    .map(sub)
                    .collect::<Result<Vec<_>, _>>()?;
                if plans.len() == 1 {
                    return Ok(plans.remove(0));
                }
                plans.sort_by_key(Self::cost);
                Self::All(plans)
            }
            Expr::Any(xs) => Self::Any(xs.iter().map(sub).collect::<Result<_, _>>()?),
            Expr::Not(x) => Self::Not(Box::new(sub(x)?)),
            Expr::Dir(b) => Self::Flag(EntryFlags::IS_DIR, *b),
            Expr::Dataless => Self::Flag(EntryFlags::IS_DATALESS, true),
            Expr::Ext(xs) => Self::Ext(xs.iter().filter_map(|s| index.extension_id(s)).collect()),
            Expr::Number(f, low, high) => Self::Number(*f, *low, *high),
            Expr::Text(k, b) => Self::Text(*k, Finder::new(b)),
            Expr::Glob(k, g) => Self::Glob(*k, g),
            Expr::Regex(s) => Self::Regex(&s.0),
            Expr::Dup(name) => {
                let mut seen = rustc_hash::FxHashMap::default();
                let mut dup = FxHashSet::default();
                let count = scope.map_or_else(|| index.slots(), <[Id]>::len);
                for i in 0..count {
                    let id = scope.map_or_else(|| Id(i as u32), |ids| ids[i]);
                    if !index.live(id) {
                        continue;
                    }
                    if i % 8192 == 0 {
                        generation.check(ticket)?;
                    }
                    if index.is_dir(id) {
                        continue;
                    }
                    let key = if *name {
                        (index.lower(id), 0)
                    } else {
                        (&[][..], index.logical(id))
                    };
                    if let Some(other) = seen.insert(key, id) {
                        dup.extend([other, id]);
                    }
                }
                Self::Dup(dup)
            }
        })
    }
    fn test(&self, index: &Index, id: Id, buf: &mut Vec<u8>, root: Option<Id>) -> bool {
        match self {
            Self::All(xs) => xs.iter().all(|x| x.test(index, id, buf, root)),
            Self::Any(xs) => xs.iter().any(|x| x.test(index, id, buf, root)),
            Self::Not(x) => !x.test(index, id, buf, root),
            Self::Flag(f, b) => index.flags(id).contains(*f) == *b,
            Self::Ext(xs) => xs.contains(&index.ext(id)),
            Self::Dup(ids) => ids.contains(&id),
            Self::Number(f, low, high) => {
                let value = match f {
                    Field::Size => i128::from(index.logical(id)),
                    Field::Alloc => i128::from(index.allocated(id)),
                    Field::Modified => i128::from(index.modified(id)),
                    Field::Depth => {
                        let mut p = id;
                        let mut d = 0;
                        while p != root.unwrap_or(Id::ROOT) {
                            p = index.parent(p);
                            d += 1;
                        }
                        d
                    }
                };
                (*low..=*high).contains(&value)
            }
            Self::Regex(r) => r.is_match(index.name(id)),
            Self::Glob(k, g) => {
                let bytes = target_bytes(index, id, *k, buf, root);
                bytes.is_some_and(|b| g.matches_bytes(b))
            }
            Self::Text(k, f) => {
                let bytes = target_bytes(index, id, *k, buf, root);
                bytes.is_some_and(|b| f.find(b).is_some())
            }
        }
    }
}

fn target_bytes<'a>(
    index: &'a Index,
    id: Id,
    target: Target,
    buf: &'a mut Vec<u8>,
    root: Option<Id>,
) -> Option<&'a [u8]> {
    Some(match target {
        Target::Name => index.lower(id),
        Target::Case => index.name(id),
        Target::Path | Target::CasePath | Target::Parent => {
            let fold = target != Target::CasePath;
            let p = if target == Target::Parent {
                if id == Id::ROOT {
                    return None;
                }
                index.parent(id)
            } else {
                id
            };
            if let Some(root) = root {
                relative_path(index, root, p, fold, buf);
            } else {
                index.write_path(p, fold, buf);
            }
            buf.as_slice()
        }
    })
}
impl Search {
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
        generation.check(ticket)?;
        if matches!(&query.0,Expr::All(xs) if xs.is_empty()) {
            self.previous = None;
            return index
                .try_sorted(col, order, &|| generation.check(ticket).is_err())
                .map(Matches::Cached)
                .map_err(|_| Cancelled);
        }
        let dirty = self
            .previous
            .as_ref()
            .filter(|old| implies(&query.0, &old.query.0))
            .and_then(|old| {
                if old.revision == index.revision() {
                    return Some(Vec::new());
                }
                if has_duplicate(&query.0) || has_duplicate(&old.query.0) {
                    return None;
                }
                index.dirty_since(old.revision)
            });
        let prior = self.previous.as_ref().filter(|_| dirty.is_some());
        let changed: FxHashSet<_> = dirty.iter().flatten().copied().collect();
        let plan = Plan::compile(
            &query.0,
            prior.map(|old| &old.query.0),
            index,
            generation,
            ticket,
            None,
        )?;
        let ordered =
            changed.is_empty() && prior.is_some_and(|old| old.column == col && old.order == order);
        let prior = prior.map(|old| &old.ids);
        let len = prior.map_or_else(|| index.slots(), |xs| xs.len());
        let chunks: Vec<Vec<Id>> = (0..len.div_ceil(8192))
            .into_par_iter()
            .map_init(Vec::new, |buf, block| {
                generation.check(ticket)?;
                let mut out = Vec::new();
                for i in block * 8192..len.min((block + 1) * 8192) {
                    let id = prior.map_or_else(|| Id(i as u32), |xs| xs[i]);
                    if !changed.contains(&id)
                        && (prior.is_some() || index.live(id))
                        && plan.test(index, id, buf, None)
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
            let updated = Plan::compile(&query.0, None, index, generation, ticket, None)?;
            let mut path = Vec::new();
            ids.extend(
                changed
                    .iter()
                    .copied()
                    .filter(|&id| index.live(id) && updated.test(index, id, &mut path, None)),
            );
        }
        generation.check(ticket)?;
        if !ordered {
            index
                .try_sort_ids(&mut ids, col, &|| generation.check(ticket).is_err())
                .map_err(|_| Cancelled)?;
            if order == SortOrder::Desc {
                ids.reverse();
            }
        }
        generation.check(ticket)?;
        let ids = Arc::new(ids);
        self.previous = Some(Previous {
            revision: index.revision(),
            query: query.clone(),
            ids: ids.clone(),
            column: col,
            order,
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
    let plan = Plan::compile(&query.0, None, index, generation, 0, Some(&ids))?;
    let chunks: Vec<Vec<Id>> = ids
        .par_chunks(8192)
        .map_init(Vec::new, |buf, chunk| {
            generation.check(0)?;
            Ok(chunk
                .iter()
                .copied()
                .filter(|&id| plan.test(index, id, buf, Some(root)))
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
