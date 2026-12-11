use super::{Cancelled, Generation};
use crate::{
    fuzzy,
    glob::Glob,
    parser::{Expr, Field, Target},
    path_filter::{ParentDirPlan, PathDirPlan, PathScratch},
    pinyin, typo,
};
use fs_index::{EntryFlags, EntryId as Id, VolumeIndex as Index};
use memchr::memmem::Finder;
use rustc_hash::FxHashSet;

const DIR_PLAN_THRESHOLD: usize = 16_384;

pub(super) fn implies(new: &Expr, old: &Expr) -> bool {
    if new == old {
        return true;
    }
    match (new, old) {
        (Expr::All(a), Expr::All(b)) => b.iter().all(|y| a.iter().any(|x| implies(x, y))),
        (Expr::All(a), b) => a.iter().any(|x| implies(x, b)),
        (Expr::Number(f1, lo1, hi1), Expr::Number(f2, lo2, hi2)) => {
            f1 == f2 && lo1 >= lo2 && hi1 <= hi2
        }
        // Typo tolerance (`OSA <= 1`) is NOT prefix-monotonic; never reuse a shorter typo set.
        (
            Expr::Text(Target::TypoName | Target::FuzzyTypoName, _),
            Expr::Text(Target::TypoName | Target::FuzzyTypoName, _),
        ) => false,
        (Expr::Text(Target::FuzzyName, a), Expr::Text(Target::FuzzyName, b)) => {
            a.starts_with(b) && (b.len() >= fuzzy::FUZZY_MIN_LEN || a.len() < fuzzy::FUZZY_MIN_LEN)
        }
        (Expr::Text(target, a), Expr::Text(u, b))
            if !matches!(
                target,
                Target::FuzzyName | Target::TypoName | Target::FuzzyTypoName
            ) =>
        {
            target == u && a.starts_with(b)
        }
        _ => false,
    }
}

pub(super) fn has_duplicate(expr: &Expr) -> bool {
    match expr {
        Expr::Dup(_) => true,
        Expr::All(xs) | Expr::Any(xs) => xs.iter().any(has_duplicate),
        Expr::Not(x) => has_duplicate(x),
        _ => false,
    }
}

pub(super) enum TrashedPlan {
    AllNonRoot,
    FlagsOnly,
    FlagsOrParents(FxHashSet<Id>),
}

