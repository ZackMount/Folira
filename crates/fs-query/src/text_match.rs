//! Forgiving plain-text search matcher with substring, Mandarin Pinyin, word-boundary fuzzy,
//! non-contiguous CJK subsequence, and 1-edit typo tolerance ("guess" matching).
//!
//! Designed for Settings/Preferences search and UI pickers where query syntax operators should
//! NOT be interpreted and users expect natural multi-language recall.

use crate::{fuzzy, pinyin};
use std::ops::Range;

/// Result of matching a single text field against a plain-text query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldMatch {
    pub score: u16,
    pub ranges: Vec<Range<usize>>,
}

/// Match a single query token (already lowercased, non-empty) against `text`.
#[must_use]
pub fn match_token(text: &str, token_lower: &str) -> Option<FieldMatch> {
    if text.is_empty() || token_lower.is_empty() {
        return None;
    }
    let mut ranges = Vec::new();

    // 1. Exact case-insensitive substring match (highest priority).
    if let Some((start, end)) = find_case_insensitive(text, token_lower) {
        let mut score = 140_u16;
        if start == 0 || is_boundary_before(text, start) {
            score += 30;
        }
        if start == 0 && end == text.len() {
            score += 20;
        }
        ranges.push(start..end);
        return Some(FieldMatch { score, ranges });
    }

    let ql = token_lower.as_bytes();
    // 2. Mandarin Pinyin full/initial/mixed match on CJK text.
    if token_lower.is_ascii() && pinyin::has_cjk(text.as_bytes()) && pinyin::matches(text, ql) {
        pinyin::highlight_ranges(text, ql, &mut ranges);
        return Some(FieldMatch { score: 110, ranges });
    }

    // 3. Word-boundary fuzzy / acronym match (`tm` / `fsev` / `vsc`).
    if token_lower.is_ascii()
        && fuzzy::is_fuzzy_query(ql)
        && fuzzy::matches_word_fuzzy(text.as_bytes(), ql, fuzzy::ascii_mask(ql))
    {
        fuzzy::highlight_ranges(text, ql, &mut ranges);
        return Some(FieldMatch { score: 92, ranges });
    }

    // 4. Non-contiguous CJK character subsequence (`搜索隐藏` -> `搜索结果中隐藏文件夹`).
    if !token_lower.is_ascii()
        && token_lower.chars().count() >= 2
        && match_cjk_subsequence(text, token_lower, &mut ranges)
    {
        return Some(FieldMatch { score: 78, ranges });
    }

    // 5. Typo-tolerant ASCII word match (1 transposition / substitution / insertion / deletion).
    if token_lower.is_ascii()
        && ql.len() >= 3
        && let Some(span) = find_typo_word(text, ql)
    {
        ranges.push(span);
        return Some(FieldMatch { score: 66, ranges });
    }

    // 6. Loose ASCII subsequence fallback (`shrtct` -> `Shortcut`, `aprc` -> `Appearance`).
    if token_lower.is_ascii() && ql.len() >= 3 && match_ascii_subsequence(text, ql, &mut ranges) {
        return Some(FieldMatch { score: 52, ranges });
    }

    None
}

/// Match a whitespace-tokenized query against a list of weighted text fields `(text, weight)`.
/// Every token must match at least one field; returns aggregate score plus per-field merged
/// highlight ranges for UI rendering.
#[must_use]
pub fn match_fields(fields: &[(&str, u16)], query: &str) -> Option<(u32, Vec<Vec<Range<usize>>>)> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return None;
    }
    let mut per_field: Vec<Vec<Range<usize>>> = vec![Vec::new(); fields.len()];
    let mut total_score = 0_u32;

    for token in &tokens {
        let mut best_score = 0_u32;
        for (idx, &(text, weight)) in fields.iter().enumerate() {
            if let Some(hit) = match_token(text, token) {
                let weighted = u32::from(hit.score) * u32::from(weight.max(1));
                best_score = best_score.max(weighted);
                per_field[idx].extend(hit.ranges);
            }
        }
        if best_score == 0 {
            return None;
        }
        total_score = total_score.saturating_add(best_score);
    }

    for ranges in &mut per_field {
        merge_ranges(ranges);
    }
    Some((total_score, per_field))
}

fn find_case_insensitive(text: &str, needle_lower: &str) -> Option<(usize, usize)> {
    if needle_lower.is_ascii() {
        let nb = needle_lower.as_bytes();
        let tb = text.as_bytes();
        if nb.len() > tb.len() {
            return None;
        }
        for start in 0..=(tb.len() - nb.len()) {
            if tb[start..start + nb.len()]
                .iter()
                .zip(nb.iter())
                .all(|(&a, &b)| a.to_ascii_lowercase() == b)
            {
                return Some((start, start + nb.len()));
            }
        }
        return None;
    }
    // Unicode case-insensitive search preserving exact UTF-8 byte offsets in `text`.
    let needle_chars: Vec<char> = needle_lower.chars().collect();
    let text_chars: Vec<(usize, char)> = text
        .char_indices()
        .map(|(i, c)| (i, c.to_lowercase().next().unwrap_or(c)))
        .collect();
    if needle_chars.len() > text_chars.len() {
        return None;
    }
    for i in 0..=(text_chars.len() - needle_chars.len()) {
        if text_chars[i..i + needle_chars.len()]
            .iter()
            .zip(needle_chars.iter())
            .all(|(&(_, tc), &nc)| tc == nc)
        {
            let start = text_chars[i].0;
            let end_idx = i + needle_chars.len();
            let end = if end_idx < text_chars.len() {
                text_chars[end_idx].0
            } else {
                text.len()
            };
            return Some((start, end));
        }
    }
    None
}

