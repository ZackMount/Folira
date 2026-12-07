//! Read-only decoder for `AEFS0001` v2 chunked zstd snapshots (introduced in PR #2) so
//! existing v2 caches auto-upgrade seamlessly to `AEFS0003` v3 on the next checkpoint.

use super::{
    Corrupted, Id, Result, SnapshotError, Span, Volume, VolumeIndex,
    codec::{Cursor, decompress_exact, unpack_wide},
};
use bytemuck::cast_slice_mut;
use rayon::prelude::*;
use std::{fs, io::Read};

const MIN_CHUNK_SIZE: usize = 64 * 1024;
const MAX_CHUNK_SIZE: usize = 4 * 1024 * 1024;
const EXC_RECORD_BYTES: usize = 10;
const WIDE_RECORD_BYTES: usize = 12;

enum DecodeJob<'a> {
    Raw(&'a [u8], &'a mut [u8]),
    Exc(&'a [u8], &'a mut [(Id, Span)]),
    DeltaU32(&'a [u8], &'a mut [u32]),
    DeltaU64(&'a [u8], &'a mut [u64]),
    Spans(&'a [u8], &'a mut [Span]),
}

fn decode_job(
    job: DecodeJob<'_>,
    decompressor: &mut zstd::bulk::Decompressor<'_>,
    scratch: &mut Vec<u8>,
) -> Result<()> {
    match job {
        DecodeJob::Raw(src, dst) => decompress_exact(decompressor, src, dst),
        DecodeJob::Exc(src, dst) => {
            let count = dst.len();
            scratch.resize(count * EXC_RECORD_BYTES, 0);
            decompress_exact(decompressor, src, scratch)?;
            let (id_bytes, rest) = scratch.split_at(count * 4);
            let (off_bytes, len_bytes) = rest.split_at(count * 4);
            let (mut prev_id, mut prev_off) = (0u32, 0u32);
            for (((out, &id_b), &off_b), &len_b) in dst
                .iter_mut()
                .zip(id_bytes.as_chunks::<4>().0)
                .zip(off_bytes.as_chunks::<4>().0)
                .zip(len_bytes.as_chunks::<2>().0)
            {
                prev_id = prev_id.wrapping_add(u32::from_le_bytes(id_b));
                prev_off = prev_off.wrapping_add(u32::from_le_bytes(off_b));
                *out = (
                    Id(prev_id),
                    Span {
                        offset: prev_off,
                        len: u16::from_le_bytes(len_b),
                        ext: 0,
                    },
                );
            }
            Ok(())
        }
        DecodeJob::DeltaU32(src, dst) => {
            decompress_exact(decompressor, src, cast_slice_mut(dst))?;
            let mut prev = 0u32;
            for x in dst {
                prev = prev.wrapping_add(*x);
                *x = prev;
            }
            Ok(())
        }
        DecodeJob::DeltaU64(src, dst) => {
            decompress_exact(decompressor, src, cast_slice_mut(dst))?;
            let mut prev = 0u64;
            for x in dst {
                prev = prev.wrapping_add(*x);
                *x = prev;
            }
            Ok(())
        }
        DecodeJob::Spans(src, dst) => {
            let count = dst.len();
            scratch.resize(count * 8, 0);
            decompress_exact(decompressor, src, scratch)?;
            let (off_bytes, rest) = scratch.split_at(count * 4);
            let (len_bytes, ext_bytes) = rest.split_at(count * 2);
            let mut prev = 0u32;
            for (((out, &off_b), &len_b), &ext_b) in dst
                .iter_mut()
                .zip(off_bytes.as_chunks::<4>().0)
                .zip(len_bytes.as_chunks::<2>().0)
                .zip(ext_bytes.as_chunks::<2>().0)
            {
                prev = prev.wrapping_add(u32::from_le_bytes(off_b));
                *out = Span {
                    offset: prev,
                    len: u16::from_le_bytes(len_b),
                    ext: u16::from_le_bytes(ext_b),
                };
            }
            Ok(())
        }
    }
}

struct Meta {
    lower_len: usize,
    originals_len: usize,
    exc_count: usize,
    wide_counts: [usize; 4],
    chunk_size: usize,
}

