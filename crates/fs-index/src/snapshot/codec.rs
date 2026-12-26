//! Pure lossless integer transforms (`ZigZag`, Byte-Shuffle, APFS 4 KiB allocation residual)
//! and chunked `zstd` block codecs used by `AEFS0004` snapshots without unsafe code.

use super::{Corrupted, Id, Result, Span, VolumeIndex};
use crate::{F, FxHashMap, Packed, fold_into, names::Originals};
use memmap2::MmapMut;
use rayon::prelude::*;
use std::io;

const NAME_REBUILD_BLOCK: usize = 65_536;

pub(super) struct Cursor<'a> {
    pub data: &'a [u8],
}

impl<'a> Cursor<'a> {
    pub(super) fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (head, tail) = self.data.split_at_checked(n).ok_or(Corrupted)?;
        self.data = tail;
        Ok(head)
    }
    pub(super) fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    pub(super) fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    pub(super) fn bytes(&mut self) -> Result<&'a [u8]> {
        let len = self.u32()? as usize;
        self.take(len)
    }
}

pub(super) fn unpack_wide<const UNIT: u64>(
    compact: Vec<u32>,
    count: usize,
    cursor: &mut Cursor<'_>,
) -> Result<Packed<UNIT>> {
    if compact.iter().filter(|&&x| x == u32::MAX).count() != count {
        return Err(Corrupted);
    }
    let mut wide = FxHashMap::with_capacity_and_hasher(count, rustc_hash::FxBuildHasher);
    for _ in 0..count {
        let id = Id(cursor.u32()?);
        let val = cursor.u64()?;
        if id.i() >= compact.len() || compact[id.i()] != u32::MAX || wide.insert(id, val).is_some()
        {
            return Err(Corrupted);
        }
    }
    Ok(Packed { compact, wide })
}

#[inline]
const fn zigzag_u32(v: u32) -> u32 {
    let s = v.cast_signed();
    ((s << 1) ^ (s >> 31)).cast_unsigned()
}

#[inline]
const fn unzigzag_u32(z: u32) -> u32 {
    (z >> 1) ^ (z & 1).wrapping_neg()
}

#[inline]
const fn zigzag_u64(v: u64) -> u64 {
    let s = v.cast_signed();
    ((s << 1) ^ (s >> 63)).cast_unsigned()
}

#[inline]
const fn unzigzag_u64(z: u64) -> u64 {
    (z >> 1) ^ (z & 1).wrapping_neg()
}

/// Predicts the compact `Packed<512>` allocated size of a standard 4 KiB-aligned APFS file.
/// Used with `wrapping_sub` / `wrapping_add` so sparse, compressed, or wide files stay 100% lossless.
#[inline]
pub(super) fn predict_allocated(logical: u32, flags: u16) -> u32 {
    const ZERO_MASK: u16 =
        F::IS_DIR.bits() | F::TOMBSTONE.bits() | F::IS_DATALESS.bits() | F::IS_HARDLINK_DUP.bits();
    if flags & ZERO_MASK != 0 || logical == 0 || logical == u32::MAX {
        0
    } else {
        let blocks = u64::from(logical).div_ceil(4096) * 8;
        u32::try_from(blocks).unwrap_or(0)
    }
}

fn shuffle_u16(src: &[u16], out: &mut Vec<u8>) {
    let n = src.len();
    out.resize(n * 2, 0);
    let (p0, p1) = out.split_at_mut(n);
    for (i, &v) in src.iter().enumerate() {
        let b = v.to_le_bytes();
        p0[i] = b[0];
        p1[i] = b[1];
    }
}

fn unshuffle_u16(src: &[u8], dst: &mut [u16]) {
    let n = dst.len();
    let (p0, p1) = src.split_at(n);
    for i in 0..n {
        dst[i] = u16::from_le_bytes([p0[i], p1[i]]);
    }
}

