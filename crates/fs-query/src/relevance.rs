//! Query-context relevance scoring and cancellable parallel sorting.
//!
//! Computed strictly on demand when `SearchSort::Relevance` is selected so default column
//! sorts keep their zero-overhead fast paths and static `VolumeIndex` caches untouched.

use crate::{
    executor::{Cancelled, Generation},
    fuzzy,
    glob::Glob,
    parser::{Expr, Query, Target},
    path_filter::PathScratch,
    pinyin,
    typo::{self, TypoMatch},
};
use fs_index::{EntryId as Id, VolumeIndex as Index};
use memchr::memmem::Finder;
use rayon::prelude::*;
use std::cmp::Ordering;

enum ScoreNode<'a> {
    All(Vec<Self>),
    Any(Vec<Self>),
    Text(Target, Box<TextTerm<'a>>),
    Glob { target: Target, glob: &'a Glob },
    Regex(&'a regex::bytes::Regex),
}

pub(crate) struct Scorer<'a>(ScoreNode<'a>);

impl<'a> Scorer<'a> {
    /// Compile a relevance scorer for positive text/glob/regex terms in `query`.
    /// Returns `None` when `query` has no positive text predicates (e.g., empty query or
    /// pure structured filters like `size:>100mb ext:pdf`).
    pub(crate) fn compile(query: &'a Query) -> Option<Self> {
        Self::compile_expr(&query.expr).map(Self)
    }

    fn compile_expr(expr: &'a Expr) -> Option<ScoreNode<'a>> {
        match expr {
            Expr::All(xs) => {
                let mut children: Vec<_> = xs.iter().filter_map(Self::compile_expr).collect();
                match children.len() {
                    0 => None,
                    1 => Some(children.remove(0)),
                    _ => Some(ScoreNode::All(children)),
                }
            }
            Expr::Any(xs) => {
                let mut children: Vec<_> = xs.iter().filter_map(Self::compile_expr).collect();
                match children.len() {
                    0 => None,
                    1 => Some(children.remove(0)),
                    _ => Some(ScoreNode::Any(children)),
                }
            }
            // Negations and structured filters narrow candidates without inflating text score.
            Expr::Not(_)
            | Expr::Dir(_)
            | Expr::Dataless
            | Expr::Flag(_)
            | Expr::Trashed
            | Expr::CreatedUnknown
            | Expr::Ext(_)
            | Expr::Number(..)
            | Expr::Dup(_) => None,
            Expr::Text(target, bytes) => Some(ScoreNode::Text(
                *target,
                Box::new(TextTerm::new(
                    bytes,
                    matches!(target, Target::FuzzyName | Target::FuzzyTypoName),
                    matches!(target, Target::TypoName | Target::FuzzyTypoName),
                )),
            )),
            Expr::Glob(target, glob) => Some(ScoreNode::Glob {
                target: *target,
                glob,
            }),
            Expr::Regex(pat) => Some(ScoreNode::Regex(&pat.0)),
        }
    }

    pub(crate) fn score(&self, index: &Index, id: Id, scratch: &mut PathScratch<'a>) -> u32 {
        score_node(&self.0, index, id, scratch)
    }
}

#[inline]
fn tightness_bonus(query_len: usize, target_len: usize, cap: u32) -> u32 {
    if target_len == 0 {
        return 0;
    }
    let q = query_len.min(target_len) as u64;
    let t = target_len as u64;
    ((q * u64::from(cap)) / t) as u32
}

#[inline]
fn stem_slice(name: &[u8], is_dir: bool) -> &[u8] {
    if is_dir {
        // Treat `.app` / bundle directory suffixes as removable stems too when scoring
        // exact stem matches (e.g. `Visual Studio Code.app`).
        if let Some(dot) = name.iter().rposition(|&b| b == b'.').filter(|&i| i > 0) {
            return &name[..dot];
        }
        return name;
    }
    match name.iter().rposition(|&b| b == b'.').filter(|&i| i > 0) {
        Some(dot) => &name[..dot],
        None => name,
    }
}

#[inline]
fn is_ascii_sep(b: u8) -> bool {
    matches!(
        b,
        b'_' | b'-' | b'.' | b'/' | b' ' | b'(' | b')' | b'[' | b']' | b'+'
    )
}

#[inline]
fn is_boundary_at(orig: &[u8], pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    let prev = orig[pos - 1];
    let cur = orig[pos];
    if prev >= 0x80 || cur >= 0x80 || is_ascii_sep(prev) {
        return true;
    }
    if prev.is_ascii_lowercase() && cur.is_ascii_uppercase() {
        return true;
    }
    if cur.is_ascii_uppercase() && pos + 1 < orig.len() && orig[pos + 1].is_ascii_lowercase() {
        return true;
    }
    prev.is_ascii_alphabetic() != cur.is_ascii_alphabetic()
        && prev.is_ascii_alphanumeric()
        && cur.is_ascii_alphanumeric()
}

fn score_exact_name(
    lower: &[u8],
    orig: &[u8],
    query: &[u8],
    pos: usize,
    is_dir: bool,
    case_sensitive: bool,
) -> u32 {
    let target = if case_sensitive { orig } else { lower };
    let stem = stem_slice(target, is_dir);
    let exact_case_bonus = u32::from(
        !case_sensitive
            && orig
                .get(pos..pos + query.len())
                .is_some_and(|slice| slice == query),
    ) * 40;

    if target == query {
        return 10_000 + exact_case_bonus;
    }
    if stem == query {
        return 8_500 + exact_case_bonus + tightness_bonus(query.len(), target.len(), 200);
    }
    if pos == 0 {
        return 7_000 + exact_case_bonus + tightness_bonus(query.len(), stem.len().max(1), 500);
    }
    let boundary = if target.len() == orig.len() {
        is_boundary_at(orig, pos)
    } else {
        pos > 0 && is_ascii_sep(target[pos - 1])
    };
    let pos_penalty = (pos as u32).min(120);
    if boundary {
        5_800 + exact_case_bonus + tightness_bonus(query.len(), target.len(), 400)
            - pos_penalty.min(200)
    } else {
        4_000 + exact_case_bonus + tightness_bonus(query.len(), target.len(), 300)
            - pos_penalty.min(200)
    }
}

fn score_word_fuzzy_quality(orig: &[u8], query: &[u8], is_dir: bool) -> u32 {
    let starts_at_zero = !orig.is_empty() && orig[0].to_ascii_lowercase() == query[0];
    let stem_len = stem_slice(orig, is_dir).len().max(1);
    if starts_at_zero {
        // Stem-start acronym (`vsc` -> `Visual Studio Code.app`, `cml` -> `CMakeLists.txt`)
        // intentionally outranks mid-word substring noise (`avsc_test.log` at ~4000).
        5_200 + tightness_bonus(query.len(), stem_len, 400)
    } else {
        3_200 + tightness_bonus(query.len(), orig.len().max(1), 300)
    }
}

fn score_pinyin_quality(orig: &[u8], query: &[u8], is_dir: bool) -> u32 {
    let stem_len = stem_slice(orig, is_dir).len().max(1);
    let Ok(text) = std::str::from_utf8(orig) else {
        return 3_400;
    };
    let mut ranges = Vec::with_capacity(4);
    pinyin::highlight_ranges(text, query, &mut ranges);
    let starts_at_zero = ranges.first().is_some_and(|r| r.start == 0);
    let contiguous = ranges.len() == 1;
    let base = match (starts_at_zero, contiguous) {
        (true, true) => 5_400,
        (true, false) => 4_800,
        (false, true) => 4_400,
        (false, false) => 3_300,
    };
    let matched_bytes: usize = ranges.iter().map(|r| r.end - r.start).sum();
    base + tightness_bonus(matched_bytes, stem_len, 400)
}

struct TextTerm<'a> {
    finder: Finder<'a>,
    query: &'a [u8],
    query_mask: u64,
    word_fuzzy: bool,
    allow_typo: bool,
    allow_pinyin: bool,
}
impl<'a> TextTerm<'a> {
    fn new(bytes: &'a [u8], allow_fuzzy: bool, allow_typo: bool) -> Self {
        let ascii_query = !bytes.is_empty() && bytes.is_ascii();
        Self {
            finder: Finder::new(bytes),
            query: bytes,
            query_mask: if ascii_query && (allow_fuzzy || allow_typo) {
                fuzzy::ascii_mask(bytes)
            } else {
                0
            },
            word_fuzzy: allow_fuzzy && fuzzy::is_fuzzy_query(bytes),
            allow_typo: allow_typo && typo::is_typo_query(bytes),
            allow_pinyin: ascii_query && allow_fuzzy,
        }
    }
    fn score(&self, lower: &[u8], orig: &[u8], is_dir: bool, case_sensitive: bool) -> u32 {
        let Self {
            finder,
            query,
            query_mask,
            word_fuzzy,
            allow_typo,
            allow_pinyin,
        } = self;
        if let Some(pos) = finder.find(lower) {
            return score_exact_name(lower, orig, query, pos, is_dir, case_sensitive);
        }
        if *allow_pinyin || *allow_typo {
            if *allow_pinyin
                && pinyin::has_cjk(orig)
                && let Ok(name_str) = std::str::from_utf8(orig)
                && pinyin::matches(name_str, query)
            {
                return score_pinyin_quality(orig, query, is_dir);
            }
            if *word_fuzzy && fuzzy::matches_word_fuzzy(orig, query, *query_mask) {
                return score_word_fuzzy_quality(orig, query, is_dir);
            }
            if *allow_typo && let Some(tm) = typo::find_typo_match(orig, query, *query_mask) {
                let stem_len = stem_slice(orig, is_dir).len().max(1);
                return match tm {
                    TypoMatch::FullWord { start, .. } => {
                        let bonus = if start == 0 { 150 } else { 0 };
                        1_800 + bonus + tightness_bonus(query.len(), stem_len, 200)
                    }
                    TypoMatch::PrefixWord { start, .. } => {
                        let bonus = if start == 0 { 100 } else { 0 };
                        1_400 + bonus + tightness_bonus(query.len(), stem_len, 200)
                    }
                };
            }
        }
        0
    }
}

/// Rank literal saved queries with the same match quality as file names.
/// Operators are part of the displayed text here, so a partial expression is searchable.
#[must_use]
pub fn rank_text<'a>(
    query: &str,
    options: crate::parser::Options,
    items: impl Iterator<Item = (usize, &'a str)>,
    limit: usize,
) -> Vec<usize> {
    let case = options.case || options.regex;
    let normalized = |s: &str| {
        if case {
            s.as_bytes().to_vec()
        } else {
            fs_index::fold(s.as_bytes())
        }
    };
    let needle = normalized(query.trim());
    if needle.is_empty() {
        return items.take(limit).map(|(i, _)| i).collect();
    }
    let make = |q| {
        TextTerm::new(
            q,
            !case && options.fuzzy,
            !case && options.typo.is_enabled(),
        )
    };
    let phrase = make(&needle);
    let words: Vec<_> = needle
        .split(u8::is_ascii_whitespace)
        .filter(|w| !w.is_empty())
        .map(make)
        .collect();
    let mut ranks = Vec::new();
    for (id, raw) in items {
        let lower = normalized(raw);
        let score = |term: &TextTerm<'_>| term.score(&lower, raw.as_bytes(), false, case);
        let mut value = score(&phrase);
        if value == 0 && words.len() > 1 && !options.regex {
            value = words.iter().map(score).min().unwrap_or(0).min(3999);
        }
        if value != 0 {
            ranks.push((std::cmp::Reverse(value), id));
        }
    }
    ranks.sort_unstable();
    ranks.into_iter().take(limit).map(|(_, id)| id).collect()
}

fn score_node<'a>(
    node: &ScoreNode<'a>,
    index: &Index,
    id: Id,
    scratch: &mut PathScratch<'a>,
) -> u32 {
    match node {
        ScoreNode::All(xs) => xs.iter().fold(0u32, |acc, x| {
            acc.saturating_add(score_node(x, index, id, scratch))
        }),
        ScoreNode::Any(xs) => xs
            .iter()
            .map(|x| score_node(x, index, id, scratch))
            .max()
            .unwrap_or(0),
        ScoreNode::Text(target, term) => {
            let is_dir = index.is_dir(id);
            let finder = &term.finder;
            let query = term.query;
            match target {
                Target::Name | Target::FuzzyName | Target::TypoName | Target::FuzzyTypoName => {
                    term.score(index.lower(id), index.name(id), is_dir, false)
                }
                Target::Case => {
                    let Some(bytes) = scratch.target_bytes(index, id, Target::Case, None) else {
                        return 0;
                    };
                    finder.find(bytes).map_or(0, |pos| {
                        score_exact_name(bytes, bytes, query, pos, is_dir, true)
                    })
                }
                Target::Path | Target::CasePath | Target::Parent => {
                    let Some(bytes) = scratch.target_bytes(index, id, *target, None) else {
                        return 0;
                    };
                    let Some(pos) = finder.find(bytes) else {
                        return 0;
                    };
                    let leaf_start = bytes.iter().rposition(|&b| b == b'/').map_or(0, |p| p + 1);
                    let in_leaf = *target != Target::Parent && pos >= leaf_start;
                    let base = if in_leaf { 4_200 } else { 2_800 };
                    base + tightness_bonus(query.len(), bytes.len().max(1), 400)
                }
            }
        }
        ScoreNode::Glob { target, glob } => {
            let Some(bytes) = scratch.target_bytes(index, id, *target, None) else {
                return 0;
            };
            if !glob.matches_bytes(bytes) {
                return 0;
            }
            let base = if matches!(target, Target::Path | Target::CasePath | Target::Parent) {
                2_500
            } else {
                4_500
            };
            base + tightness_bonus(16, bytes.len().max(16), 300)
        }
        ScoreNode::Regex(re) => {
            let name = index.name(id);
            scratch.regex(re).find(name).map_or(0, |m| {
                4_500 + tightness_bonus(m.len(), name.len().max(1), 400)
            })
        }
    }
}

