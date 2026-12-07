use super::{Corrupted, Id, Result, SnapshotError, Span, Volume, VolumeIndex};
use bytemuck::Pod;
use std::{
    fs,
    io::{BufReader, Read},
};

const SIZE_CHUNK: usize = 128 * 1024;

struct Decoder {
    file: BufReader<fs::File>,
    remaining: u64,
    hash: blake3::Hasher,
}

impl Decoder {
    fn bytes(&mut self, b: &mut [u8]) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(b.len() as u64)
            .ok_or(Corrupted)?;
        self.file.read_exact(b)?;
        self.hash.update_rayon(b);
        Ok(())
    }
    fn word(&mut self) -> Result<usize> {
        let mut bytes = [0; 8];
        self.bytes(&mut bytes)?;
        Ok(u64::from_le_bytes(bytes) as usize)
    }
    fn id(&mut self, n: usize) -> Result<Id> {
        let i = self.word()?;
        if i >= n {
            return Err(Corrupted);
        }
        Ok(Id(i as u32))
    }
    fn column<T: Pod>(&mut self) -> Result<Vec<T>> {
        let len = self.word()?;
        let bytes = len.checked_mul(size_of::<T>()).ok_or(Corrupted)?;
        if bytes as u64 > self.remaining {
            return Err(Corrupted);
        }
        let mut out = vec![T::zeroed(); len];
        self.bytes(bytemuck::cast_slice_mut(&mut out))?;
        self.bytes(&mut [0; 7][..bytes.wrapping_neg() % 8])?;
        Ok(out)
    }
    fn fixed<T: Pod>(&mut self, n: usize) -> Result<Vec<T>> {
        let data = self.column()?;
        if data.len() != n {
            return Err(Corrupted);
        }
        Ok(data)
    }
    fn sizes<const UNIT: u64>(&mut self, n: usize) -> Result<crate::Packed<UNIT>> {
        if self.word()? != n || n as u64 > self.remaining / 8 {
            return Err(Corrupted);
        }
        let mut result = crate::Packed::default();
        result.compact.resize(n, 0);
        let mut chunk = vec![0u64; SIZE_CHUNK.min(n)];
        for start in (0..n).step_by(chunk.len()) {
            let len = chunk.len().min(n - start);
            self.bytes(bytemuck::cast_slice_mut(&mut chunk[..len]))?;
            for (i, &value) in chunk[..len].iter().enumerate() {
                result.set(Id((start + i) as u32), value);
            }
        }
        Ok(result)
    }
    fn seconds(&mut self, n: usize) -> Result<crate::Packed<1>> {
        let compact = self.fixed(n)?;
        let count = self.word()?;
        if compact.iter().filter(|&&x| x == u32::MAX).count() != count {
            return Err(Corrupted);
        }
        let mut wide = crate::FxHashMap::default();
        for _ in 0..count {
            let id = self.id(n)?;
            let mut bytes = [0; 8];
            self.bytes(&mut bytes)?;
            if compact[id.i()] != u32::MAX || wide.insert(id, u64::from_le_bytes(bytes)).is_some() {
                return Err(Corrupted);
            }
        }
        Ok(crate::Packed { compact, wide })
    }
}

pub(super) fn load_v1(
    volume: Volume,
    file: fs::File,
    header: &[u8; 64],
    remaining: u64,
) -> Result<VolumeIndex> {
    let mut input = Decoder {
        file: BufReader::new(file),
        remaining,
        hash: blake3::Hasher::new(),
    };
    input.hash.update(&header[..32]);
    let mut index = VolumeIndex::blank(volume);
    index.last_fsevent_id = bytemuck::pod_read_unaligned(&header[16..24]);
    let n = bytemuck::pod_read_unaligned::<u32>(&header[24..28]) as usize;
    let count = input.word()?;
    if n == 0 || !(1..=65536).contains(&count) {
        return Err(Corrupted);
    }
    if input.column::<u8>()? != index.volume.uuid.as_bytes()
        || input.column::<u8>()? != index.volume.mount.as_os_str().as_encoded_bytes()
    {
        return Err(SnapshotError::WrongVolume);
    }
    index.init_names()?;
    for i in 0..count {
        let key = input.column::<u8>()?;
        if usize::from(index.names.intern(&key)?) != i {
            return Err(Corrupted);
        }
    }
    index.names.lower = input.column()?;
    index.names.originals = input.column()?;
    for _ in 0..input.word()? {
        let id = input.id(n)?;
        let mut bytes = [0; 8];
        input.bytes(&mut bytes)?;
        let span: Span = bytemuck::pod_read_unaligned(&bytes);
        if span.len == 0
            || span.range().end > index.names.originals.len()
            || index.names.exceptions.insert(id, span).is_some()
        {
            return Err(Corrupted);
        }
    }
    let c = &mut index.c;
    c.parent = input.fixed(n)?;
    c.span = input.fixed(n)?;
    c.flags = input.fixed(n)?;
    c.logical = input.sizes(n)?;
    c.allocated = input.sizes(n)?;
    c.modified = input.seconds(n)?;
    c.created = input.seconds(n)?;
    c.inode = input.fixed(n)?;
    if input.remaining != 0
        || input.hash.finalize().as_bytes() != &header[32..]
        || !index.live(Id::ROOT)
        || !index.is_dir(Id::ROOT)
        || index.parent(Id::ROOT) != Id::NONE
    {
        return Err(Corrupted);
    }
    index.restore_tree()?;
    index.recount_names()?;
    index.trim();
    Ok(index)
}