fn shuffle_u32(src: impl ExactSizeIterator<Item = u32>, out: &mut Vec<u8>) {
    let n = src.len();
    out.resize(n * 4, 0);
    let (p0, rest) = out.split_at_mut(n);
    let (p1, rest) = rest.split_at_mut(n);
    let (p2, p3) = rest.split_at_mut(n);
    for (i, v) in src.enumerate() {
        let b = v.to_le_bytes();
        p0[i] = b[0];
        p1[i] = b[1];
        p2[i] = b[2];
        p3[i] = b[3];
    }
}

fn unshuffle_u32(src: &[u8], dst: &mut [u32]) {
    let n = dst.len();
    let (p0, rest) = src.split_at(n);
    let (p1, rest) = rest.split_at(n);
    let (p2, p3) = rest.split_at(n);
    for i in 0..n {
        dst[i] = u32::from_le_bytes([p0[i], p1[i], p2[i], p3[i]]);
    }
}

fn shuffle_u64(src: impl ExactSizeIterator<Item = u64>, out: &mut Vec<u8>) {
    let n = src.len();
    out.resize(n * 8, 0);
    let (p0, rest) = out.split_at_mut(n);
    let (p1, rest) = rest.split_at_mut(n);
    let (p2, rest) = rest.split_at_mut(n);
    let (p3, rest) = rest.split_at_mut(n);
    let (p4, rest) = rest.split_at_mut(n);
    let (p5, rest) = rest.split_at_mut(n);
    let (p6, p7) = rest.split_at_mut(n);
    for (i, v) in src.enumerate() {
        let b = v.to_le_bytes();
        p0[i] = b[0];
        p1[i] = b[1];
        p2[i] = b[2];
        p3[i] = b[3];
        p4[i] = b[4];
        p5[i] = b[5];
        p6[i] = b[6];
        p7[i] = b[7];
    }
}

fn unshuffle_u64(src: &[u8], dst: &mut [u64]) {
    let n = dst.len();
    let (p0, rest) = src.split_at(n);
    let (p1, rest) = rest.split_at(n);
    let (p2, rest) = rest.split_at(n);
    let (p3, rest) = rest.split_at(n);
    let (p4, rest) = rest.split_at(n);
    let (p5, rest) = rest.split_at(n);
    let (p6, p7) = rest.split_at(n);
    for i in 0..n {
        dst[i] = u64::from_le_bytes([p0[i], p1[i], p2[i], p3[i], p4[i], p5[i], p6[i], p7[i]]);
    }
}

