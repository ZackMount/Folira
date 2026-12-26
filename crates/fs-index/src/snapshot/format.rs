//! Compact parallel chunked `AEFS0004` snapshot container.
//!
//! Eliminates redundant on-disk columns (`names.lower`, `names.originals`/`exceptions` duplicates,
//! `span.offset`, `span.ext`, directory rollup sizes, and dead tombstone bytes), applies APFS
//! correlation predictors (`allocated` 4 KiB block residual and `created - modified` delta) plus
//! `ZigZag` Delta + Byte-Shuffle transforms before parallel 1 MiB `zstd` compression.
//!
//! Version 4 (`AEFS0004`) supersedes v0.1.7's `AEFS0003` because v0.1.7 stored unknown birthtimes
//! as `modified` and wrote non-NFC folded names/extensions; rejecting `AEFS0003` with
//! `SnapshotError::VersionMismatch(3)` guarantees a clean one-time automatic rescan with zero
//! stale metadata while preserving all user settings.

use super::{
    Corrupted, Id, Result, SnapshotError, Volume, VolumeIndex,
    codec::{
        Cursor, DecodeJob, EncodeJob, decode_job, encode_job, predict_allocated, rebuild_names,
        unpack_wide,
    },
};
use crate::{F, FxHashMap};
use bytemuck::cast_slice;
use memmap2::MmapMut;
use rayon::prelude::*;
use std::{
    fs,
    io::{self, BufWriter, Read, Write},
};

pub(super) const MAGIC: &[u8; 8] = b"AEFS0004";
pub(super) const VERSION: u32 = 4;
pub(super) const LEGACY_MAGICS: &[&[u8; 8]] = &[b"AEFS0001", b"AEFS0002", b"AEFS0003"];

const CHUNK_SIZE: usize = 1024 * 1024;
const MIN_CHUNK_SIZE: usize = 64 * 1024;
const MAX_CHUNK_SIZE: usize = 4 * 1024 * 1024;
const ZSTD_LEVEL: i32 = 4;
const WIDE_RECORD_BYTES: usize = 12;

struct Meta {
    raw_names_len: usize,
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
        let u16_blocks = n.div_ceil(c / 2);
        let u32_blocks = n.div_ceil(c / 4);
        let u64_blocks = n.div_ceil(c / 8);
        let mut total = 0usize;
        for count in [
            self.raw_names_len.div_ceil(c),
            u16_blocks,
            u32_blocks,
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

fn pack_wides(out: &mut Vec<u8>, wide: &FxHashMap<Id, u64>, flags: &[u16], skip_mask: u16) -> u32 {
    let mut entries: Vec<(u32, u64)> = wide
        .iter()
        .filter(|&(&id, _)| flags[id.i()] & skip_mask == 0)
        .map(|(&id, &val)| (id.0, val))
        .collect();
    entries.sort_unstable_by_key(|&(id, _)| id);
    let count = entries.len() as u32;
    for (id, val) in entries {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&val.to_le_bytes());
    }
    count
}

struct NameLayout {
    lengths: Vec<u16>,
    starts: Vec<(usize, usize)>,
    bytes: usize,
}

fn name_layout(index: &VolumeIndex) -> io::Result<NameLayout> {
    let mut lengths = vec![0; index.slots()];
    let mut starts = Vec::new();
    let mut bytes = 0;
    // AEFS0004 cuts the concatenated original names at byte boundaries, even
    // inside a multibyte character. Store a slot and offset per block instead
    // of materializing a second volume-sized arena at every checkpoint.
    for id in index.ids() {
        let len = index.name(id).len();
        lengths[id.i()] = u16::try_from(len).map_err(io::Error::other)?;
        let boundary = starts.len() * CHUNK_SIZE;
        if bytes + len > boundary {
            starts.push((id.i(), boundary - bytes));
        }
        bytes += len;
    }
    Ok(NameLayout {
        lengths,
        starts,
        bytes,
    })
}

fn collect_encode_jobs<'a>(
    index: &'a VolumeIndex,
    names: &'a NameLayout,
    wide_buf: &'a [u8],
) -> Vec<EncodeJob<'a>> {
    let c = &index.c;
    let flags = &c.flags;
    let u32_step = CHUNK_SIZE / 4;
    let u64_step = CHUNK_SIZE / 8;
    let mut jobs = Vec::new();
    for (chunk, &(first, skip)) in names.starts.iter().enumerate() {
        jobs.push(EncodeJob::Names {
            index,
            first,
            skip,
            size: (names.bytes - chunk * CHUNK_SIZE).min(CHUNK_SIZE),
        });
    }
    jobs.extend(
        names
            .lengths
            .chunks(CHUNK_SIZE / 2)
            .map(EncodeJob::ShuffledU16),
    );
    jobs.extend(
        cast_slice::<Id, u32>(&c.parent)
            .chunks(u32_step)
            .zip(flags.chunks(u32_step))
            .map(|(p, f)| EncodeJob::DeltaU32(p, f)),
    );
    jobs.extend(flags.chunks(CHUNK_SIZE / 2).map(EncodeJob::ShuffledU16));
    jobs.extend(
        c.logical
            .compact
            .chunks(u32_step)
            .zip(flags.chunks(u32_step))
            .map(|(l, f)| EncodeJob::LogicalU32(l, f)),
    );
    jobs.extend(
        c.allocated
            .compact
            .chunks(u32_step)
            .zip(c.logical.compact.chunks(u32_step))
            .zip(flags.chunks(u32_step))
            .map(|((a, l), f)| EncodeJob::AllocResidualU32(a, l, f)),
    );
    jobs.extend(
        c.modified
            .compact
            .chunks(u32_step)
            .zip(flags.chunks(u32_step))
            .map(|(m, f)| EncodeJob::DeltaU32(m, f)),
    );
    jobs.extend(
        c.created
            .compact
            .chunks(u32_step)
            .zip(c.modified.compact.chunks(u32_step))
            .zip(flags.chunks(u32_step))
            .map(|((cr, m), f)| EncodeJob::CreatedDiffU32(cr, m, f)),
    );
    jobs.extend(
        c.inode
            .chunks(u64_step)
            .zip(flags.chunks(u64_step))
            .map(|(ino, f)| EncodeJob::DeltaU64(ino, f)),
    );
    jobs.extend(wide_buf.chunks(CHUNK_SIZE).map(EncodeJob::Raw));
    jobs
}

