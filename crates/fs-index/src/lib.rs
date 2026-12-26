#![forbid(unsafe_code)]
use bytemuck::{Pod, Zeroable};
use std::{collections::HashMap, path::PathBuf};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VolumeId(pub u16);
/// Sentinel creation timestamp indicating that the underlying filesystem did not report
/// a valid birthtime (never disguised as `1970-01-01`).
pub const CREATED_UNKNOWN: i64 = i64::MIN;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Pod, Zeroable)]
#[repr(transparent)]
pub struct EntryId(pub u32);
impl EntryId {
    pub const NONE: Self = Self(u32::MAX);
    pub const ROOT: Self = Self(0);
    fn i(self) -> usize {
        self.0 as usize
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlobalEntryId {
    pub volume: VolumeId,
    pub entry: EntryId,
}
pub type IndexStore = HashMap<VolumeId, VolumeIndex>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub id: VolumeId,
    pub mount: PathBuf,
    pub uuid: String,
    pub name: String,
}
mod directories;
mod fold;
mod names;
mod rollup;
pub mod snapshot;
pub mod sort;
mod subtree;
mod trash;
use directories::Directories;
pub use fold::{fold, fold_into, nfc, nfc_into};
use hashbrown::HashTable;
pub use names::NameCompaction;
use names::{Names, Span};
use rustc_hash::{FxBuildHasher, FxHashMap};
use sort::SortedViews;
use std::hash::BuildHasher;
pub use subtree::DirectoryMask;
bitflags::bitflags! {
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct EntryFlags:u16{
const IS_DIR=1;const IS_SYMLINK=2;const IS_HIDDEN=4;const IS_DATALESS=8;
const IS_HARDLINK_DUP=16;const IS_PACKAGE=32;const TOMBSTONE=64;
const DATA_DEVICE=128;const MULTILINK=256;const TRASHED=512;
}}
use EntryFlags as F;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    pub inode: u64,
    pub logical: u64,
    pub allocated: u64,
    pub modified: i64,
    pub created: i64,
    pub flags: F,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub logical: u64,
    pub allocated: u64,
    pub files: u32,
    pub dirs: u32,
}
// A wide directory hashes each name to its predecessor. The linked list
// supplies the entry ID, saving one u32 per bucket without linear unlinking.
fn successor(next: &[EntryId], first: EntryId, previous: EntryId) -> EntryId {
    if previous == EntryId::NONE {
        first
    } else {
        next[previous.i()]
    }
}
const LOOKUP_THRESHOLD: u32 = 128;
struct Dir {
    revision: u64,
    bounds: directories::Bounds,
    direct: u32,
    first: EntryId,
    files: u32,
    dirs: u32,
}
#[derive(Default)]
struct Columns {
    parent: Vec<EntryId>,
    next: Vec<EntryId>,

    span: Vec<Span>,
    flags: Vec<u16>,
    logical: Packed<1>,
    allocated: Packed<512>,
    modified: Packed<1>,
    created: Packed<1>,
    inode: Vec<u64>,
}
pub struct VolumeIndex {
    pub volume: Volume,
    pub last_fsevent_id: u64,
    generation: u64,
    trash_epoch: u64,
    edits: u64,
    identity: u64,
    c: Columns,
    names: Names,
    dirs: Directories,
    wide_dirs: FxHashMap<EntryId, HashTable<EntryId>>,
    free: Vec<EntryId>,
    removed: Option<Vec<EntryId>>,
    reused: std::collections::VecDeque<EntryId>,
    reuse_epoch: u64,
    inodes: HashTable<EntryId>,