impl Meta {
    fn expected_blocks(&self, n: usize) -> Option<usize> {
        let c = self.chunk_size;
        let total_wide = self
            .wide_counts
            .iter()
            .try_fold(0usize, |acc, &w| acc.checked_add(w))?;
        let wide_bytes = total_wide.checked_mul(WIDE_RECORD_BYTES)?;
        let u32_blocks = n.div_ceil(c / 4);
        let u16_blocks = n.div_ceil(c / 2);
        let u64_blocks = n.div_ceil(c / 8);
        let mut total = 0usize;
        for count in [
            self.lower_len.div_ceil(c),
            self.originals_len.div_ceil(c),
            self.exc_count.div_ceil(c / EXC_RECORD_BYTES),
            u32_blocks,
            u64_blocks,
            u16_blocks,
            u32_blocks,
            u32_blocks,
            u32_blocks,
            u32_blocks,
            u64_blocks,
            wide_bytes.div_ceil(c),
        ] {
            total = total.checked_add(count)?;
        }
        Some(total)
    }
}

fn parse_meta<'a>(
    cursor: &mut Cursor<'a>,
    index: &mut VolumeIndex,
    n: usize,
) -> Result<(Meta, Vec<&'a [u8]>)> {
    if cursor.bytes()? != index.volume.uuid.as_bytes()
        || cursor.bytes()? != index.volume.mount.as_os_str().as_encoded_bytes()
    {
        return Err(SnapshotError::WrongVolume);
    }
    let ext_count = cursor.u32()? as usize;
    if !(1..=65536).contains(&ext_count) {
        return Err(Corrupted);
    }
    index.init_names()?;
    for i in 0..ext_count {
        let key = cursor.bytes()?;
        if usize::from(index.names.intern(key)?) != i {
            return Err(Corrupted);
        }
    }
    let lower_len = usize::try_from(cursor.u64()?).map_err(|_| Corrupted)?;
    let originals_len = usize::try_from(cursor.u64()?).map_err(|_| Corrupted)?;
    if u32::try_from(lower_len).is_err() || u32::try_from(originals_len).is_err() {
        return Err(Corrupted);
    }
    let exception_count = cursor.u32()? as usize;
    if exception_count > n {
        return Err(Corrupted);
    }
    let mut wide_counts = [0usize; 4];
    for slot in &mut wide_counts {
        let count = cursor.u32()? as usize;
        if count > n {
            return Err(Corrupted);
        }
        *slot = count;
    }
    let chunk_size = cursor.u32()? as usize;
    if !(MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&chunk_size) || !chunk_size.is_multiple_of(8) {
        return Err(Corrupted);
    }
    let meta = Meta {
        lower_len,
        originals_len,
        exc_count: exception_count,
        wide_counts,
        chunk_size,
    };
    let block_count = cursor.u32()? as usize;
    if meta.expected_blocks(n) != Some(block_count) {
        return Err(Corrupted);
    }
    let table_bytes = block_count.checked_mul(4).ok_or(Corrupted)?;
    let table = cursor.take(table_bytes)?;
    let mut slices = Vec::with_capacity(block_count);
    for &entry in table.as_chunks::<4>().0 {
        let size = u32::from_le_bytes(entry) as usize;
        slices.push(cursor.take(size)?);
    }
    if !cursor.data.is_empty() {
        return Err(Corrupted);
    }
    Ok((meta, slices))
}

