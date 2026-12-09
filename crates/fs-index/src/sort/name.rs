//! Low-memory parallel MSD radix sort for [`SortColumn::Name`].
//!
//! Large partitions (`> 65_536` entries) skip shared prefixes 8 bytes at a time via `u64` XOR
//! masks and scatter raw `EntryId`s (`4 B/entry`, matching numeric radix sort's transient RSS).
//! Once partitions shrink to `<= 65_536` (`<= 1 MiB`), we pack 8-byte big-endian slices into
//! transient `(u64, EntryId)` pairs and finish in cache with `radsort`.

use super::{Cancelled, EntryId, VolumeIndex, check};
use rayon::prelude::*;

const INLINE_LEAF_THRESHOLD: usize = 65_536;
const CHUNK_LEN: usize = 16_384;

#[inline]
fn byte_at(bytes: &[u8], offset: usize) -> u8 {
    bytes.get(offset).copied().unwrap_or(0)
}

#[inline]
fn chunk_at(bytes: &[u8], offset: usize) -> u64 {
    let tail = bytes.get(offset..).unwrap_or(&[]);
    if tail.len() >= 8 {
        u64::from_be_bytes(tail[..8].try_into().expect("8 bytes"))
    } else {
        let mut buf = [0u8; 8];
        buf[..tail.len()].copy_from_slice(tail);
        u64::from_be_bytes(buf)
    }
}

pub(super) fn sort_names(
    v: &VolumeIndex,
    ids: &mut [EntryId],
    cancel: &(impl Fn() -> bool + Sync),
) -> Result<(), Cancelled> {
    check(cancel)?;
    msd_ids(v, ids, 0, cancel)
}

fn msd_ids(
    v: &VolumeIndex,
    ids: &mut [EntryId],
    mut offset: usize,
    cancel: &(impl Fn() -> bool + Sync),
) -> Result<(), Cancelled> {
    check(cancel)?;
    if ids.len() <= 1 {
        return Ok(());
    }
    if ids.len() <= 64 {
        ids.sort_unstable_by(|&a, &b| v.lower(a).cmp(v.lower(b)).then(a.cmp(&b)));
        return check(cancel);
    }
    if ids.len() <= INLINE_LEAF_THRESHOLD {
        return sort_l2_leaf(v, ids, offset, cancel);
    }

    // Fast-skip shared prefixes 8 bytes at a time with zero heap allocation.
    loop {
        let (min_k, max_k) = ids
            .par_chunks(16_384)
            .map(|chunk| {
                check(cancel)?;
                let mut lo = u64::MAX;
                let mut hi = 0u64;
                for &id in chunk {
                    let k = chunk_at(v.lower(id), offset);
                    lo = lo.min(k);
                    hi = hi.max(k);
                }
                Ok((lo, hi))
            })
            .try_reduce(|| (u64::MAX, 0), |(a, b), (c, d)| Ok((a.min(c), b.max(d))))?;
        let diff = min_k ^ max_k;
        if diff == 0 {
            if max_k.trailing_zeros() >= 8 {
                // Every entry ended within this 8-byte window with identical bytes.
                radsort::sort_by_key(ids, |id| id.0);
                return check(cancel);
            }
            offset += 8;
        } else {
            let shared_bytes = (diff.leading_zeros() / 8) as usize;
            offset += shared_bytes;
            break;
        }
    }

    // Parallel 1-byte MSD scatter using only 4 B/entry (`Vec<EntryId>`) plus L1 stack digits.
    let chunks: Vec<_> = ids
        .par_chunks(CHUNK_LEN)
        .map(|chunk| {
            check(cancel)?;
            let mut digits = [0u8; CHUNK_LEN];
            let mut offsets = [0usize; 257];
            for (d, &id) in digits.iter_mut().zip(chunk) {
                let b = byte_at(v.lower(id), offset);
                *d = b;
                offsets[usize::from(b) + 1] += 1;
            }
            for i in 1..257 {
                offsets[i] += offsets[i - 1];
            }
            let mut next = offsets;
            let mut packed = vec![EntryId::NONE; chunk.len()];
            for (&d, &id) in digits.iter().zip(chunk) {
                let pos = &mut next[usize::from(d)];
                packed[*pos] = id;
                *pos += 1;
            }
            Ok((offsets, packed))
        })
        .collect::<Result<_, Cancelled>>()?;

    let mut rest = ids;
    let mut buckets = Vec::with_capacity(256);
    for i in 0..256 {
        let len = chunks.iter().map(|(o, _)| o[i + 1] - o[i]).sum();
        let (bucket, tail) = rest.split_at_mut(len);
        rest = tail;
        buckets.push(bucket);
    }
    buckets
        .par_iter_mut()
        .enumerate()
        .try_for_each(|(i, out)| {
            check(cancel)?;
            let mut start = 0;
            for (offsets, packed) in &chunks {
                let part = &packed[offsets[i]..offsets[i + 1]];
                out[start..start + part.len()].copy_from_slice(part);
                start += part.len();
            }
            Ok(())
        })?;
    drop(chunks);

    buckets
        .into_par_iter()
        .enumerate()
        .filter(|(_, b)| b.len() > 1)
        .try_for_each(|(byte, part)| {
            if byte == 0 {
                // POSIX/APFS names contain no NUL bytes, so bucket 0 holds identical exact names.
                radsort::sort_by_key(part, |id| id.0);
                check(cancel)
            } else {
                msd_ids(v, part, offset + 1, cancel)
            }
        })
}

