//! Zero-allocation smart word-boundary fuzzy matching for Latin/mixed filenames.
//!
//! Matches acronyms and multi-word abbreviations (`vsc` -> `Visual Studio Code.app`,
//! `fsev` -> `fs_events.rs`, `cml` -> `CMakeLists.txt`, `docpdf` -> `document.pdf`) while
//! rejecting mid-word noise (`mac` never matches `cmake_cache.rs`). Strictly prefix-monotonic
//! so incremental query narrowing stays exact.

pub(crate) const FUZZY_MIN_LEN: usize = 3;
const MAX_NAME: usize = 128;
const MAX_QUERY: usize = 64;

#[inline]
#[must_use]
pub(crate) fn ascii_mask(bytes: &[u8]) -> u64 {
    let mut mask = 0u64;
    for &b in bytes {
        let lb = b.to_ascii_lowercase();
        let bit = match lb {
            b'a'..=b'z' => lb - b'a',
            b'0'..=b'9' => 26 + (lb - b'0'),
            _ => continue,
        };
        mask |= 1u64 << bit;
    }
    mask
}

#[inline]
#[must_use]
pub(crate) fn is_fuzzy_query(query_lower: &[u8]) -> bool {
    query_lower.len() >= FUZZY_MIN_LEN
        && query_lower.len() <= MAX_QUERY
        && query_lower
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

#[inline]
fn is_sep(b: u8) -> bool {
    matches!(
        b,
        b'_' | b'-' | b'.' | b'/' | b' ' | b'(' | b')' | b'[' | b']' | b'+'
    )
}

#[inline]
fn is_word_boundary(name: &[u8], i: usize) -> bool {
    if i == 0 {
        return true;
    }
    let prev = name[i - 1];
    let cur = name[i];
    if prev >= 0x80 || is_sep(prev) {
        return true;
    }
    if prev.is_ascii_lowercase() && cur.is_ascii_uppercase() {
        return true;
    }
    if cur.is_ascii_uppercase() && i + 1 < name.len() && name[i + 1].is_ascii_lowercase() {
        return true;
    }
    prev.is_ascii_alphabetic() != cur.is_ascii_alphabetic()
        && (prev.is_ascii_alphanumeric() && cur.is_ascii_alphanumeric())
}

fn match_step(
    name: &[u8],
    ni: usize,
    query: &[u8],
    qi: usize,
    visited: &mut [u64; MAX_NAME],
) -> bool {
    if qi + 1 == query.len() {
        return true;
    }
    let bit = 1u64 << qi;
    if visited[ni] & bit != 0 {
        return false;
    }
    visited[ni] |= bit;

    let next_q = query[qi + 1];
    // Contiguous continuation inside the current word.
    if ni + 1 < name.len()
        && name[ni + 1].to_ascii_lowercase() == next_q
        && match_step(name, ni + 1, query, qi + 1, visited)
    {
        return true;
    }
    // Jump to any subsequent word boundary matching `next_q`.
    for pos in (ni + 1)..name.len() {
        if is_word_boundary(name, pos)
            && name[pos].to_ascii_lowercase() == next_q
            && match_step(name, pos, query, qi + 1, visited)
        {
            return true;
        }
    }
    false
}

/// Match `query_lower` against `orig_name` using word-boundary + contiguous-chunk rules.
/// `query_mask` is precomputed once per query via [`ascii_mask`].
#[must_use]
pub(crate) fn matches_word_fuzzy(orig_name: &[u8], query_lower: &[u8], query_mask: u64) -> bool {
    if !is_fuzzy_query(query_lower) {
        return false;
    }
    let len = orig_name.len().min(MAX_NAME);
    let name = &orig_name[..len];
    if (ascii_mask(name) & query_mask) != query_mask {
        return false;
    }
    let first = query_lower[0];
    let mut visited = [0u64; MAX_NAME];
    for pos in 0..len {
        if is_word_boundary(name, pos)
            && name[pos].to_ascii_lowercase() == first
            && match_step(name, pos, query_lower, 0, &mut visited)
        {
            return true;
        }
    }
    false
}

/// Compute matched ASCII byte spans in `name` for UI highlight rendering (~30 visible rows).
pub(crate) fn highlight_ranges(
    name: &str,
    query_lower: &[u8],
    out: &mut Vec<std::ops::Range<usize>>,
) {
    if !is_fuzzy_query(query_lower) {
        return;
    }
    let bytes = name.as_bytes();
    let len = bytes.len().min(MAX_NAME);
    let slice = &bytes[..len];
    let first = query_lower[0];
    let mut visited = [0u64; MAX_NAME];
    let mut path = Vec::with_capacity(query_lower.len());
    for pos in 0..len {
        if is_word_boundary(slice, pos) && slice[pos].to_ascii_lowercase() == first {
            path.clear();
            path.push(pos);
            if trace_step(slice, pos, query_lower, 0, &mut visited, &mut path) {
                for &idx in &path {
                    if let Some(last) = out.last_mut()
                        && last.end == idx
                    {
                        last.end = idx + 1;
                    } else {
                        out.push(idx..idx + 1);
                    }
                }
                return;
            }
        }
    }
}

fn trace_step(
    name: &[u8],
    ni: usize,
    query: &[u8],
    qi: usize,
    visited: &mut [u64; MAX_NAME],
    path: &mut Vec<usize>,
) -> bool {
    if qi + 1 == query.len() {
        return true;
    }
    let bit = 1u64 << qi;
    if visited[ni] & bit != 0 {
        return false;
    }
    visited[ni] |= bit;

    let next_q = query[qi + 1];
    if ni + 1 < name.len() && name[ni + 1].to_ascii_lowercase() == next_q {
        path.push(ni + 1);
        if trace_step(name, ni + 1, query, qi + 1, visited, path) {
            return true;
        }
        path.pop();
    }
    for pos in (ni + 1)..name.len() {
        if is_word_boundary(name, pos) && name[pos].to_ascii_lowercase() == next_q {
            path.push(pos);
            if trace_step(name, pos, query, qi + 1, visited, path) {
                return true;
            }
            path.pop();
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(name: &str, q: &str) -> bool {
        let ql = q.as_bytes();
        matches_word_fuzzy(name.as_bytes(), ql, ascii_mask(ql))
    }

    #[test]
    fn matches_acronyms_and_word_chunks_without_midword_noise() {
        assert!(hit("Visual Studio Code.app", "vsc"));
        assert!(hit("CMakeLists.txt", "cml"));
        assert!(hit("fs_events.rs", "fsev"));
        assert!(hit("fs_events.rs", "fsevents"));
        assert!(hit("package.json", "pjs"));
        assert!(hit("document.pdf", "docpdf"));
        assert!(hit("AGENTS.md", "agmd"));
        assert!(hit("my_app_config.rs", "mac"));
        // Reject mid-word noise.
        assert!(!hit("cmake_cache.rs", "mac"));
        assert!(!hit("message_handler_cache.rs", "mac"));
    }
}
