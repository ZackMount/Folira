//! Canonical Unicode NFC normalization and case-folding with a zero-overhead ASCII fast path.

use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};

#[inline]
fn is_already_lowercase(s: &str) -> bool {
    s.chars().all(|c| {
        let mut lo = c.to_lowercase();
        lo.next() == Some(c) && lo.next().is_none()
    })
}

#[cold]
#[inline(never)]
fn nfc_non_ascii(bytes: &[u8], target: &mut Vec<u8>) {
    for chunk in bytes.utf8_chunks() {
        let valid = chunk.valid();
        if !valid.is_empty() {
            if is_nfc_quick(valid.chars()) == IsNormalized::Yes {
                target.extend_from_slice(valid.as_bytes());
            } else {
                for c in valid.nfc() {
                    target.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
            }
        }
        target.extend_from_slice(chunk.invalid());
    }
}

/// Normalize valid UTF-8 chunks of `bytes` to Unicode NFC while preserving invalid
/// byte sequences verbatim (never substituting `U+FFFD`). ASCII takes a zero-cost copy path.
pub fn nfc_into(bytes: &[u8], target: &mut Vec<u8>) {
    target.clear();
    if bytes.is_ascii() {
        target.extend_from_slice(bytes);
        return;
    }
    nfc_non_ascii(bytes, target);
}

#[must_use]
pub fn nfc(bytes: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    nfc_into(bytes, &mut v);
    v
}

#[cold]
#[inline(never)]
fn fold_non_ascii(bytes: &[u8], target: &mut Vec<u8>) {
    for chunk in bytes.utf8_chunks() {
        let valid = chunk.valid();
        if !valid.is_empty() {
            if is_nfc_quick(valid.chars()) == IsNormalized::Yes && is_already_lowercase(valid) {
                target.extend_from_slice(valid.as_bytes());
            } else {
                for c in valid.nfc().flat_map(char::to_lowercase).nfc() {
                    target.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
            }
        }
        target.extend_from_slice(chunk.invalid());
    }
}

/// Canonical NFC + Unicode lowercase folding for case-insensitive comparison.
/// Preserves raw invalid UTF-8 bytes verbatim and keeps a fast ASCII lowercase path.
pub fn fold_into(bytes: &[u8], target: &mut Vec<u8>) {
    target.clear();
    if bytes.is_ascii() {
        target.extend_from_slice(bytes);
        target.make_ascii_lowercase();
        return;
    }
    fold_non_ascii(bytes, target);
}

#[must_use]
pub fn fold(bytes: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    fold_into(bytes, &mut v);
    v
}
