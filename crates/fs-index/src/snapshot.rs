mod codec;
mod format;

use super::{Dir, EntryId as Id, F, Span, Volume, VolumeIndex};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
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

pub struct SnapshotFile {
    file: fs::File,
    temporary: PathBuf,
    target: PathBuf,
}

impl SnapshotFile {
    /// Match a specific snapshot and the sibling used by its atomic rename.
    #[must_use]
    pub fn matches_path(target: &Path, path: &Path) -> bool {
        if target == path {
            return true;
        }
        if target.parent() != path.parent() {
            return false;
        }
        let Some(suffix) = target
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|base| {
                path.file_name()?
                    .to_str()?
                    .strip_prefix(base)?
                    .strip_prefix('.')
            })
        else {
            return false;
        };
        let mut parts = suffix.split('.');
        parts.next().is_some_and(|s| s.parse::<u32>().is_ok())
            && parts.next().is_some_and(|s| s.parse::<u64>().is_ok())
            && parts.next() == Some("tmp")
            && parts.next().is_none()
    }

    /// # Errors
    /// Reports failure to create a private temporary snapshot beside the target.
    pub fn create(path: &Path) -> Result<Self> {
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temporary = path.with_added_extension(format!("{}.{}.tmp", std::process::id(), serial));
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        Ok(Self {
            file,
            temporary,
            target: path.to_owned(),
        })
    }

    /// # Errors
    /// Reports durability or atomic replacement failure.
    pub fn commit(self) -> Result<()> {
        self.file.sync_data()?;
        fs::rename(&self.temporary, &self.target)?;
        Ok(())
    }
}

impl Drop for SnapshotFile {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_file(&self.temporary)
            && e.kind() != io::ErrorKind::NotFound
        {
            eprintln!("snapshot temporary file {}: {e}", self.temporary.display());
        }
    }
}

impl VolumeIndex {
    /// # Errors
    /// Propagates write, sync and atomic replacement failures.
    pub fn save(&self, path: &Path) -> Result<()> {
        let snapshot = SnapshotFile::create(path)?;
        self.encode_snapshot(&snapshot)?;
        snapshot.commit()
    }

    /// # Errors
    /// Propagates encoding and write failures. Durability is a separate phase.
    pub fn encode_snapshot(&self, snapshot: &SnapshotFile) -> Result<()> {
        self.encode_snapshot_with_context(snapshot, &[])
    }

    /// Bind scan context to the same checksum and atomic rename as the index.
    /// # Errors
    /// Reports oversized context, encoding and write failures.
    pub fn encode_snapshot_with_context(
        &self,
        snapshot: &SnapshotFile,
        context: &[u8],
    ) -> Result<()> {
        format::encode(self, &snapshot.file, context)?;
        Ok(())
    }

    /// # Errors
    /// Rejects unsupported, truncated, corrupt or mismatched snapshots.
    pub fn load(volume: Volume, path: &Path) -> Result<Self> {
        Self::load_with_context(volume, path).map(|(index, _)| index)
    }

    /// Older snapshots have empty context.
    /// # Errors
    /// Rejects unsupported, truncated, corrupt or mismatched snapshots.
    pub fn load_with_context(volume: Volume, path: &Path) -> Result<(Self, Vec<u8>)> {
        let mut file = fs::File::open(path)?;
        let remaining = file.metadata()?.len().checked_sub(64).ok_or(Corrupted)?;
        let mut header = [0; 64];
        file.read_exact(&mut header)?;
        let version: u32 = bytemuck::pod_read_unaligned(&header[8..12]);
        if header[12..16] != [0; 4] {
            return Err(Corrupted);
        }
        let magic = &header[..8];
        if magic != format::MAGIC {
            if format::LEGACY_MAGICS.iter().any(|m| m.as_slice() == magic) {
                return Err(SnapshotError::VersionMismatch(version));
            }
            return Err(Corrupted);
        }
        if version != format::VERSION {
            return Err(SnapshotError::VersionMismatch(version));
        }
        format::load(volume, file, &header, remaining)
    }

    pub(super) fn restore_tree(&mut self) -> Result<()> {
        let n = self.slots();
        self.c.next.resize(n, Id::NONE);

        // Inode lookup and sibling links use disjoint output columns.
        let flags = &self.c.flags;
        let inode = &self.c.inode;
        let parents = &self.c.parent;
        let next = &mut self.c.next;
        let dirs = &mut self.dirs;
        dirs.reserve(
            n,
            flags.iter().filter(|&&f| f & F::IS_DIR.bits() != 0).count(),
        );
        let (inodes, tree) = rayon::join(
            || {
                let mask = (F::TOMBSTONE | F::IS_DIR | F::MULTILINK).bits();
                let target = F::MULTILINK.bits();
                let files = flags.iter().filter(|&&bits| bits & mask == target).count();
                let mut table = hashbrown::HashTable::with_capacity(files);
                let hash = |id: Id| super::hash_inode(inode[id.i()], flags[id.i()]);
                for (i, &bits) in flags.iter().enumerate() {
                    if bits & mask == target {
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
                                bounds: super::directories::Bounds::EMPTY,
                                first: Id::NONE,
                                direct: 0,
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
                    let dir = dirs.get_mut(parents[i]).ok_or(Corrupted)?;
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
            .filter_map(|(id, d)| (d.direct >= super::LOOKUP_THRESHOLD).then_some(id))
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