/// Score all matched `ids` in parallel and sort by `(score Desc, lower Asc, id Asc)` with
/// bounded cancellation checks throughout scoring and parallel merge sorting.
pub(crate) fn score_and_sort(
    index: &Index,
    ids: &[Id],
    scorer: &Scorer<'_>,
    generation: &Generation,
    ticket: u64,
) -> Result<(Vec<Id>, Vec<u32>), Cancelled> {
    generation.check(ticket)?;
    let scored_chunks: Vec<Vec<(Id, u32)>> = ids
        .par_chunks(8192)
        .map_init(PathScratch::default, |scratch, chunk| {
            generation.check(ticket)?;
            let mut out = Vec::with_capacity(chunk.len());
            for &id in chunk {
                out.push((id, scorer.score(index, id, scratch)));
            }
            Ok(out)
        })
        .collect::<Result<_, Cancelled>>()?;

    let mut pairs = Vec::with_capacity(ids.len());
    for chunk in scored_chunks {
        pairs.extend_from_slice(&chunk);
    }
    generation.check(ticket)?;

    let cmp = |(a, sa): (Id, u32), (b, sb): (Id, u32)| {
        sb.cmp(&sa)
            .then_with(|| index.lower(a).cmp(index.lower(b)))
            .then_with(|| a.cmp(&b))
    };
    parallel_sort(&mut pairs, cmp, generation, ticket)?;

    let mut sorted_ids = Vec::with_capacity(pairs.len());
    let mut sorted_scores = Vec::with_capacity(pairs.len());
    for (id, score) in pairs {
        sorted_ids.push(id);
        sorted_scores.push(score);
    }
    Ok((sorted_ids, sorted_scores))
}

