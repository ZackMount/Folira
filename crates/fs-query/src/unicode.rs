//! Canonical NFC/NFD match-range mapping for search highlighting.
//!
//! Search compares NFC-normalized (and case-folded when case-insensitive) bytes while display
//! renders the exact original filename/path. This module maps normalized byte spans back to
//! valid UTF-8 byte spans in the display string, handling many-to-one (`e\u{0301}` -> `é`),
//! one-to-many (`İ` -> `i\u{0307}`), combining marks, Japanese dakuten, Hangul Jamo, and Emoji.

use memchr::memmem;
use std::ops::Range;
use unicode_normalization::char::canonical_combining_class;

#[derive(Clone, Copy)]
struct Cluster {
    orig_start: usize,
    orig_end: usize,
    norm_start: usize,
    norm_end: usize,
}

#[inline]
fn continues_hangul(prev: char, cur: char) -> bool {
    let p = prev as u32;
    let c = cur as u32;
    let prev_lead = (0x1100..=0x1112).contains(&p);
    let prev_vowel = (0x1161..=0x1175).contains(&p);
    let prev_syllable_lv = (0xAC00..=0xD7A3).contains(&p) && (p - 0xAC00).is_multiple_of(28);
    let cur_vowel = (0x1161..=0x1175).contains(&c);
    let cur_trail = (0x11A8..=0x11C2).contains(&c);
    (prev_lead && cur_vowel) || ((prev_vowel || prev_syllable_lv) && cur_trail)
}

fn build_clusters(display: &str, case_sensitive: bool) -> (Vec<u8>, Vec<Cluster>) {
    let mut norm = Vec::with_capacity(display.len());
    let mut clusters = Vec::new();
    let mut scratch = Vec::new();

    let mut iter = display.char_indices().peekable();
    while let Some((orig_start, first_ch)) = iter.next() {
        let mut orig_end = orig_start + first_ch.len_utf8();
        let mut prev_ch = first_ch;
        while let Some(&(next_idx, next_ch)) = iter.peek() {
            if canonical_combining_class(next_ch) != 0 || continues_hangul(prev_ch, next_ch) {
                iter.next();
                orig_end = next_idx + next_ch.len_utf8();
                prev_ch = next_ch;
            } else {
                break;
            }
        }
        let slice = &display.as_bytes()[orig_start..orig_end];
        if case_sensitive {
            fs_index::nfc_into(slice, &mut scratch);
        } else {
            fs_index::fold_into(slice, &mut scratch);
        }
        let norm_start = norm.len();
        norm.extend_from_slice(&scratch);
        let norm_end = norm.len();
        clusters.push(Cluster {
            orig_start,
            orig_end,
            norm_start,
            norm_end,
        });
    }
    (norm, clusters)
}

fn map_norm_range(clusters: &[Cluster], m_start: usize, m_end: usize) -> Option<Range<usize>> {
    if m_start >= m_end || clusters.is_empty() {
        return None;
    }
    // First cluster whose normalized end strictly exceeds `m_start`.
    let first_idx = clusters.partition_point(|c| c.norm_end <= m_start);
    if first_idx >= clusters.len() {
        return None;
    }
    // Last cluster whose normalized start is strictly before `m_end`.
    let after_last = clusters.partition_point(|c| c.norm_start < m_end);
    if after_last <= first_idx {
        return None;
    }
    let orig_start = clusters[first_idx].orig_start;
    let orig_end = clusters[after_last - 1].orig_end;
    (orig_start < orig_end).then_some(orig_start..orig_end)
}