pub(super) fn encode(index: &VolumeIndex, file: &fs::File, context: &[u8]) -> io::Result<()> {
    let context_len = u32::try_from(context.len()).map_err(io::Error::other)?;
    let names = name_layout(index)?;
    let flags = &index.c.flags;
    let dir_or_tomb = F::IS_DIR.bits() | F::TOMBSTONE.bits();
    let tomb = F::TOMBSTONE.bits();
    let mut wide_buf = Vec::new();
    let wide_counts = [
        pack_wides(&mut wide_buf, &index.c.logical.wide, flags, dir_or_tomb),
        pack_wides(&mut wide_buf, &index.c.allocated.wide, flags, dir_or_tomb),
        pack_wides(&mut wide_buf, &index.c.modified.wide, flags, tomb),
        pack_wides(&mut wide_buf, &index.c.created.wide, flags, tomb),
    ];

    let jobs = collect_encode_jobs(index, &names, &wide_buf);
    let compressed: Vec<Box<[u8]>> = jobs
        .par_iter()
        .with_min_len(4)
        .map_init(
            || {
                (
                    zstd::bulk::Compressor::new(ZSTD_LEVEL),
                    Vec::with_capacity(CHUNK_SIZE),
                    Vec::with_capacity(zstd::zstd_safe::compress_bound(CHUNK_SIZE)),
                )
            },
            |(comp, scratch, encoded), job| {
                let comp = comp
                    .as_mut()
                    .map_err(|e| io::Error::new(e.kind(), e.to_string()))?;
                encode_job(job, comp, scratch, encoded)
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
    meta.extend_from_slice(&(names.bytes as u64).to_le_bytes());
    for count in wide_counts {
        meta.extend_from_slice(&count.to_le_bytes());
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
    // This reserved word was zero in plain AEFS0004. Older readers reject
    // nonzero values instead of silently accepting a partial scan as complete.
    header[28..32].copy_from_slice(&context_len.to_le_bytes());

    let mut hasher = blake3::Hasher::new();
    hasher.update(&header[..32]);
    hasher.update(context);
    hasher.update_rayon(&meta);
    for block in &compressed {
        hasher.update_rayon(block);
    }
    header[32..64].copy_from_slice(hasher.finalize().as_bytes());

    let mut writer = BufWriter::with_capacity(256 * 1024, file);
    writer.write_all(&header)?;
    writer.write_all(context)?;
    writer.write_all(&meta)?;
    for block in &compressed {
        writer.write_all(block)?;
    }
    writer.flush()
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
    // Old indexes can retain up to 65,536 historical keys even for a
    // single file. Beyond that point each new slot requires a distinct file.
    if ext_count == 0 || ext_count > n.max(65_536) || ext_count > cursor.data.len() / 4 {
        return Err(Corrupted);
    }
    index.init_names()?;
    for i in 0..ext_count {
        let key = cursor.bytes()?;
        if key.len() > usize::from(u16::MAX)
            || !key.is_ascii() && crate::fold(key).as_slice() != key
        {
            return Err(Corrupted);
        }
        if index.names.intern(key)? as usize != i {
            return Err(Corrupted);
        }
    }
    let raw_names_len = usize::try_from(cursor.u64()?).map_err(|_| Corrupted)?;
    if u32::try_from(raw_names_len).is_err() {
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
        raw_names_len,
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

fn decode_columns(
    index: &mut VolumeIndex,
    meta: &Meta,
    slices: &[&[u8]],
    n: usize,
) -> Result<(Vec<u8>, Vec<u16>)> {
    let chunk = meta.chunk_size;
    let mut raw_names = vec![0u8; meta.raw_names_len];
    let mut name_lens = vec![0u16; n];
    let total_wides: usize = meta.wide_counts.iter().sum();
    let mut wide_buf = vec![0u8; total_wides * WIDE_RECORD_BYTES];

    let mut parent = vec![0u32; n];
    let mut flags = vec![0u16; n];
    let mut logical_c = vec![0u32; n];
    let mut alloc_res = vec![0u32; n];
    let mut modified_c = vec![0u32; n];
    let mut created_diff = vec![0u32; n];
    let mut inode = vec![0u64; n];

    let mut jobs = Vec::with_capacity(slices.len());
    let mut si = slices.iter().copied();
    let mut next = || si.next().expect("validated block count");
    for dst in raw_names.chunks_mut(chunk) {
        jobs.push(DecodeJob::Raw(next(), dst));
    }
    for dst in name_lens.chunks_mut(chunk / 2) {
        jobs.push(DecodeJob::ShuffledU16(next(), dst));
    }
    for dst in parent.chunks_mut(chunk / 4) {
        jobs.push(DecodeJob::DeltaU32(next(), dst));
    }
    for dst in flags.chunks_mut(chunk / 2) {
        jobs.push(DecodeJob::ShuffledU16(next(), dst));
    }
    for dst in logical_c.chunks_mut(chunk / 4) {
        jobs.push(DecodeJob::ShuffledU32(next(), dst));
    }
    for dst in alloc_res.chunks_mut(chunk / 4) {
        jobs.push(DecodeJob::ZigZagU32(next(), dst));
    }
    for dst in modified_c.chunks_mut(chunk / 4) {
        jobs.push(DecodeJob::DeltaU32(next(), dst));
    }
    for dst in created_diff.chunks_mut(chunk / 4) {
        jobs.push(DecodeJob::ZigZagU32(next(), dst));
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

    let tomb = F::TOMBSTONE.bits();
    for i in 0..n {
        let f = flags[i];
        if f & tomb != 0 {
            parent[i] = Id::NONE.0;
            logical_c[i] = 0;
            alloc_res[i] = 0;
            modified_c[i] = 0;
            created_diff[i] = 0;
            inode[i] = 0;
        } else {
            alloc_res[i] = alloc_res[i].wrapping_add(predict_allocated(logical_c[i], f));
            created_diff[i] = modified_c[i].wrapping_add(created_diff[i]);
        }
    }

    let mut wide_cursor = Cursor { data: &wide_buf };
    index.c.parent = parent.into_iter().map(Id).collect();
    index.c.flags = flags;
    index.c.logical = unpack_wide(logical_c, meta.wide_counts[0], &mut wide_cursor)?;
    index.c.allocated = unpack_wide(alloc_res, meta.wide_counts[1], &mut wide_cursor)?;
    index.c.modified = unpack_wide(modified_c, meta.wide_counts[2], &mut wide_cursor)?;
    index.c.created = unpack_wide(created_diff, meta.wide_counts[3], &mut wide_cursor)?;
    index.c.inode = inode;
    Ok((raw_names, name_lens))
}

pub(super) fn load(
    volume: Volume,
    mut file: fs::File,
    header: &[u8; 64],
    remaining: u64,
) -> Result<(VolumeIndex, Vec<u8>)> {
    let payload_len = usize::try_from(remaining).map_err(|_| Corrupted)?;
    // Read into private pages so truncation stays a regular I/O error, and
    // the decode scratch is released to the OS when the workers finish.
    let mut payload = MmapMut::map_anon(payload_len)?;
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
    let context_len = bytemuck::pod_read_unaligned::<u32>(&header[28..32]) as usize;
    let context = cursor.take(context_len)?;
    let (meta, slices) = parse_meta(&mut cursor, &mut index, n)?;
    let (raw_names, name_lens) = decode_columns(&mut index, &meta, &slices, n)?;
    let context = context.to_vec();
    drop(payload);

    if !index.live(Id::ROOT) || !index.is_dir(Id::ROOT) || index.parent(Id::ROOT) != Id::NONE {
        return Err(Corrupted);
    }
    rebuild_names(&mut index, raw_names, &name_lens)?;
    drop(name_lens);
    index.restore_tree()?;
    // Decoding already packs live names and sizes the columns. Trimming a
    // slightly shorter NFC arena prevents reuse of the raw buffer on reload.
    Ok((index, context))
}