fn parallel_sort<T: Copy + Send + Sync>(
    items: &mut [T],
    cmp: impl Fn(T, T) -> Ordering + Sync,
    generation: &Generation,
    ticket: u64,
) -> Result<(), Cancelled> {
    const RUN: usize = 2048;
    generation.check(ticket)?;
    if items.len() <= RUN {
        items.sort_unstable_by(|&a, &b| cmp(a, b));
        return generation.check(ticket);
    }
    items.par_chunks_mut(RUN).try_for_each(|chunk| {
        generation.check(ticket)?;
        chunk.sort_unstable_by(|&a, &b| cmp(a, b));
        Ok(())
    })?;
    let mut scratch = items.to_vec();
    let len = items.len();
    for width in std::iter::successors(Some(RUN), |w| w.checked_mul(2)).take_while(|&w| w < len) {
        scratch
            .par_chunks_mut(width * 2)
            .zip(items.par_chunks(width * 2))
            .try_for_each(|(out, input)| {
                let (left, right) = input.split_at(width.min(input.len()));
                let (mut a, mut b) = (0, 0);
                for (i, slot) in out.iter_mut().enumerate() {
                    if i % 2048 == 0 {
                        generation.check(ticket)?;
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
        for (out, src) in items.chunks_mut(8192).zip(scratch.chunks(8192)) {
            generation.check(ticket)?;
            out.copy_from_slice(src);
        }
    }
    generation.check(ticket)
}