fn is_boundary_before(text: &str, byte_idx: usize) -> bool {
    let Some(prev) = text[..byte_idx].chars().next_back() else {
        return true;
    };
    !prev.is_alphanumeric()
}

fn match_cjk_subsequence(text: &str, token_lower: &str, out: &mut Vec<Range<usize>>) -> bool {
    let want: Vec<char> = token_lower.chars().collect();
    let mut wi = 0usize;
    let mut spans = Vec::with_capacity(want.len());
    for (byte_idx, ch) in text.char_indices() {
        let lc = ch.to_lowercase().next().unwrap_or(ch);
        if lc == want[wi] {
            spans.push(byte_idx..(byte_idx + ch.len_utf8()));
            wi += 1;
            if wi == want.len() {
                merge_ranges(&mut spans);
                out.extend(spans);
                return true;
            }
        }
    }
    false
}

fn match_ascii_subsequence(text: &str, ql: &[u8], out: &mut Vec<Range<usize>>) -> bool {
    let tb = text.as_bytes();
    let mut qi = 0usize;
    let mut spans = Vec::with_capacity(ql.len());
    for (i, &b) in tb.iter().enumerate() {
        if b.is_ascii() && b.to_ascii_lowercase() == ql[qi] {
            spans.push(i..(i + 1));
            qi += 1;
            if qi == ql.len() {
                // Reject excessively sparse hits spread across unrelated words.
                let span_len = spans.last().map_or(0, |r| r.end) - spans[0].start;
                if span_len <= ql.len() * 3 + 4 {
                    merge_ranges(&mut spans);
                    out.extend(spans);
                    return true;
                }
                return false;
            }
        }
    }
    false
}

fn find_typo_word(text: &str, ql: &[u8]) -> Option<Range<usize>> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && !bytes[i].is_ascii_alphanumeric() {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
            i += 1;
        }
        let word = &bytes[start..i];
        if word.len() >= 3 && within_one_edit(word, ql) {
            return Some(start..i);
        }
    }
    None
}

/// Optimal string alignment (Damerau-Levenshtein) distance `<= 1` against either the full word
/// or a matching-length prefix of a longer word (`shrot` -> `shortcut`).
fn within_one_edit(word_orig: &[u8], query: &[u8]) -> bool {
    let check = |cand: &[u8]| -> bool {
        let m = cand.len();
        let n = query.len();
        if m.abs_diff(n) > 1 {
            return false;
        }
        let eq = |a: u8, b: u8| a.to_ascii_lowercase() == b;
        let mut i = 0;
        while i < m && i < n && eq(cand[i], query[i]) {
            i += 1;
        }
        if i == m && i == n {
            return true;
        }
        // Adjacent transposition (`blru` <-> `blur`).
        if m == n
            && i + 1 < m
            && eq(cand[i], query[i + 1])
            && eq(cand[i + 1], query[i])
            && (i + 2..m).all(|k| eq(cand[k], query[k]))
        {
            return true;
        }
        // Single substitution.
        if m == n && (i + 1..m).all(|k| eq(cand[k], query[k])) {
            return true;
        }
        // Single deletion from `cand`.
        if m == n + 1 && (i..n).all(|k| eq(cand[k + 1], query[k])) {
            return true;
        }
        // Single insertion into `cand`.
        if m + 1 == n && (i..m).all(|k| eq(cand[k], query[k + 1])) {
            return true;
        }
        false
    };
    if check(word_orig) {
        return true;
    }
    if word_orig.len() > query.len() && query.len() >= 4 {
        return check(&word_orig[..query.len()]);
    }
    false
}

fn merge_ranges(ranges: &mut Vec<Range<usize>>) {
    if ranges.len() <= 1 {
        return;
    }
    ranges.sort_unstable_by_key(|r| (r.start, r.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges.drain(..) {
        if let Some(last) = merged.last_mut()
            && r.start <= last.end
        {
            last.end = last.end.max(r.end);
        } else {
            merged.push(r);
        }
    }
    *ranges = merged;
}

#[cfg(test)]
mod tests {
    use super::{match_fields, match_token};

    #[test]
    fn matches_exact_pinyin_fuzzy_cjk_subsequence_and_typos() {
        let exact = match_token("Fade Blur Radius", "blur").expect("exact match");
        assert_eq!(exact.ranges, vec![5..9]);

        let py = match_token("渐变模糊半径", "mohu").expect("pinyin full");
        assert_eq!(py.ranges.len(), 1);
        assert_eq!(&"渐变模糊半径"[py.ranges[0].clone()], "模糊");

        let init = match_token("快捷键", "kjj").expect("pinyin initials");
        assert_eq!(&"快捷键"[init.ranges[0].clone()], "快捷键");

        let cjk_sub = match_token("搜索结果中隐藏文件夹", "搜索隐藏").expect("cjk subseq");
        assert_eq!(cjk_sub.ranges.len(), 2);

        let typo = match_token("Fade Blur Radius", "blru").expect("transposition typo");
        assert_eq!(&"Fade Blur Radius"[typo.ranges[0].clone()], "Blur");

        let multi = match_fields(
            &[("渐变模糊半径", 3), ("动效", 1), ("fade blur radius", 1)],
            "dongxiao mohu",
        );
        assert!(multi.is_some());
    }
}