/// Find all non-overlapping occurrences of `needle` (already NFC-normalized, and folded if
/// `!case_sensitive`) inside `display`, appending valid UTF-8 display byte ranges to `out`.
pub(crate) fn highlight_text(
    display: &str,
    needle: &[u8],
    case_sensitive: bool,
    out: &mut Vec<Range<usize>>,
) {
    if display.is_empty() || needle.is_empty() {
        return;
    }
    if display.is_ascii() && needle.is_ascii() {
        if case_sensitive {
            for pos in memmem::find_iter(display.as_bytes(), needle) {
                out.push(pos..pos + needle.len());
            }
        } else {
            let lowered = display.as_bytes().to_ascii_lowercase();
            for pos in memmem::find_iter(&lowered, needle) {
                out.push(pos..pos + needle.len());
            }
        }
        return;
    }
    let (norm, clusters) = build_clusters(display, case_sensitive);
    for pos in memmem::find_iter(&norm, needle) {
        if let Some(mapped) = map_norm_range(&clusters, pos, pos + needle.len()) {
            out.push(mapped);
        }
    }
}

/// Match a compiled glob highlight regex against normalized `display` bytes and map each
/// literal capture group back to valid UTF-8 byte ranges in `display`.
pub(crate) fn highlight_glob(
    display: &str,
    re: &regex::bytes::Regex,
    case_sensitive: bool,
    out: &mut Vec<Range<usize>>,
) {
    if display.is_empty() {
        return;
    }
    if display.is_ascii() {
        let bytes = display.as_bytes();
        let lowered;
        let target = if case_sensitive {
            bytes
        } else {
            lowered = bytes.to_ascii_lowercase();
            &lowered
        };
        for cap in re.captures_iter(target) {
            for idx in 1..cap.len() {
                if let Some(m) = cap.get(idx) {
                    out.push(m.range());
                }
            }
        }
        return;
    }
    let (norm, clusters) = build_clusters(display, case_sensitive);
    for cap in re.captures_iter(&norm) {
        for idx in 1..cap.len() {
            if let Some(m) = cap.get(idx)
                && let Some(mapped) = map_norm_range(&clusters, m.start(), m.end())
            {
                out.push(mapped);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::highlight_text;

    #[test]
    fn maps_nfc_nfd_combining_dakuten_and_turkish_i_safely() {
        let mut out = Vec::new();
        // NFC query against NFD display (`Cafe\u{0301}.pdf`).
        let nfd = "Cafe\u{0301}.pdf";
        highlight_text(nfd, &fs_index::fold("Café".as_bytes()), false, &mut out);
        assert_eq!(out, vec![0..6]);
        assert_eq!(&nfd[out[0].clone()], "Cafe\u{0301}");

        // NFD query against NFC display (`Café.pdf`).
        out.clear();
        let nfc = "Café.pdf";
        highlight_text(
            nfc,
            &fs_index::fold("cafe\u{0301}".as_bytes()),
            false,
            &mut out,
        );
        assert_eq!(out, vec![0..5]);
        assert_eq!(&nfc[out[0].clone()], "Café");

        // Case-sensitive NFC query against NFD display.
        out.clear();
        highlight_text(nfd, &fs_index::nfc("Café".as_bytes()), true, &mut out);
        assert_eq!(out, vec![0..6]);
        out.clear();
        highlight_text(nfd, &fs_index::nfc("café".as_bytes()), true, &mut out);
        assert_eq!(out, [] as [std::ops::Range<usize>; 0]);

        // Japanese NFD dakuten (`か\u{3099}`) matched by NFC `が`.
        out.clear();
        let jp_nfd = "か\u{3099}そ\u{3099}う.png";
        highlight_text(jp_nfd, &fs_index::fold("がぞ".as_bytes()), false, &mut out);
        assert_eq!(out, vec![0..12]);
        assert_eq!(&jp_nfd[out[0].clone()], "か\u{3099}そ\u{3099}");

        // Turkish dotted capital `İ` (`U+0130` -> `i\u{0307}`): one-to-many lowercase expansion.
        out.clear();
        let turkish = "İ.TXT";
        highlight_text(turkish, b"i", false, &mut out);
        assert_eq!(out, vec![0..2]);
        assert_eq!(&turkish[out[0].clone()], "İ");
    }
}