fn decode_columns(index: &mut VolumeIndex, meta: &Meta, slices: &[&[u8]], n: usize) -> Result<()> {
    let chunk = meta.chunk_size;
    index.names.lower = vec![0u8; meta.lower_len];
    index.names.originals = vec![0u8; meta.originals_len];
    let mut exc = vec![(Id::NONE, Span::default()); meta.exc_count];
    let total_wides: usize = meta.wide_counts.iter().sum();
    let mut wide_buf = vec![0u8; total_wides * WIDE_RECORD_BYTES];

    let mut parent = vec![Id::NONE; n];
    let mut span = vec![Span::default(); n];
    let mut flags = vec![0u16; n];
    let mut logical_c = vec![0u32; n];
    let mut allocated_c = vec![0u32; n];
    let mut modified_c = vec![0u32; n];
    let mut created_c = vec![0u32; n];
    let mut inode = vec![0u64; n];

    let mut jobs = Vec::with_capacity(slices.len());
    let mut si = slices.iter().copied();
    let mut next = || si.next().expect("validated block count");
    for dst in index.names.lower.chunks_mut(chunk) {
        jobs.push(DecodeJob::Raw(next(), dst));
    }
    for dst in index.names.originals.chunks_mut(chunk) {
        jobs.push(DecodeJob::Raw(next(), dst));
    }
    for dst in exc.chunks_mut(chunk / EXC_RECORD_BYTES) {
        jobs.push(DecodeJob::Exc(next(), dst));
    }
    for dst in cast_slice_mut::<Id, u32>(&mut parent).chunks_mut(chunk / 4) {
        jobs.push(DecodeJob::DeltaU32(next(), dst));
    }
    for dst in span.chunks_mut(chunk / 8) {
        jobs.push(DecodeJob::Spans(next(), dst));
    }
    for dst in flags.chunks_mut(chunk / 2) {
        jobs.push(DecodeJob::Raw(next(), cast_slice_mut(dst)));
    }
    for dst in logical_c.chunks_mut(chunk / 4) {
        jobs.push(DecodeJob::Raw(next(), cast_slice_mut(dst)));
    }
    for dst in allocated_c.chunks_mut(chunk / 4) {
        jobs.push(DecodeJob::Raw(next(), cast_slice_mut(dst)));
    }
    for dst in modified_c.chunks_mut(chunk / 4) {
        jobs.push(DecodeJob::DeltaU32(next(), dst));
    }
    for dst in created_c.chunks_mut(chunk / 4) {
        jobs.push(DecodeJob::DeltaU32(next(), dst));
    }
    for dst in inode.chunks_mut(chunk / 8) {
        jobs.push(DecodeJob::DeltaU64(next(), dst));
    }
    for dst in wide_buf.chunks_mut(chunk) {
        jobs.push(DecodeJob::Raw(next(), dst));
    }

    jobs.into_par_iter().try_for_each_init(
        || (zstd::bulk::Decompressor::new(), Vec::with_capacity(chunk)),
        |(decomp, scratch), job| {
            let decomp = decomp.as_mut().map_err(|_| Corrupted)?;
            decode_job(job, decomp, scratch)
        },
    )?;

    let mut prev_id = None;
    for (id, mut s) in exc {
        if id.i() >= n
            || prev_id.is_some_and(|p| id <= p)
            || s.len == 0
            || s.range().end > index.names.originals.len()
        {
            return Err(Corrupted);
        }
        prev_id = Some(id);
        s.ext = span[id.i()].ext;
        index.names.exceptions.insert(id, s);
    }

    let mut wide_cursor = Cursor { data: &wide_buf };
    index.c.parent = parent;
    index.c.span = span;
    index.c.flags = flags;
    index.c.logical = unpack_wide(logical_c, meta.wide_counts[0], &mut wide_cursor)?;
    index.c.allocated = unpack_wide(allocated_c, meta.wide_counts[1], &mut wide_cursor)?;
    index.c.modified = unpack_wide(modified_c, meta.wide_counts[2], &mut wide_cursor)?;
    index.c.created = unpack_wide(created_c, meta.wide_counts[3], &mut wide_cursor)?;
    index.c.inode = inode;
    Ok(())
}

pub(super) fn load(
    volume: Volume,
    mut file: fs::File,
    header: &[u8; 64],
    remaining: u64,
) -> Result<VolumeIndex> {
    let payload_len = usize::try_from(remaining).map_err(|_| Corrupted)?;
    let mut payload = vec![0u8; payload_len];
    file.read_exact(&mut payload)?;

    let mut hasher = blake3::Hasher::new();
    hasher.update(&header[..32]);
    hasher.update_rayon(&payload);
    if hasher.finalize().as_bytes() != &header[32..64] {
        return Err(Corrupted);
    }

    let mut index = VolumeIndex::blank(volume);
    index.last_fsevent_id = bytemuck::pod_read_unaligned(&header[16..24]);
    let n = bytemuck::pod_read_unaligned::<u32>(&header[24..28]) as usize;
    if n == 0 {
        return Err(Corrupted);
    }

    let mut cursor = Cursor { data: &payload };
    let (meta, slices) = parse_meta(&mut cursor, &mut index, n)?;
    decode_columns(&mut index, &meta, &slices, n)?;

    if !index.live(Id::ROOT) || !index.is_dir(Id::ROOT) || index.parent(Id::ROOT) != Id::NONE {
        return Err(Corrupted);
    }
    index.restore_tree()?;
    index.recount_names()?;
    index.trim();
    Ok(index)
}