    views: SortedViews,
    batch: Option<rollup::Batch>,
    changes: sort::Changes,
}
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(1);
impl VolumeIndex {
    fn blank(volume: Volume) -> Self {
        Self {
            volume,
            last_fsevent_id: 0,
            generation: 0,
            trash_epoch: 0,
            edits: 0,
            identity: NEXT.fetch_add(1, Ordering::Relaxed),
            c: Columns::default(),
            names: Names::default(),
            dirs: Directories::default(),
            wide_dirs: FxHashMap::default(),
            free: Vec::new(),
            removed: None,
            reused: std::collections::VecDeque::new(),
            reuse_epoch: 0,
            inodes: HashTable::new(),

            views: SortedViews::default(),
            batch: None,
            changes: sort::Changes::default(),
        }
    }
    /// # Errors
    /// Returns an error if the mount name cannot be encoded.
    pub fn new(volume: Volume, mut root: Metadata) -> std::io::Result<Self> {
        let mut v = Self::blank(volume);
        v.init_names()?;
        root.flags |= F::IS_DIR;
        let name = v
            .volume
            .mount
            .file_name()
            .map_or(&b"/"[..], std::ffi::OsStr::as_encoded_bytes)
            .to_vec();
        v.insert_inner(EntryId::NONE, &name, root, false)?;
        Ok(v)
    }
    #[must_use]
    pub fn revision(&self) -> (u64, u64) {
        (self.identity, self.generation)
    }
    /// Published views can outlive a slot, including a remove/insert in one journal slice.
    /// Only the live coordinator needs to collect these identities.
    pub fn track_removals(&mut self) {
        self.removed = Some(Vec::new());
    }

