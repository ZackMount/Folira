use crate::{
    fuzzy,
    glob::Glob,
    parser::{Expr, Field, Query, Target},
    path_filter::{ParentDirPlan, PathDirPlan, PathScratch},
    pinyin,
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
        (Expr::Text(Target::FuzzyName, a), Expr::Text(Target::FuzzyName, b)) => {
            a.starts_with(b) && (b.len() >= fuzzy::FUZZY_MIN_LEN || a.len() < fuzzy::FUZZY_MIN_LEN)
        }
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
const DIR_PLAN_THRESHOLD: usize = 16_384;

enum Plan<'a> {
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
    Flag(EntryFlags, bool),
    Ext(Vec<u16>),
    Number(Field, i128, i128),
    Text(Target, Finder<'a>),
    FuzzyName {
        finder: Finder<'a>,
        query: &'a [u8],
        query_mask: u64,
        ascii_query: bool,
        word_fuzzy: bool,
    },
    Glob(Target, &'a Glob),
    PathDir(PathDirPlan),
    ParentDir(ParentDirPlan),
    PathGlob {
        target: Target,
        glob: &'a Glob,
        prefilter: PathDirPlan,
    },
    Regex(&'a regex::bytes::Regex),
    Dup(FxHashSet<Id>),
}
#[derive(Clone, Copy)]
struct CompileCtx<'a> {
    index: &'a Index,
    generation: &'a Generation,
    ticket: u64,
    scope: Option<&'a [Id]>,
    candidates: usize,
    allow_dir_table: bool,
}

impl CompileCtx<'_> {
    fn use_dir_table(self) -> bool {
        self.allow_dir_table && self.scope.is_none() && self.candidates >= DIR_PLAN_THRESHOLD
    }
    fn with_dir_table(self, allow_dir_table: bool) -> Self {
        Self {
            allow_dir_table,
            ..self
        }
    }
}

fn compile_dup(ctx: CompileCtx<'_>, name: bool) -> Result<FxHashSet<Id>, Cancelled> {
    let mut seen = rustc_hash::FxHashMap::default();
    let mut dup = FxHashSet::default();
    let count = ctx.scope.map_or_else(|| ctx.index.slots(), <[Id]>::len);
    for i in 0..count {
        let id = ctx.scope.map_or_else(|| Id(i as u32), |ids| ids[i]);
        if !ctx.index.live(id) {
            continue;
        }
        if i % 8192 == 0 {
            ctx.generation.check(ctx.ticket)?;
        }
        if ctx.index.is_dir(id) {
            continue;
        }
        let key = if name {
            (ctx.index.lower(id), 0)
        } else {
            (&[][..], ctx.index.logical(id))
        };
        if let Some(other) = seen.insert(key, id) {
            dup.extend([other, id]);
        }
    }
    Ok(dup)
}

impl<'a> Plan<'a> {
    fn cost(&self) -> u8 {
        match self {
            Self::Flag(..) => 0,
            Self::Ext(_)
            | Self::Number(Field::Size | Field::Alloc | Field::Modified, ..)
            | Self::Dup(_)
            | Self::ParentDir(_) => 1,
            Self::Text(Target::Name | Target::Case, _)
            | Self::FuzzyName { .. }
            | Self::Glob(Target::Name | Target::Case, _)
            | Self::PathDir(_)
            | Self::PathGlob { .. } => 2,
            Self::Not(x) => x.cost(),
            _ => 3,
        }
    }
    fn compile(e: &'a Expr, known: Option<&Expr>, ctx: CompileCtx<'_>) -> Result<Self, Cancelled> {
        let use_dir_table = ctx.use_dir_table();
        Ok(match e {
            Expr::All(xs) => {
                // Only top-level conjuncts are guaranteed for every previous hit.
                let terms: Vec<_> = xs
                    .iter()
                    .filter(|term| !known.is_some_and(|old| implies(old, term)))
                    .collect();
                // Skip full-volume directory precomputation when a cheaper selective
                // conjunct already narrows candidates before path checks run.
                let has_selective = terms.iter().any(|term| {
                    matches!(
                        term,
                        Expr::Ext(_)
                            | Expr::Number(..)
                            | Expr::Dup(_)
                            | Expr::Text(Target::Name | Target::FuzzyName | Target::Case, _)
                            | Expr::Glob(Target::Name | Target::Case, _)
                            | Expr::Regex(_)
                    )
                });
                let child_ctx = ctx.with_dir_table(ctx.allow_dir_table && !has_selective);
                let mut plans = terms
                    .into_iter()
                    .map(|term| Self::compile(term, None, child_ctx))
                    .collect::<Result<Vec<_>, _>>()?;
                if plans.len() == 1 {
                    return Ok(plans.remove(0));
                }
                plans.sort_by_key(Self::cost);
                Self::All(plans)
            }
            Expr::Any(xs) => Self::Any(
                xs.iter()
                    .map(|x| Self::compile(x, None, ctx))
                    .collect::<Result<_, _>>()?,
            ),
            Expr::Not(x) => Self::Not(Box::new(Self::compile(x, None, ctx)?)),
            Expr::Dir(b) => Self::Flag(EntryFlags::IS_DIR, *b),
            Expr::Dataless => Self::Flag(EntryFlags::IS_DATALESS, true),
            Expr::Ext(xs) => Self::Ext(
                xs.iter()
                    .filter_map(|s| ctx.index.extension_id(s))
                    .collect(),
            ),
            Expr::Number(f, low, high) => Self::Number(*f, *low, *high),
            Expr::Text(k, b) => match k {
                Target::FuzzyName => Self::FuzzyName {
                    finder: Finder::new(b),
                    query: b,
                    query_mask: fuzzy::ascii_mask(b),
                    ascii_query: !b.is_empty() && b.is_ascii(),
                    word_fuzzy: fuzzy::is_fuzzy_query(b),
                },
                Target::Path | Target::CasePath if use_dir_table && !b.is_empty() => {
                    Self::PathDir(PathDirPlan::build(
                        ctx.index,
                        *k != Target::CasePath,
                        b,
                        ctx.generation,
                        ctx.ticket,
                    )?)
                }
                Target::Parent if use_dir_table && !b.is_empty() => Self::ParentDir(
                    ParentDirPlan::build_text(ctx.index, b, ctx.generation, ctx.ticket)?,
                ),
                _ => Self::Text(*k, Finder::new(b)),
            },
            Expr::Glob(k, g) => match k {
                Target::Parent if use_dir_table => Self::ParentDir(ParentDirPlan::build_glob(
                    ctx.index,
                    g,
                    ctx.generation,
                    ctx.ticket,
                )?),
                Target::Path | Target::CasePath if use_dir_table => {
                    if let Some(lit) = g.required_literal() {
                        Self::PathGlob {
                            target: *k,
                            glob: g,
                            prefilter: PathDirPlan::build(
                                ctx.index,
                                *k != Target::CasePath,
                                &lit,
                                ctx.generation,
                                ctx.ticket,
                            )?,
                        }
                    } else {
                        Self::Glob(*k, g)
                    }
                }
                _ => Self::Glob(*k, g),
            },
            Expr::Regex(s) => Self::Regex(&s.0),
            Expr::Dup(name) => Self::Dup(compile_dup(ctx, *name)?),
        })
    }
    fn test(&self, index: &Index, id: Id, scratch: &mut PathScratch, root: Option<Id>) -> bool {
        match self {
            Self::All(xs) => xs.iter().all(|x| x.test(index, id, scratch, root)),
            Self::Any(xs) => xs.iter().any(|x| x.test(index, id, scratch, root)),
            Self::Not(x) => !x.test(index, id, scratch, root),
            Self::Flag(f, b) => index.flags(id).contains(*f) == *b,
            Self::Ext(xs) => xs.contains(&index.ext(id)),
            Self::Dup(ids) => ids.contains(&id),
            Self::PathDir(plan) => plan.matches(index, id),
            Self::ParentDir(plan) => plan.matches(index, id),
            Self::PathGlob {
                target,
                glob,
                prefilter,
            } => {
                prefilter.matches(index, id)
                    && scratch
                        .target_bytes(index, id, *target, root)
                        .is_some_and(|b| glob.matches_bytes(b))
            }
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
            Self::Glob(k, g) => scratch
                .target_bytes(index, id, *k, root)
                .is_some_and(|b| g.matches_bytes(b)),
            Self::Text(k, f) => scratch
                .target_bytes(index, id, *k, root)
                .is_some_and(|b| f.find(b).is_some()),
            Self::FuzzyName {
                finder,
                query,
                query_mask,
                ascii_query,
                word_fuzzy,
            } => {
                if finder.find(index.lower(id)).is_some() {
                    return true;
                }
                if *ascii_query {
                    let orig = index.name(id);
                    if pinyin::has_cjk(orig)
                        && let Ok(name_str) = std::str::from_utf8(orig)
                        && pinyin::matches(name_str, query)
                    {
                        return true;
                    }
                    if *word_fuzzy && fuzzy::matches_word_fuzzy(orig, query, *query_mask) {
                        return true;
                    }
                }
                false
            }
        }
    }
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
        if let Some(cached) = try_cached(index, &query.0, col, order, generation, ticket) {
            self.previous = None;
            return cached;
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
        let ordered =
            changed.is_empty() && prior.is_some_and(|old| old.column == col && old.order == order);
        let prior_ids = prior.map(|old| &old.ids);
        let len = prior_ids.map_or_else(|| index.slots(), |xs| xs.len());
        let plan = Plan::compile(
            &query.0,
            prior.map(|old| &old.query.0),
            CompileCtx {
                index,
                generation,
                ticket,
                scope: None,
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
                &query.0,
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
    let plan = Plan::compile(
        &query.0,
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