pub(super) enum Plan<'a> {
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
    Flag(EntryFlags, bool),
    Trashed(TrashedPlan),
    CreatedUnknown,
    Ext(Vec<u16>),
    Number(Field, i128, i128),
    Text(Target, Finder<'a>),
    FuzzyName {
        finder: Finder<'a>,
        query: &'a [u8],
        query_mask: u64,
        ascii_query: bool,
        allow_pinyin: bool,
        word_fuzzy: bool,
        allow_typo: bool,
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
pub(super) struct CompileCtx<'a> {
    pub index: &'a Index,
    pub generation: &'a Generation,
    pub ticket: u64,
    pub scope: Option<&'a [Id]>,
    pub candidates: usize,
    pub allow_dir_table: bool,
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
            Self::Flag(..) | Self::Trashed(_) | Self::CreatedUnknown => 0,
            Self::Ext(_)
            | Self::Number(Field::Size | Field::Alloc | Field::Modified | Field::Created, ..)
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

    fn compile_text(k: Target, b: &'a [u8], ctx: CompileCtx<'_>) -> Result<Self, Cancelled> {
        let use_dir_table = ctx.use_dir_table();
        Ok(match k {
            Target::FuzzyName | Target::TypoName | Target::FuzzyTypoName => {
                let allow_fuzzy = matches!(k, Target::FuzzyName | Target::FuzzyTypoName);
                let allow_typo =
                    matches!(k, Target::TypoName | Target::FuzzyTypoName) && typo::is_typo_query(b);
                Self::FuzzyName {
                    finder: Finder::new(b),
                    query: b,
                    query_mask: fuzzy::ascii_mask(b),
                    ascii_query: !b.is_empty() && b.is_ascii(),
                    allow_pinyin: allow_fuzzy,
                    word_fuzzy: allow_fuzzy && fuzzy::is_fuzzy_query(b),
                    allow_typo,
                }
            }
            Target::Path | Target::CasePath if use_dir_table && !b.is_empty() => {
                Self::PathDir(PathDirPlan::build(
                    ctx.index,
                    k != Target::CasePath,
                    b,
                    ctx.generation,
                    ctx.ticket,
                )?)
            }
            Target::Parent if use_dir_table && !b.is_empty() => Self::ParentDir(
                ParentDirPlan::build_text(ctx.index, b, ctx.generation, ctx.ticket)?,
            ),
            _ => Self::Text(k, Finder::new(b)),
        })
    }

    fn compile_glob(k: Target, g: &'a Glob, ctx: CompileCtx<'_>) -> Result<Self, Cancelled> {
        let use_dir_table = ctx.use_dir_table();
        Ok(match k {
            Target::Parent if use_dir_table => Self::ParentDir(ParentDirPlan::build_glob(
                ctx.index,
                g,
                ctx.generation,
                ctx.ticket,
            )?),
            Target::Path | Target::CasePath if use_dir_table => {
                if let Some(lit) = g.required_literal() {
                    Self::PathGlob {
                        target: k,
                        glob: g,
                        prefilter: PathDirPlan::build(
                            ctx.index,
                            k != Target::CasePath,
                            &lit,
                            ctx.generation,
                            ctx.ticket,
                        )?,
                    }
                } else {
                    Self::Glob(k, g)
                }
            }
            _ => Self::Glob(k, g),
        })
    }

    pub(super) fn compile(
        e: &'a Expr,
        known: Option<&Expr>,
        ctx: CompileCtx<'_>,
    ) -> Result<Self, Cancelled> {
        Ok(match e {
            Expr::All(xs) => {
                let terms: Vec<_> = xs
                    .iter()
                    .filter(|term| !known.is_some_and(|old| implies(old, term)))
                    .collect();
                let has_selective = terms.iter().any(|term| {
                    matches!(
                        term,
                        Expr::Ext(_)
                            | Expr::Number(..)
                            | Expr::Dup(_)
                            | Expr::Text(
                                Target::Name
                                    | Target::FuzzyName
                                    | Target::TypoName
                                    | Target::FuzzyTypoName
                                    | Target::Case,
                                _
                            )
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
            Expr::Flag(f) => Self::Flag(*f, true),
            Expr::Trashed => {
                let (all_non_root, dirs) = ctx.index.trash_parent_dirs();
                if all_non_root {
                    Self::Trashed(TrashedPlan::AllNonRoot)
                } else if dirs.is_empty() {
                    Self::Trashed(TrashedPlan::FlagsOnly)
                } else {
                    Self::Trashed(TrashedPlan::FlagsOrParents(dirs.into_iter().collect()))
                }
            }
            Expr::CreatedUnknown => Self::CreatedUnknown,
            Expr::Ext(xs) => Self::Ext(
                xs.iter()
                    .filter_map(|s| ctx.index.extension_id(s))
                    .collect(),
            ),
            Expr::Number(f, low, high) => Self::Number(*f, *low, *high),
            Expr::Text(k, b) => Self::compile_text(*k, b, ctx)?,
            Expr::Glob(k, g) => Self::compile_glob(*k, g, ctx)?,
            Expr::Regex(s) => Self::Regex(&s.0),
            Expr::Dup(name) => Self::Dup(compile_dup(ctx, *name)?),
        })
    }

    pub(super) fn test(
        &self,
        index: &Index,
        id: Id,
        scratch: &mut PathScratch<'a>,
        root: Option<Id>,
    ) -> bool {
        match self {
            Self::All(xs) => xs.iter().all(|x| x.test(index, id, scratch, root)),
            Self::Any(xs) => xs.iter().any(|x| x.test(index, id, scratch, root)),
            Self::Not(x) => !x.test(index, id, scratch, root),
            Self::Flag(f, b) => index.flags(id).contains(*f) == *b,
            Self::Trashed(plan) => match plan {
                TrashedPlan::AllNonRoot => id != Id::ROOT,
                TrashedPlan::FlagsOnly => index.is_trashed(id),
                TrashedPlan::FlagsOrParents(dirs) => {
                    index.is_trashed(id) || dirs.contains(&index.parent(id))
                }
            },
            Self::CreatedUnknown => index.created(id).is_none(),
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
                    Field::Created => {
                        let Some(cr) = index.created(id) else {
                            return false;
                        };
                        i128::from(cr)
                    }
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
            Self::Regex(r) => scratch.regex(r).is_match(index.name(id)),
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
                allow_pinyin,
                word_fuzzy,
                allow_typo,
            } => {
                if finder.find(index.lower(id)).is_some() {
                    return true;
                }
                if *ascii_query {
                    let orig = index.name(id);
                    if *allow_pinyin
                        && pinyin::has_cjk(orig)
                        && let Ok(name_str) = std::str::from_utf8(orig)
                        && pinyin::matches(name_str, query)
                    {
                        return true;
                    }
                    if *word_fuzzy && fuzzy::matches_word_fuzzy(orig, query, *query_mask) {
                        return true;
                    }
                    if *allow_typo && typo::matches_typo(orig, query, *query_mask) {
                        return true;
                    }
                }
                false
            }
        }
    }
}