    pub fn take_removals(&mut self) -> Vec<EntryId> {
        self.removed.as_mut().map_or_else(Vec::new, std::mem::take)
    }
    /// Monotonic counter incremented when in-place `TRASHED` flags change without altering
    /// tree structure, entry sizes, or Treemap block layout.
    #[must_use]
    pub fn trash_epoch(&self) -> u64 {
        self.trash_epoch
    }
    #[must_use]
    pub fn is_trashed(&self, id: EntryId) -> bool {
        self.flags(id).contains(F::TRASHED)
    }
    /// Toggle `EntryFlags::TRASHED` across `root` and all live descendants in place without
    /// modifying entry sizes, ancestor rollups, sort views, or `generation`.
    pub fn set_trashed_subtree(&mut self, root: EntryId, trashed: bool) -> usize {
        if (root.0 as usize) >= self.slots() || !self.live(root) {
            return 0;
        }
        let bit = F::TRASHED.bits();
        let mut stack = vec![root];
        let mut changed = 0usize;
        while let Some(id) = stack.pop() {
            let slot = &mut self.c.flags[id.i()];
            let had = *slot & bit != 0;
            if had != trashed {
                if trashed {
                    *slot |= bit;
                } else {
                    *slot &= !bit;
                }
                changed += 1;
            }
            if self.is_dir(id) {
                for child in self.children(id) {
                    if self.live(child) {
                        stack.push(child);
                    }
                }
            }
        }
        if changed > 0 {
            self.trash_epoch = self.trash_epoch.wrapping_add(1);
        }
        changed
    }
    /// Clear `EntryFlags::TRASHED` on a single entry (e.g. when restoring a child inside a
    /// trashed directory recreates live ancestor directories).
    pub fn set_trashed_single(&mut self, id: EntryId, trashed: bool) -> bool {
        if (id.0 as usize) >= self.slots() || !self.live(id) {
            return false;
        }
        let bit = F::TRASHED.bits();
        let slot = &mut self.c.flags[id.i()];
        let had = *slot & bit != 0;
        if had == trashed {
            return false;
        }
        if trashed {
            *slot |= bit;
        } else {
            *slot &= !bit;
        }
        self.trash_epoch = self.trash_epoch.wrapping_add(1);
        true
    }
    /// Return all top-level live entries currently marked `TRASHED` (whose parent is not marked).
    #[must_use]
    pub fn trashed_roots(&self) -> Vec<EntryId> {
        let bit = F::TRASHED.bits();
        let tomb = F::TOMBSTONE.bits();
        let mut out = Vec::new();
        for (i, &flags) in self.c.flags.iter().enumerate() {
            if flags & bit == 0 || flags & tomb != 0 {
                continue;
            }
            let id = EntryId(i as u32);
            let parent = self.parent(id);
            if parent == EntryId::NONE || self.c.flags[parent.i()] & bit == 0 {
                out.push(id);
            }
        }
        out
    }
    #[must_use]
    pub fn reuse_epoch(&self) -> u64 {
        self.reuse_epoch
    }
    /// A consumer older than the bounded journal must discard its slot mask.
    pub fn reused_since(&self, epoch: u64) -> Option<impl Iterator<Item = EntryId> + '_> {
        let n = self.reuse_epoch.checked_sub(epoch)? as usize;
        Some(
            self.reused
                .iter()
                .skip(self.reused.len().checked_sub(n)?)
                .copied(),
        )
    }
    #[must_use]
    pub fn slots(&self) -> usize {
        self.c.flags.len()
    }
    #[must_use]
    pub fn count(&self) -> usize {
        self.slots() - self.free.len()
    }
    #[inline]
    #[must_use]
    pub fn parent(&self, id: EntryId) -> EntryId {
        self.c.parent[id.i()]
    }
    #[inline]
    #[must_use]
    pub fn flags(&self, id: EntryId) -> F {
        F::from_bits_retain(self.c.flags[id.i()])
    }
    #[inline]
    #[must_use]
    pub fn live(&self, id: EntryId) -> bool {
        !self.flags(id).contains(F::TOMBSTONE)
    }
    #[inline]
    #[must_use]
    pub fn is_dir(&self, id: EntryId) -> bool {
        self.flags(id).contains(F::IS_DIR)
    }
    #[inline]
    #[must_use]
    pub fn logical(&self, id: EntryId) -> u64 {
        self.c.logical.get(id)
    }
    #[inline]
    #[must_use]
    pub fn allocated(&self, id: EntryId) -> u64 {
        self.c.allocated.get(id)
    }
    #[inline]
    #[must_use]
    pub fn modified(&self, id: EntryId) -> i64 {
        self.c.modified.get(id).cast_signed()
    }
    /// Raw stored creation timestamp, which may equal [`CREATED_UNKNOWN`].
    #[inline]
    #[must_use]
    pub fn created_raw(&self, id: EntryId) -> i64 {
        self.c.created.get(id).cast_signed()
    }
    /// Known creation timestamp (Unix seconds), or `None` when [`CREATED_UNKNOWN`].
    #[inline]
    #[must_use]
    pub fn created(&self, id: EntryId) -> Option<i64> {
        let raw = self.created_raw(id);
        (raw != CREATED_UNKNOWN).then_some(raw)
    }
    #[must_use]
    pub fn metadata(&self, id: EntryId) -> Metadata {
        Metadata {
            inode: self.c.inode[id.i()],
            logical: self.logical(id),
            allocated: self.allocated(id),
            modified: self.modified(id),
            created: self.c.created.get(id).cast_signed(),
            flags: self.flags(id),
        }
    }
    #[must_use]
    pub fn totals(&self, id: EntryId) -> Totals {
        let (files, dirs) = self.dirs.get(id).map_or((0, 0), |d| (d.files, d.dirs));
        Totals {
            logical: self.logical(id),
            allocated: self.allocated(id),
            files,
            dirs,
        }
    }
    /// Monotone bounds may stay high after deletion, which only reduces pruning.
    #[must_use]
    pub fn child_bounds(&self, id: EntryId) -> [u64; 2] {
        self.dirs[&id].bounds.upper
    }
    #[must_use]
    pub fn directory_revision(&self, id: EntryId) -> u64 {
        self.dirs[&id].revision
    }
    #[must_use]
    pub fn next_sibling(&self, id: EntryId) -> Option<EntryId> {
        let next = self.c.next[id.i()];
        (next != EntryId::NONE).then_some(next)
    }
    #[must_use]
    pub fn child_count(&self, id: EntryId) -> u32 {
        self.dirs[&id].direct
    }
    pub fn children(&self, id: EntryId) -> impl Iterator<Item = EntryId> + '_ {
        std::iter::successors(self.dirs.get(id).map(|d| d.first), |n| {
            (*n != EntryId::NONE).then(|| self.c.next[n.i()])
        })
        .take_while(|n| *n != EntryId::NONE)
    }
    #[must_use]
    pub fn child(&self, parent: EntryId, name: &[u8]) -> Option<EntryId> {
        let dir = self.dirs.get(parent)?;
        if let Some(table) = self.wide_dirs.get(&parent) {
            let entry = |prev| successor(&self.c.next, dir.first, prev);
            return table
                .find(FxBuildHasher.hash_one(name), |&prev| {
                    self.name(entry(prev)) == name
                })
                .map(|&prev| entry(prev));
        }
        self.children(parent).find(|&n| self.name(n) == name)
    }
    fn name_hash(&self, n: EntryId) -> u64 {
        FxBuildHasher.hash_one(self.name(n))
    }
    fn register_name(&mut self, n: EntryId) {
        // A bounded sibling walk avoids a second full-volume hash table.
        // Promote wide directories once and drop their table with the subtree.
        let parent = self.parent(n);
        let dir = self.dirs.get_mut(parent).expect("parent directory");
        dir.direct += 1;
        let names = &self.names;
        let spans = &self.c.span;
        let hash = |id: EntryId| FxBuildHasher.hash_one(names.original(id, spans[id.i()]));
        if let Some(table) = self.wide_dirs.get_mut(&parent) {
            let next = self.c.next[n.i()];
            if next != EntryId::NONE {
                table
                    .find_mut(hash(next), |&prev| prev == EntryId::NONE)
                    .expect("previous head")
                    .clone_from(&n);
            }
            table.insert_unique(hash(n), EntryId::NONE, |&prev| {
                hash(successor(&self.c.next, n, prev))
            });
        } else if dir.direct == LOOKUP_THRESHOLD {
            self.build_lookup(parent);
        }
    }
    fn build_lookup(&mut self, parent: EntryId) {
        let mut table = HashTable::with_capacity(self.dirs[&parent].direct as usize);
        let mut previous = EntryId::NONE;
        for id in self.children(parent) {
            let first = self.dirs[&parent].first;
            table.insert_unique(self.name_hash(id), previous, |&prev| {
                self.name_hash(successor(&self.c.next, first, prev))
            });
            previous = id;
        }
        self.wide_dirs.insert(parent, table);
    }
    fn detach(&mut self, n: EntryId, hash: u64) {
        let parent = self.parent(n);
        let next = self.c.next[n.i()];
        let dir = self.dirs.get_mut(parent).expect("parent directory");
        dir.direct -= 1;
        let previous = if let Some(table) = self.wide_dirs.get_mut(&parent) {
            let (link, _vacant) = table
                .find_entry(hash, |&prev| successor(&self.c.next, dir.first, prev) == n)
                .expect("registered component")
                .remove();
            if next != EntryId::NONE {
                let key = FxBuildHasher.hash_one(self.names.original(next, self.c.span[next.i()]));
                table
                    .find_mut(key, |&prev| prev == n)
                    .expect("next sibling")
                    .clone_from(&link);
            }
            link
        } else if dir.first == n {
            EntryId::NONE
        } else {
            let mut previous = dir.first;
            while self.c.next[previous.i()] != n {
                previous = self.c.next[previous.i()];
            }
            previous
        };
        if previous == EntryId::NONE {
            dir.first = next;
        } else {
            self.c.next[previous.i()] = next;
        }
    }
    pub fn ids(&self) -> impl Iterator<Item = EntryId> + '_ {
        (0..self.slots() as u32)
            .map(EntryId)
            .filter(|&n| self.live(n))
    }
    /// Slow path for rebinding a saved location after a move or rebuild.
    pub fn by_inode(&self, inode: u64) -> impl Iterator<Item = EntryId> + '_ {
        self.c.inode.iter().enumerate().filter_map(move |(i, &x)| {
            let id = EntryId(i as u32);
            (x == inode && self.live(id)).then_some(id)
        })
    }
    fn inode_hash(&self, n: EntryId) -> u64 {
        hash_inode(self.c.inode[n.i()], self.c.flags[n.i()])
    }
    pub fn links(&self, n: EntryId) -> impl Iterator<Item = EntryId> + '_ {
        self.inodes
            .iter_hash(self.inode_hash(n))
            .copied()
            .filter(move |&x| {
                self.c.inode[x.i()] == self.c.inode[n.i()]
                    && (self.flags(x) ^ self.flags(n)) & F::DATA_DEVICE == F::empty()
            })
    }
    /// Collect single-link owners for incoming hard links in one linear pass.
    /// The index owner applies the result before any further edits.
    pub fn find_untracked_hardlinks(
        &self,
        metadata: impl IntoIterator<Item = Metadata>,
    ) -> Vec<EntryId> {
        let mask = F::MULTILINK | F::IS_DIR;
        let key = |inode: u64, flags: u16| (inode, flags & F::DATA_DEVICE.bits());
        let mut wanted: rustc_hash::FxHashSet<_> = metadata
            .into_iter()
            .filter(|m| m.flags & mask == F::MULTILINK)
            .map(|m| key(m.inode, m.flags.bits()))
            .filter(|&(inode, device)| {
                self.inodes
                    .find(hash_inode(inode, device), |&id| {
                        key(self.c.inode[id.i()], self.c.flags[id.i()]) == (inode, device)
                    })
                    .is_none()
            })
            .collect();
        let mut owners = Vec::with_capacity(wanted.len());
        if let Some(&(inode, device)) = wanted.iter().next().filter(|_| wanted.len() == 1) {
            let found = self
                .c
                .inode
                .iter()
                .zip(&self.c.flags)
                .position(|(&value, &flags)| {
                    value == inode
                        && flags & (F::IS_DIR | F::TOMBSTONE | F::MULTILINK | F::DATA_DEVICE).bits()
                            == device
                });
            owners.extend(found.map(|i| EntryId(i as u32)));
        } else if !wanted.is_empty() {
            for (i, (&inode, &flags)) in self.c.inode.iter().zip(&self.c.flags).enumerate() {
                if flags & (F::IS_DIR | F::TOMBSTONE | F::MULTILINK).bits() == 0
                    && wanted.remove(&key(inode, flags))
                {
                    owners.push(EntryId(i as u32));
                    if wanted.is_empty() {
                        break;
                    }
                }
            }
        }
        owners
    }
    pub fn promote_hardlinks(&mut self, owners: Vec<EntryId>) {
        for id in owners {
            self.promote_link(id);
        }
    }

    fn promote_link(&mut self, n: EntryId) {
        self.c.flags[n.i()] |= F::MULTILINK.bits();
        self.register(n);
    }

    fn register(&mut self, n: EntryId) {
        let hash = self.inode_hash(n);
        let c = &self.c;
        self.inodes
            .insert_unique(hash, n, |x| hash_inode(c.inode[x.i()], c.flags[x.i()]));
    }
    pub fn write_path(&self, mut n: EntryId, fold: bool, out: &mut Vec<u8>) {
        out.clear();
        while n != EntryId::ROOT {
            let part = if fold { self.lower(n) } else { self.name(n) };
            out.extend(part.iter().rev());
            n = self.parent(n);
            if n != EntryId::ROOT || self.volume.mount.as_os_str() != "/" {
                out.push(b'/');
            }
        }
        let base = if fold {
            &self.names.mount[..]
        } else {
            self.volume.mount.as_os_str().as_encoded_bytes()
        };
        out.extend(base.iter().rev());
        out.reverse();
    }
}

// Darwin reports allocation in 512-byte blocks. Reserve the last compact
// value for unaligned sizes, large totals and signed dates outside u32.
#[derive(Default)]
struct Packed<const UNIT: u64> {
    compact: Vec<u32>,
    wide: FxHashMap<EntryId, u64>,
}
impl<const UNIT: u64> Packed<UNIT> {
    #[inline]
    fn get(&self, id: EntryId) -> u64 {
        match self.compact[id.i()] {
            u32::MAX => self.wide[&id],
            value => u64::from(value) * UNIT,
        }
    }
    #[inline]
    fn set(&mut self, id: EntryId, value: u64) {
        let slot = &mut self.compact[id.i()];
        if *slot == u32::MAX {
            self.wide.remove(&id);
        }
        if value.is_multiple_of(UNIT) && value / UNIT < u64::from(u32::MAX) {
            *slot = (value / UNIT) as u32;
        } else {
            *slot = u32::MAX;
            self.wide.insert(id, value);
        }
    }
}

fn hash_inode(inode: u64, flags: u16) -> u64 {
    FxBuildHasher.hash_one((inode, flags & F::DATA_DEVICE.bits() != 0))
}
