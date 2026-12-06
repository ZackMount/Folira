use super::{Dir, EntryId as Id, F, Span, Volume, VolumeIndex};
use bytemuck::Pod;
use std::os::unix::fs::OpenOptionsExt;
use std::{
    fs,
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("invalid snapshot structure or BLAKE3 digest")]
    Corrupted,
    #[error("unsupported snapshot version {0}")]
    VersionMismatch(u32),
    #[error("snapshot belongs to another volume or root")]
    WrongVolume,
    #[error(transparent)]
    Io(#[from] io::Error),
}
use SnapshotError::Corrupted;
type Result<T> = std::result::Result<T, SnapshotError>;
#[must_use]
pub fn cache_path(home: &Path, uuid: &str) -> PathBuf {
    home.join("Library/Caches/Folira/snapshots")
        .join(format!("{uuid}.idx"))
}
const SIZE_CHUNK: usize = 128 * 1024;
struct Encoder<'a> {
    file: BufWriter<&'a fs::File>,
    hash: blake3::Hasher,
}
impl Encoder<'_> {
    fn bytes(&mut self, b: &[u8]) -> io::Result<()> {
        self.hash.update_rayon(b);
        self.file.write_all(b)
    }
    fn word(&mut self, n: usize) -> io::Result<()> {
        self.bytes(&(n as u64).to_le_bytes())
    }
    fn column<T: Pod>(&mut self, data: &[T]) -> io::Result<()> {
        self.word(data.len())?;
        let bytes = bytemuck::cast_slice(data);
        self.bytes(bytes)?;
        self.bytes(&[0; 7][..bytes.len().wrapping_neg() % 8])
    }
    // AEFS0001 stores both sizes as u64. Use large contiguous hash/write
    // batches while keeping expansion independent of the volume size.
    fn sizes<const UNIT: u64>(
        &mut self,
        values: &super::Packed<UNIT>,
        buf: &mut [u64],
    ) -> io::Result<()> {
        self.word(values.compact.len())?;
        for (page, words) in values.compact.chunks(buf.len()).enumerate() {
            let start = page * buf.len();
            for (i, &value) in words.iter().enumerate() {
                buf[i] = if value == u32::MAX {
                    values.wide[&Id((start + i) as u32)]
                } else {
                    u64::from(value) * UNIT
                };
            }
            self.bytes(bytemuck::cast_slice(&buf[..words.len()]))?;
        }
        Ok(())
    }
    fn seconds(&mut self, t: &super::Packed<1>) -> io::Result<()> {
        self.column(&t.compact)?;
        self.word(t.wide.len())?;
        for (id, value) in &t.wide {
            self.word(id.i())?;
            self.bytes(&value.to_le_bytes())?;
        }
        Ok(())
    }
}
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
    fn sizes<const UNIT: u64>(&mut self, n: usize) -> Result<super::Packed<UNIT>> {
        if self.word()? != n || n as u64 > self.remaining / 8 {
            return Err(Corrupted);
        }
        let mut result = super::Packed::default();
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
    fn seconds(&mut self, n: usize) -> Result<super::Packed<1>> {
        let compact = self.fixed(n)?;
        let count = self.word()?;
        if compact.iter().filter(|&&x| x == u32::MAX).count() != count {
            return Err(Corrupted);
        }
        let mut wide = super::FxHashMap::default();
        for _ in 0..count {
            let id = self.id(n)?;
            let mut bytes = [0; 8];
            self.bytes(&mut bytes)?;
            if compact[id.i()] != u32::MAX || wide.insert(id, u64::from_le_bytes(bytes)).is_some() {
                return Err(Corrupted);
            }
        }
        Ok(super::Packed { compact, wide })
    }
}
impl VolumeIndex {
    /// # Errors
    /// Propagates write, sync and atomic replacement failures.
    pub fn save(&self, path: &Path) -> Result<()> {
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = path.with_added_extension(format!("{}.{}.tmp", std::process::id(), serial));
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        if let Err(error) = self
            .encode(&file)
            .and_then(|()| file.sync_data())
            .and_then(|()| fs::rename(&tmp, path))
        {
            fs::remove_file(tmp)?;
            return Err(error.into());
        }
        Ok(())
    }
    fn encode(&self, file: &fs::File) -> io::Result<()> {
        let mut out = Encoder {
            file: BufWriter::new(file),
            hash: blake3::Hasher::new(),
        };
        out.bytes(b"AEFS0001")?;
        out.word(1)?;
        out.bytes(&self.last_fsevent_id.to_le_bytes())?;
        out.word(self.slots())?;
        out.file.write_all(&[0; 32])?;
        // The specified fields total 68 bytes. The first aligned payload word
        // carries the extension count so the digest remains at header offset 32.
        out.word(self.names.extensions.len())?;
        out.column(self.volume.uuid.as_bytes())?;
        out.column(self.volume.mount.as_os_str().as_encoded_bytes())?;
        for ext in &self.names.extensions {
            out.column(ext)?;
        }
        out.column(&self.names.lower)?;
        out.column(&self.names.originals)?;
        out.word(self.names.exceptions.len())?;
        for (id, span) in self.names.exceptions.iter() {
            out.word(id.i())?;
            out.bytes(bytemuck::bytes_of(span))?;
        }
        let c = &self.c;
        out.column(&c.parent)?;
        out.column(&c.span)?;
        out.column(&c.flags)?;

        let mut chunk = vec![0u64; SIZE_CHUNK.min(self.slots())];
        out.sizes(&c.logical, &mut chunk)?;
        out.sizes(&c.allocated, &mut chunk)?;
        out.seconds(&c.modified)?;
        out.seconds(&c.created)?;
        out.column(&c.inode)?;
        out.file.seek(SeekFrom::Start(32))?;
        out.file.write_all(out.hash.finalize().as_bytes())?;
        out.file.flush()
    }
    /// # Errors
    /// Rejects unsupported, truncated, corrupt or mismatched snapshots.
    pub fn load(volume: Volume, path: &Path) -> Result<Self> {
        let mut file = fs::File::open(path)?;
        let remaining = file.metadata()?.len().checked_sub(64).ok_or(Corrupted)?;
        let mut header = [0; 64];
        file.read_exact(&mut header)?;
        if &header[..8] != b"AEFS0001" {
            return Err(Corrupted);
        }
        let version = bytemuck::pod_read_unaligned(&header[8..12]);
        if version != 1 {
            return Err(SnapshotError::VersionMismatch(version));
        }
        if header[12..16] != [0; 4] || header[28..32] != [0; 4] {
            return Err(Corrupted);
        }
        let mut input = Decoder {
            file: BufReader::new(file),
            remaining,
            hash: blake3::Hasher::new(),
        };
        input.hash.update(&header[..32]);
        let mut index = Self::blank(volume);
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
    fn restore_tree(&mut self) -> Result<()> {
        let n = self.slots();
        self.c.next.resize(n, Id::NONE);

        // Inode lookup and sibling links use disjoint output columns.
        let flags = &self.c.flags;
        let inode = &self.c.inode;
        let parents = &self.c.parent;
        let next = &mut self.c.next;
        let dirs = &mut self.dirs;
        let (inodes, tree) = rayon::join(
            || {
                let files = flags
                    .iter()
                    .filter(|&&bits| bits & (F::TOMBSTONE | F::IS_DIR).bits() == 0)
                    .count();
                let mut table = hashbrown::HashTable::with_capacity(files);
                let hash = |id: Id| super::hash_inode(inode[id.i()], flags[id.i()]);
                for (i, &bits) in flags.iter().enumerate() {
                    if bits & (F::TOMBSTONE | F::IS_DIR).bits() == 0 {
                        let id = Id(i as u32);
                        table.insert_unique(hash(id), id, |x| hash(*x));
                    }
                }
                table
            },
            || {
                for (i, &bits) in flags.iter().enumerate() {
                    let id = Id(i as u32);
                    let f = F::from_bits(bits).ok_or(Corrupted)?;
                    if f.contains(F::TOMBSTONE) {
                        self.free.push(id);
                        continue;
                    }
                    let span = self.c.span[i];
                    if span.range().end > self.names.lower.len()
                        || span.len == 0
                        || span.ext as usize >= self.names.stats.len()
                    {
                        return Err(Corrupted);
                    }
                    if f.contains(F::IS_DIR) {
                        dirs.insert(
                            id,
                            Dir {
                                revision: self.generation,
                                upper: [0; 2],
                                first: Id::NONE,
                                direct: 0,
                                lookup: None,
                                files: 0,
                                dirs: 0,
                            },
                        );
                    }
                }
                for i in 1..n {
                    if flags[i] & F::TOMBSTONE.bits() != 0 {
                        continue;
                    }
                    let dir = dirs.get_mut(&parents[i]).ok_or(Corrupted)?;
                    next[i] = std::mem::replace(&mut dir.first, Id(i as u32));
                    dir.direct += 1;
                }
                Ok::<_, SnapshotError>(())
            },
        );
        tree?;
        self.inodes = inodes;
        let wide: Vec<_> = self
            .dirs
            .iter()
            .filter_map(|(&id, d)| (d.direct >= super::LOOKUP_THRESHOLD).then_some(id))
            .collect();
        for id in wide {
            self.build_lookup(id);
        }
        if self.rollup_count() != self.count() {
            return Err(Corrupted);
        }

        Ok(())
    }
}
