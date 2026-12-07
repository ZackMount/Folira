mod legacy;
mod v2;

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

const MAGIC: &[u8; 8] = b"AEFS0001";
const VERSION: u32 = 2;

#[must_use]
pub fn cache_path(home: &Path, uuid: &str) -> PathBuf {
    home.join("Library/Caches/Folira/snapshots")
        .join(format!("{uuid}.idx"))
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
        if let Err(error) = v2::encode(self, &file)
            .and_then(|()| file.sync_data())
            .and_then(|()| fs::rename(&tmp, path))
        {
            fs::remove_file(tmp)?;
            return Err(error.into());
        }
        Ok(())
    }

    /// # Errors
    /// Rejects unsupported, truncated, corrupt or mismatched snapshots.
    pub fn load(volume: Volume, path: &Path) -> Result<Self> {
        let mut file = fs::File::open(path)?;
        let remaining = file.metadata()?.len().checked_sub(64).ok_or(Corrupted)?;
        let mut header = [0; 64];
        file.read_exact(&mut header)?;
        if &header[..8] != MAGIC {
            return Err(Corrupted);
        }
        let version: u32 = bytemuck::pod_read_unaligned(&header[8..12]);
        if header[12..16] != [0; 4] || header[28..32] != [0; 4] {
            return Err(Corrupted);
        }
        match version {
            1 => legacy::load_v1(volume, file, &header, remaining),
            VERSION => v2::load(volume, file, &header, remaining),
            other => Err(SnapshotError::VersionMismatch(other)),
        }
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
        let (inodes, tree) = rayon::join(
            || {
                let mask = (F::TOMBSTONE | F::IS_DIR | F::MULTILINK).bits();
                let target = F::MULTILINK.bits();
                let linked = flags.iter().filter(|&&bits| bits & mask == target).count();
                let mut table = hashbrown::HashTable::with_capacity(linked);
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
                let dir_mask = (F::TOMBSTONE | F::IS_DIR).bits();
                let dir_target = F::IS_DIR.bits();
                let dir_count = flags
                    .iter()
                    .filter(|&&bits| bits & dir_mask == dir_target)
                    .count();
                dirs.reserve(dir_count);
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
                let mut i = 1;
                while i < n {
                    if flags[i] & F::TOMBSTONE.bits() != 0 {
                        i += 1;
                        continue;
                    }
                    let p = parents[i];
                    let dir = dirs.get_mut(&p).ok_or(Corrupted)?;
                    while i < n && parents[i] == p {
                        if flags[i] & F::TOMBSTONE.bits() == 0 {
                            next[i] = std::mem::replace(&mut dir.first, Id(i as u32));
                            dir.direct += 1;
                        }
                        i += 1;
                    }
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
