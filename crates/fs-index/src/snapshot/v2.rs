use super::{Corrupted, Id, MAGIC, Result, SnapshotError, Span, VERSION, Volume, VolumeIndex};
use crate::{FxHashMap, Packed};
use bytemuck::{cast_slice, cast_slice_mut};
use rayon::prelude::*;
use std::{
    fs,
    io::{self, BufWriter, Read, Write},
};

const CHUNK_SIZE: usize = 512 * 1024;
const MIN_CHUNK_SIZE: usize = 64 * 1024;
const MAX_CHUNK_SIZE: usize = 4 * 1024 * 1024;
const ZSTD_LEVEL: i32 = 1;
const EXC_RECORD_BYTES: usize = 10;
const WIDE_RECORD_BYTES: usize = 12;

enum EncodeJob<'a> {
    Raw(&'a [u8]),
    Exc(&'a [(Id, Span)]),
    DeltaU32(&'a [u32]),
    DeltaU64(&'a [u64]),
    Spans(&'a [Span]),
}

enum DecodeJob<'a> {
    Raw(&'a [u8], &'a mut [u8]),
    Exc(&'a [u8], &'a mut [(Id, Span)]),
    DeltaU32(&'a [u8], &'a mut [u32]),
    DeltaU64(&'a [u8], &'a mut [u64]),
    Spans(&'a [u8], &'a mut [Span]),
}

fn push_u32_delta(src: impl Iterator<Item = u32>, out: &mut Vec<u8>) {
    let mut prev = 0u32;
    for x in src {
        out.extend_from_slice(&x.wrapping_sub(prev).to_le_bytes());
        prev = x;
    }
}

fn push_u64_delta(src: &[u64], out: &mut Vec<u8>) {
    let mut prev = 0u64;
    for &x in src {
        out.extend_from_slice(&x.wrapping_sub(prev).to_le_bytes());
        prev = x;
    }
}

fn encode_job(
    job: &EncodeJob<'_>,
    compressor: &mut zstd::bulk::Compressor<'_>,
    scratch: &mut Vec<u8>,
) -> io::Result<Vec<u8>> {
    let input: &[u8] = match job {
        EncodeJob::Raw(bytes) => bytes,
        EncodeJob::Exc(items) => {
            scratch.clear();
            push_u32_delta(items.iter().map(|&(id, _)| id.0), scratch);
            push_u32_delta(items.iter().map(|&(_, s)| s.offset), scratch);
            for &(_, s) in *items {
                scratch.extend_from_slice(&s.len.to_le_bytes());
            }
            scratch
        }
        EncodeJob::DeltaU32(vals) => {
            scratch.clear();
            push_u32_delta(vals.iter().copied(), scratch);
            scratch
        }
        EncodeJob::DeltaU64(vals) => {
            scratch.clear();
            push_u64_delta(vals, scratch);
            scratch
        }
        EncodeJob::Spans(spans) => {
            scratch.clear();
            push_u32_delta(spans.iter().map(|s| s.offset), scratch);
            for s in *spans {
                scratch.extend_from_slice(&s.len.to_le_bytes());
            }
            for s in *spans {
                scratch.extend_from_slice(&s.ext.to_le_bytes());
            }
            scratch
        }
    };
    compressor.compress(input)
}

fn decompress_exact(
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

struct Cursor<'a> {
    data: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (head, tail) = self.data.split_at_checked(n).ok_or(Corrupted)?;
        self.data = tail;
        Ok(head)
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn bytes(&mut self) -> Result<&'a [u8]> {
        let len = self.u32()? as usize;
        self.take(len)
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

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> io::Result<()> {
    let len = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

fn pack_wides(out: &mut Vec<u8>, wide: &FxHashMap<Id, u64>) {
    let mut entries: Vec<(u32, u64)> = wide.iter().map(|(&id, &val)| (id.0, val)).collect();
    entries.sort_unstable_by_key(|&(id, _)| id);
    for (id, val) in entries {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&val.to_le_bytes());
    }
}

fn unpack_wide<const UNIT: u64>(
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

fn collect_encode_jobs<'a>(
    index: &'a VolumeIndex,
    exc: &'a [(Id, Span)],
    wide_buf: &'a [u8],
) -> Vec<EncodeJob<'a>> {
    let c = &index.c;
    let mut jobs = Vec::new();
    jobs.extend(index.names.lower.chunks(CHUNK_SIZE).map(EncodeJob::Raw));
    jobs.extend(index.names.originals.chunks(CHUNK_SIZE).map(EncodeJob::Raw));
    jobs.extend(
        exc.chunks(CHUNK_SIZE / EXC_RECORD_BYTES)
            .map(EncodeJob::Exc),
    );
    jobs.extend(
        cast_slice::<Id, u32>(&c.parent)
            .chunks(CHUNK_SIZE / 4)
            .map(EncodeJob::DeltaU32),
    );
    jobs.extend(c.span.chunks(CHUNK_SIZE / 8).map(EncodeJob::Spans));
    jobs.extend(
        c.flags
            .chunks(CHUNK_SIZE / 2)
            .map(|s| EncodeJob::Raw(cast_slice(s))),
    );
    jobs.extend(
        c.logical
            .compact
            .chunks(CHUNK_SIZE / 4)
            .map(|s| EncodeJob::Raw(cast_slice(s))),
    );
    jobs.extend(
        c.allocated
            .compact
            .chunks(CHUNK_SIZE / 4)
            .map(|s| EncodeJob::Raw(cast_slice(s))),
    );
    jobs.extend(
        c.modified
            .compact
            .chunks(CHUNK_SIZE / 4)
            .map(EncodeJob::DeltaU32),
    );
    jobs.extend(
        c.created
            .compact
            .chunks(CHUNK_SIZE / 4)
            .map(EncodeJob::DeltaU32),
    );
    jobs.extend(c.inode.chunks(CHUNK_SIZE / 8).map(EncodeJob::DeltaU64));
    jobs.extend(wide_buf.chunks(CHUNK_SIZE).map(EncodeJob::Raw));
    jobs
}

pub(super) fn encode(index: &VolumeIndex, file: &fs::File) -> io::Result<()> {
    let mut exc = Vec::with_capacity(index.names.exceptions.len());
    exc.extend(index.names.exceptions.iter().map(|(id, &s)| (id, s)));
    let total_wides = index.c.logical.wide.len()
        + index.c.allocated.wide.len()
        + index.c.modified.wide.len()
        + index.c.created.wide.len();
    let mut wide_buf = Vec::with_capacity(total_wides * WIDE_RECORD_BYTES);
    pack_wides(&mut wide_buf, &index.c.logical.wide);
    pack_wides(&mut wide_buf, &index.c.allocated.wide);
    pack_wides(&mut wide_buf, &index.c.modified.wide);
    pack_wides(&mut wide_buf, &index.c.created.wide);

    let jobs = collect_encode_jobs(index, &exc, &wide_buf);
    let compressed: Vec<Vec<u8>> = jobs
        .par_iter()
        .map_init(
            || {
                (
                    zstd::bulk::Compressor::new(ZSTD_LEVEL),
                    Vec::with_capacity(CHUNK_SIZE),
                )
            },
            |(comp, scratch), job| {
                let comp = comp
                    .as_mut()
                    .map_err(|e| io::Error::new(e.kind(), e.to_string()))?;
                encode_job(job, comp, scratch)
            },
        )
        .collect::<io::Result<Vec<_>>>()?;

    let mut meta = Vec::with_capacity(1024 + compressed.len() * 4);
    push_bytes(&mut meta, index.volume.uuid.as_bytes())?;
    push_bytes(&mut meta, index.volume.mount.as_os_str().as_encoded_bytes())?;
    meta.extend_from_slice(&(index.names.extensions.len() as u32).to_le_bytes());
    for ext in &index.names.extensions {
        push_bytes(&mut meta, ext)?;
    }
    meta.extend_from_slice(&(index.names.lower.len() as u64).to_le_bytes());
    meta.extend_from_slice(&(index.names.originals.len() as u64).to_le_bytes());
    meta.extend_from_slice(&(exc.len() as u32).to_le_bytes());
    for count in [
        index.c.logical.wide.len(),
        index.c.allocated.wide.len(),
        index.c.modified.wide.len(),
        index.c.created.wide.len(),
    ] {
        meta.extend_from_slice(&(count as u32).to_le_bytes());
    }
    meta.extend_from_slice(&(CHUNK_SIZE as u32).to_le_bytes());
    meta.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
    for block in &compressed {
        let len = u32::try_from(block.len()).map_err(io::Error::other)?;
        meta.extend_from_slice(&len.to_le_bytes());
    }

    let mut header = [0u8; 64];
    header[..8].copy_from_slice(MAGIC);
    header[8..12].copy_from_slice(&VERSION.to_le_bytes());
    header[16..24].copy_from_slice(&index.last_fsevent_id.to_le_bytes());
    header[24..28].copy_from_slice(&(index.slots() as u32).to_le_bytes());

    let mut hasher = blake3::Hasher::new();
    hasher.update(&header[..32]);
    hasher.update_rayon(&meta);
    for block in &compressed {
        hasher.update_rayon(block);
    }
    header[32..64].copy_from_slice(hasher.finalize().as_bytes());

    let mut writer = BufWriter::with_capacity(256 * 1024, file);
    writer.write_all(&header)?;
    writer.write_all(&meta)?;
    for block in &compressed {
        writer.write_all(block)?;
    }
    writer.flush()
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
        index.names.exceptions.insert_sorted(id, s);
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