pub(super) enum EncodeJob<'a> {
    Names {
        index: &'a VolumeIndex,
        first: usize,
        skip: usize,
        size: usize,
    },
    Raw(&'a [u8]),
    ShuffledU16(&'a [u16]),
    DeltaU32(&'a [u32], &'a [u16]),
    LogicalU32(&'a [u32], &'a [u16]),
    AllocResidualU32(&'a [u32], &'a [u32], &'a [u16]),
    CreatedDiffU32(&'a [u32], &'a [u32], &'a [u16]),
    DeltaU64(&'a [u64], &'a [u16]),
}

pub(super) enum DecodeJob<'a> {
    Raw(&'a [u8], &'a mut [u8]),
    ShuffledU16(&'a [u8], &'a mut [u16]),
    ShuffledU32(&'a [u8], &'a mut [u32]),
    DeltaU32(&'a [u8], &'a mut [u32]),
    ZigZagU32(&'a [u8], &'a mut [u32]),
    DeltaU64(&'a [u8], &'a mut [u64]),
}

fn copy_names(
    index: &VolumeIndex,
    mut slot: usize,
    mut offset: usize,
    size: usize,
    block: &mut Vec<u8>,
) {
    block.clear();
    while block.len() < size {
        let id = Id(slot as u32);
        if index.live(id) {
            let name = &index.name(id)[offset..];
            let take = name.len().min(size - block.len());
            block.extend_from_slice(&name[..take]);
            offset = 0;
        }
        slot += 1;
    }
}

pub(super) fn encode_job(
    job: &EncodeJob<'_>,
    compressor: &mut zstd::bulk::Compressor<'_>,
    scratch: &mut Vec<u8>,
    encoded: &mut Vec<u8>,
) -> io::Result<Box<[u8]>> {
    const TOMB: u16 = F::TOMBSTONE.bits();
    const DIR_OR_TOMB: u16 = F::IS_DIR.bits() | F::TOMBSTONE.bits();
    let input: &[u8] = match job {
        EncodeJob::Names {
            index,
            first,
            skip,
            size,
        } => {
            copy_names(index, *first, *skip, *size, scratch);
            scratch
        }
        EncodeJob::Raw(bytes) => bytes,
        EncodeJob::ShuffledU16(vals) => {
            shuffle_u16(vals, scratch);
            scratch
        }
        EncodeJob::DeltaU32(vals, flags) => {
            let mut prev = 0u32;
            shuffle_u32(
                vals.iter().zip(*flags).map(|(&x, &f)| {
                    if f & TOMB != 0 {
                        return 0;
                    }
                    let d = zigzag_u32(x.wrapping_sub(prev));
                    prev = x;
                    d
                }),
                scratch,
            );
            scratch
        }
        EncodeJob::LogicalU32(vals, flags) => {
            shuffle_u32(
                vals.iter()
                    .zip(*flags)
                    .map(|(&x, &f)| if f & DIR_OR_TOMB != 0 { 0 } else { x }),
                scratch,
            );
            scratch
        }
        EncodeJob::AllocResidualU32(alloc, logical, flags) => {
            shuffle_u32(
                alloc
                    .iter()
                    .zip(*logical)
                    .zip(*flags)
                    .map(|((&a, &l), &f)| {
                        if f & DIR_OR_TOMB != 0 {
                            0
                        } else {
                            zigzag_u32(a.wrapping_sub(predict_allocated(l, f)))
                        }
                    }),
                scratch,
            );
            scratch
        }
        EncodeJob::CreatedDiffU32(created, modified, flags) => {
            shuffle_u32(
                created
                    .iter()
                    .zip(*modified)
                    .zip(*flags)
                    .map(|((&c, &m), &f)| {
                        if f & TOMB != 0 {
                            0
                        } else {
                            zigzag_u32(c.wrapping_sub(m))
                        }
                    }),
                scratch,
            );
            scratch
        }
        EncodeJob::DeltaU64(vals, flags) => {
            let mut prev = 0u64;
            shuffle_u64(
                vals.iter().zip(*flags).map(|(&x, &f)| {
                    if f & TOMB != 0 {
                        return 0;
                    }
                    let d = zigzag_u64(x.wrapping_sub(prev));
                    prev = x;
                    d
                }),
                scratch,
            );
            scratch
        }
    };
    // Keep one compression bound buffer per worker and retain only the actual
    // bytes of each block until the snapshot's length table has been written.
    encoded.clear();
    compressor.compress_to_buffer(input, encoded)?;
    Ok(encoded.as_slice().into())
}

pub(super) fn decompress_exact(
    decompressor: &mut zstd::bulk::Decompressor<'_>,
    src: &[u8],
    dst: &mut [u8],
) -> Result<()> {
    let written = decompressor
        .decompress_to_buffer(src, dst)
        .map_err(|_| Corrupted)?;
    if written != dst.len() {
        return Err(Corrupted);
    }
    Ok(())
}

pub(super) fn decode_job(
    job: DecodeJob<'_>,
    decompressor: &mut zstd::bulk::Decompressor<'_>,
    scratch: &mut Vec<u8>,
) -> Result<()> {
    match job {
        DecodeJob::Raw(src, dst) => decompress_exact(decompressor, src, dst),
        DecodeJob::ShuffledU16(src, dst) => {
            scratch.resize(dst.len() * 2, 0);
            decompress_exact(decompressor, src, scratch)?;
            unshuffle_u16(scratch, dst);
            Ok(())
        }
        DecodeJob::ShuffledU32(src, dst) => {
            scratch.resize(dst.len() * 4, 0);
            decompress_exact(decompressor, src, scratch)?;
            unshuffle_u32(scratch, dst);
            Ok(())
        }
        DecodeJob::DeltaU32(src, dst) => {
            scratch.resize(dst.len() * 4, 0);
            decompress_exact(decompressor, src, scratch)?;
            unshuffle_u32(scratch, dst);
            let mut prev = 0u32;
            for x in dst {
                prev = prev.wrapping_add(unzigzag_u32(*x));
                *x = prev;
            }
            Ok(())
        }
        DecodeJob::ZigZagU32(src, dst) => {
            scratch.resize(dst.len() * 4, 0);
            decompress_exact(decompressor, src, scratch)?;
            unshuffle_u32(scratch, dst);
            for x in dst {
                *x = unzigzag_u32(*x);
            }
            Ok(())
        }
        DecodeJob::DeltaU64(src, dst) => {
            scratch.resize(dst.len() * 8, 0);
            decompress_exact(decompressor, src, scratch)?;
            unshuffle_u64(scratch, dst);
            let mut prev = 0u64;
            for x in dst {
                prev = prev.wrapping_add(unzigzag_u64(*x));
                *x = prev;
            }
            Ok(())
        }
    }
}

struct NameBlock {
    data: MmapMut,
    lower: std::ops::Range<usize>,
    originals: usize,
    exceptions: Vec<(Id, Span)>,
}

fn rebuild_name_block(
    start: usize,
    spans: &mut [Span],
    raw_names: &[u8],
    name_lens: &[u16],
    flags: &[u16],
    ext_ids: &FxHashMap<std::sync::Arc<[u8]>, u32>,
) -> Result<NameBlock> {
    let mut pos = 0usize;
    // Originals fit in the first part. Folded bytes grow independently in
    // the unused virtual range. Unmapping a finished block returns its pages
    // even when the allocator would retain large freed buffers.
    let base = raw_names.len();
    let mut data = MmapMut::map_anon(base * 3)?;
    let mut lower = base..base;
    let mut originals = 0usize;
    let mut exceptions = Vec::new();
    let mut scratch = Vec::with_capacity(256);
    let mut last_ext: (&[u8], u32) = (b"", 0);

    for (offset, span) in spans.iter_mut().enumerate() {
        let i = start + offset;
        let len = usize::from(name_lens[i]);
        if len == 0 {
            continue;
        }
        let orig = &raw_names[pos..pos + len];
        pos += len;
        let mut needs_fold = false;
        let mut last_dot = 0usize;
        for (idx, &b) in orig.iter().enumerate() {
            if b == 0 || (i != 0 && b == b'/') {
                return Err(Corrupted);
            }
            if b >= 0x80 || b.is_ascii_uppercase() {
                needs_fold = true;
            } else if b == b'.' {
                last_dot = idx;
            }
        }
        if i != 0 && (orig == b"." || orig == b"..") {
            return Err(Corrupted);
        }
        let is_dir = flags[i] & F::IS_DIR.bits() != 0;
        let lower_start = u32::try_from(lower.len()).map_err(|_| Corrupted)?;
        let (folded, dot_pos) = if needs_fold {
            fold_into(orig, &mut scratch);
            let dot = scratch.iter().rposition(|&c| c == b'.').filter(|&p| p > 0);
            (scratch.as_slice(), dot)
        } else {
            (orig, (last_dot > 0).then_some(last_dot))
        };
        let lower_len = u16::try_from(folded.len()).map_err(|_| Corrupted)?;
        let end = lower.end + folded.len();
        if end > data.len() {
            let mut grown = MmapMut::map_anon(end * 2)?;
            grown[..lower.end].copy_from_slice(&data[..lower.end]);
            data = grown;
        }
        data[lower.end..end].copy_from_slice(folded);
        lower.end = end;
        let differs = needs_fold && folded != orig;
        let ext = if is_dir {
            0
        } else if let Some(dot) = dot_pos {
            let key = &folded[dot + 1..];
            if key == last_ext.0 {
                last_ext.1
            } else {
                let id = *ext_ids.get(key).ok_or(Corrupted)?;
                if !differs {
                    last_ext = (&orig[dot + 1..], id);
                }
                id
            }
        } else {
            0
        };
        let ext = Span::packed_ext(ext);
        if differs {
            let orig_start = u32::try_from(originals).map_err(|_| Corrupted)?;
            data[originals..originals + len].copy_from_slice(orig);
            originals += len;
            exceptions.push((
                Id(i as u32),
                Span {
                    offset: orig_start,
                    len: len as u16,
                    ext,
                },
            ));
        }
        *span = Span {
            offset: lower_start,
            len: lower_len,
            ext,
        };
    }
    Ok(NameBlock {
        data,
        lower,
        originals,
        exceptions,
    })
}

pub(super) fn rebuild_names(
    index: &mut VolumeIndex,
    raw_names: Vec<u8>,
    name_lens: &[u16],
) -> Result<()> {
    let flags = &index.c.flags;
    let n = flags.len();
    let num_blocks = n.div_ceil(NAME_REBUILD_BLOCK);
    let mut block_offsets = Vec::with_capacity(num_blocks + 1);
    let mut byte_pos = 0usize;
    for b in 0..num_blocks {
        block_offsets.push(byte_pos);
        let start = b * NAME_REBUILD_BLOCK;
        let end = n.min(start + NAME_REBUILD_BLOCK);
        for i in start..end {
            let tomb = flags[i] & F::TOMBSTONE.bits() != 0;
            let len = usize::from(name_lens[i]);
            if (tomb && len != 0) || (!tomb && len == 0) {
                return Err(Corrupted);
            }
            byte_pos = byte_pos.checked_add(len).ok_or(Corrupted)?;
        }
    }
    if byte_pos != raw_names.len() {
        return Err(Corrupted);
    }
    block_offsets.push(byte_pos);

    let ext_ids = &index.names.ids;
    let mut spans = vec![Span::default(); n];
    let blocks: Vec<NameBlock> = spans
        .par_chunks_mut(NAME_REBUILD_BLOCK)
        .enumerate()
        .map(|(b, dst)| {
            let start = b * NAME_REBUILD_BLOCK;
            let slice = &raw_names[block_offsets[b]..block_offsets[b + 1]];
            rebuild_name_block(start, dst, slice, name_lens, flags, ext_ids)
        })
        .collect::<Result<Vec<_>>>()?;

    // Each worker has consumed its input. Reuse those pages for the folded
    // arena, keeping variable-length Unicode folds independent across blocks.
    let total_lower: usize = blocks.iter().map(|b| b.lower.len()).sum();
    let total_orig: usize = blocks.iter().map(|b| b.originals).sum();
    if u32::try_from(total_lower).is_err() || u32::try_from(total_orig).is_err() {
        return Err(Corrupted);
    }
    let mut lower = raw_names;
    lower.reserve_exact(total_lower.saturating_sub(lower.len()));
    lower.resize(total_lower, 0);
    let mut originals = vec![0; total_orig];
    let mut pieces = Vec::with_capacity(blocks.len());
    let mut names = lower.as_mut_slice();
    let mut raw = originals.as_mut_slice();
    for block in blocks {
        let name_base = (total_lower - names.len()) as u32;
        let orig_base = (total_orig - raw.len()) as u32;
        let (dst, next) = names.split_at_mut(block.lower.len());
        let (original, tail) = raw.split_at_mut(block.originals);
        pieces.push((block, dst, original, name_base, orig_base));
        names = next;
        raw = tail;
    }
    let exceptions: Vec<_> = pieces
        .into_par_iter()
        .zip(spans.par_chunks_mut(NAME_REBUILD_BLOCK))
        .map(
            |((mut block, dst, original, name_base, orig_base), spans)| {
                dst.copy_from_slice(&block.data[block.lower]);
                original.copy_from_slice(&block.data[..block.originals]);
                for s in spans {
                    if s.len != 0 {
                        s.offset += name_base;
                    }
                }
                for (_, s) in &mut block.exceptions {
                    s.offset += orig_base;
                }
                block.exceptions
            },
        )
        .collect();
    index.names.exceptions = Originals::packed(n, exceptions.iter().flatten().copied());
    index.names.lower = lower;
    index.names.originals = originals;
    index.c.span = spans;
    Ok(())
}