fn sort_l2_leaf(
    v: &VolumeIndex,
    ids: &mut [EntryId],
    offset: usize,
    cancel: &(impl Fn() -> bool + Sync),
) -> Result<(), Cancelled> {
    check(cancel)?;
    let mut pairs: Vec<(u64, EntryId)> = ids
        .iter()
        .map(|&id| (chunk_at(v.lower(id), offset), id))
        .collect();
    sort_pairs_leaf(&mut pairs, v, offset, cancel)?;
    for (out, &(_, id)) in ids.iter_mut().zip(&pairs) {
        *out = id;
    }
    check(cancel)
}

fn sort_pairs_leaf(
    rows: &mut [(u64, EntryId)],
    v: &VolumeIndex,
    offset: usize,
    cancel: &(impl Fn() -> bool + Sync),
) -> Result<(), Cancelled> {
    check(cancel)?;
    if rows.len() <= 1 {
        return Ok(());
    }
    if rows.len() <= 64 {
        rows.sort_unstable_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| v.lower(a.1).cmp(v.lower(b.1)))
                .then(a.1.cmp(&b.1))
        });
        return Ok(());
    }
    radsort::sort_by_key(rows, |&(k, _)| k);
    let mut i = 0;
    while i < rows.len() {
        let key = rows[i].0;
        let mut j = i + 1;
        while j < rows.len() && rows[j].0 == key {
            j += 1;
        }
        if j - i > 1 {
            resolve_tie_run(&mut rows[i..j], v, offset, cancel)?;
        }
        i = j;
    }
    Ok(())
}

fn resolve_tie_run(
    run: &mut [(u64, EntryId)],
    v: &VolumeIndex,
    offset: usize,
    cancel: &(impl Fn() -> bool + Sync),
) -> Result<(), Cancelled> {
    if run.len() <= 1 {
        return Ok(());
    }
    if run.len() <= 64 {
        run.sort_unstable_by(|a, b| v.lower(a.1).cmp(v.lower(b.1)).then(a.1.cmp(&b.1)));
        return Ok(());
    }
    let next_off = offset + 8;
    let mut min_len = usize::MAX;
    let mut max_len = 0usize;
    for pair in run.iter_mut() {
        let bytes = v.lower(pair.1);
        min_len = min_len.min(bytes.len());
        max_len = max_len.max(bytes.len());
        pair.0 = chunk_at(bytes, next_off);
    }
    if max_len <= next_off {
        if min_len == max_len {
            radsort::sort_by_key(run, |&(_, id)| id.0);
        } else {
            run.sort_unstable_by(|a, b| v.lower(a.1).cmp(v.lower(b.1)).then(a.1.cmp(&b.1)));
        }
        return check(cancel);
    }
    sort_pairs_leaf(run, v, next_off, cancel)
}
