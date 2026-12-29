//! A read snapshot stores only the first pre-edit value for each changed slot.
//! Paths are assembled from the old parent chain, so moving a folder doesn't
//! copy its descendants. Original name bytes survive name-arena compaction.
use super::{EntryId as Id, F, FxHashMap, Metadata, Totals, Volume, VolumeIndex};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, Weak};

#[derive(Default)]
pub(super) struct Readers(Mutex<Vec<Weak<Initial>>>);

struct Initial {
    instance: u64,
    slots: usize,
    volume: Volume,
    changes: RwLock<Changes>,
}

#[derive(Default)]
struct Changes {
    slots: FxHashMap<Id, Option<u32>>,
    entries: Vec<Entry>,
    names: Vec<u8>,
    trash: TrashToggles,
}

// A Trash move only flips one bit, even for a directory of millions of files.
// Allocate one 512-byte page per 4096 touched slots, independently per snapshot.
const PAGE_WORDS: usize = 64;
const PAGE_SLOTS: usize = PAGE_WORDS * 64;

#[derive(Default)]
struct TrashToggles {
    pages: Vec<Option<Box<[u64; PAGE_WORDS]>>>,
}

impl TrashToggles {
    fn toggle(&mut self, id: Id) {
        let page = id.i() / PAGE_SLOTS;
        if page >= self.pages.len() {
            self.pages.resize_with(page + 1, || None);
        }
        let words = self.pages[page].get_or_insert_with(|| Box::new([0; PAGE_WORDS]));
        words[id.i() / 64 % PAGE_WORDS] ^= 1 << (id.i() % 64);
    }

    fn original(&self, id: Id, mut meta: Metadata) -> Metadata {
        if let Some(Some(words)) = self.pages.get(id.i() / PAGE_SLOTS)
            && words[id.i() / 64 % PAGE_WORDS] & (1 << (id.i() % 64)) != 0
        {
            meta.flags.toggle(F::TRASHED);
        }
        meta
    }
}

impl Readers {
    pub(super) fn record_trash(&mut self, changed: &[Id]) {
        self.0
            .get_mut()
            .expect("snapshot registry")
            .retain(|reader| {
                let Some(start) = reader.upgrade() else {
                    return false;
                };
                let mut history = start.changes.write().expect("index history");
                for &id in changed {
                    // Captured entries already include their initial flag. A reused
                    // slot may also represent an entry absent at the time of pinning.
                    if id.i() < start.slots && !history.slots.contains_key(&id) {
                        history.trash.toggle(id);
                    }
                }
                true
            });
    }
}

struct Entry {
    name: std::ops::Range<usize>,
    meta: Metadata,
    parent: Id,
    next: Option<Id>,
    first: Option<Id>,
    files: u32,
    dirs: u32,
}

/// Keeps a single point in the index history alive until the last reader drops.
pub struct ReadSnapshot(Arc<Initial>);

/// A short borrow of either the current or a pinned view of the volume.
pub struct IndexView<'a> {
    index: &'a VolumeIndex,
    volume: &'a Volume,
    slots: usize,
    changes: Option<RwLockReadGuard<'a, Changes>>,
}

impl VolumeIndex {
    /// Call between completed edit batches. Registration is constant in the
    /// volume size. The index holds only weak references to the retained data.
    ///
    /// # Panics
    /// A previous panic while registering a snapshot poisoned the registry.
    #[must_use]
    pub fn pin(&self) -> ReadSnapshot {
        let state = Arc::new(Initial {
            instance: self.identity,
            slots: self.slots(),
            volume: self.volume.clone(),
            changes: RwLock::default(),
        });
        let mut readers = self.history.0.lock().expect("snapshot registry");
        readers.retain(|reader| reader.strong_count() != 0);
        readers.push(Arc::downgrade(&state));
        ReadSnapshot(state)
    }

    #[must_use]
    pub fn view(&self) -> IndexView<'_> {
        IndexView {
            index: self,
            volume: &self.volume,
            slots: self.slots(),
            changes: None,
        }
    }

    #[inline]
    pub(super) fn has_readers(&mut self) -> bool {
        !self
            .history
            .0
            .get_mut()
            .expect("snapshot registry")
            .is_empty()
    }

    #[inline]
    pub(super) fn remember(&mut self, id: Id) {
        if self.has_readers() {
            self.remember_batch(std::slice::from_ref(&id));
        }
    }

    pub(super) fn remember_batch(&mut self, ids: &[Id]) {
        // Exclusive access to the index rules out simultaneous registration.
        let mut readers = std::mem::take(self.history.0.get_mut().expect("snapshot registry"));
        readers.retain(|reader| {
            let Some(start) = reader.upgrade() else {
                return false;
            };
            let mut history = start.changes.write().expect("index history");
            for &id in ids {
                if id.i() < start.slots {
                    history.remember(self, id);
                }
            }
            true
        });
        *self.history.0.get_mut().expect("snapshot registry") = readers;
    }
}

impl Changes {
    fn remember(&mut self, v: &VolumeIndex, id: Id) {
        self.slots.entry(id).or_insert_with(|| {
            if !v.live(id) {
                return None;
            }
            let n = self.entries.len() as u32;
            let offset = self.names.len();
            self.names.extend_from_slice(v.name(id));
            let (first, files, dirs) = v.dirs.get(id).map_or((None, 0, 0), |dir| {
                (
                    (dir.first != Id::NONE).then_some(dir.first),
                    dir.files,
                    dir.dirs,
                )
            });
            self.entries.push(Entry {
                name: offset..self.names.len(),
                // Promote a flag-only history before the old slot is overwritten.
                meta: self.trash.original(id, v.metadata(id)),
                parent: v.parent(id),
                next: v.next_sibling(id),
                first,
                files,
                dirs,
            });
            Some(n)
        });
    }
}

impl ReadSnapshot {
    /// A replacement index may reuse every numerical slot.
    ///
    /// # Panics
    /// A previous panic while capturing an edit poisoned the history.
    #[must_use]
    pub fn view<'a>(&'a self, index: &'a VolumeIndex) -> Option<IndexView<'a>> {
        (self.0.instance == index.identity).then(|| IndexView {
            index,
            volume: &self.0.volume,
            slots: self.0.slots,
            changes: Some(self.0.changes.read().expect("index history")),
        })
    }
}

impl IndexView<'_> {
    #[must_use]
    pub fn slots(&self) -> usize {
        self.slots
    }

    #[must_use]
    pub fn volume(&self) -> &Volume {
        self.volume
    }

    #[must_use]
    pub fn live(&self, id: Id) -> bool {
        id.i() < self.slots
            && self
                .changes
                .as_ref()
                .and_then(|d| d.slots.get(&id))
                .map_or_else(|| self.index.live(id), Option::is_some)
    }

    fn previous(&self, id: Id) -> Option<&Entry> {
        let d = self.changes.as_ref()?;
        let row = (*d.slots.get(&id)?)?;
        Some(&d.entries[row as usize])
    }

    #[must_use]
    pub fn name(&self, id: Id) -> &[u8] {
        if let Some(d) = &self.changes
            && let Some(Some(row)) = d.slots.get(&id)
        {
            return &d.names[d.entries[*row as usize].name.clone()];
        }
        self.index.name(id)
    }

    #[must_use]
    pub fn metadata(&self, id: Id) -> Metadata {
        if let Some(previous) = self.previous(id) {
            return previous.meta;
        }
        let current = self.index.metadata(id);
        self.changes
            .as_ref()
            .map_or(current, |d| d.trash.original(id, current))
    }

    #[must_use]
    pub fn totals(&self, id: Id) -> Totals {
        self.previous(id).map_or_else(
            || self.index.totals(id),
            |row| Totals {
                logical: row.meta.logical,
                allocated: row.meta.allocated,
                files: row.files,
                dirs: row.dirs,
            },
        )
    }

    #[must_use]
    pub fn is_dir(&self, id: Id) -> bool {
        self.previous(id).map_or_else(
            || self.index.is_dir(id),
            |row| row.meta.flags.contains(F::IS_DIR),
        )
    }

    #[must_use]
    pub fn parent(&self, id: Id) -> Id {
        self.previous(id)
            .map_or_else(|| self.index.parent(id), |row| row.parent)
    }

    #[must_use]
    pub fn first_child(&self, id: Id) -> Option<Id> {
        self.previous(id)
            .map_or_else(|| self.index.children(id).next(), |row| row.first)
    }

    #[must_use]
    pub fn next_sibling(&self, id: Id) -> Option<Id> {
        self.previous(id)
            .map_or_else(|| self.index.next_sibling(id), |row| row.next)
    }

    pub fn write_path(&self, id: Id, out: &mut Vec<u8>) {
        let mount = self.volume.mount.as_os_str().as_encoded_bytes();
        let changes = self.changes.as_deref().filter(|d| !d.slots.is_empty());
        super::names::write_path_bytes(id, mount, out, |id| {
            if let Some(d) = changes
                && let Some(Some(row)) = d.slots.get(&id)
            {
                let saved = &d.entries[*row as usize];
                (saved.parent, &d.names[saved.name.clone()])
            } else {
                (self.index.parent(id), self.index.name(id))
            }
        });
    }
}

#[test]
fn trash_only_changes_keep_paged_bits_instead_of_entries() -> std::io::Result<()> {
    let mut v = VolumeIndex::new(
        Volume {
            id: super::VolumeId(1),
            mount: "/".into(),
            uuid: "trash".into(),
            name: "Mac".into(),
        },
        Metadata::default(),
    )?;
    let dir = v.append_scanned(
        Id::ROOT,
        b"cache",
        Metadata {
            flags: F::IS_DIR,
            ..Metadata::default()
        },
    )?;
    let count = PAGE_SLOTS * 16 + 17;
    for i in 0..count {
        v.append_scanned(dir, format!("object-{i}.o").as_bytes(), Metadata::default())?;
    }
    v.finish_build();
    let end = Id((v.slots() - 1) as u32);
    let saved = v.pin();
    assert!(v.set_trashed_single(end, true));
    {
        let changes = saved.0.changes.read().unwrap();
        assert_eq!(changes.trash.pages.iter().flatten().count(), 1);
    }
    assert_eq!(v.set_trashed_subtree(dir, true), count);
    assert_eq!(v.set_trashed_subtree(dir, true), 0);
    {
        let changes = saved.0.changes.read().unwrap();
        assert_eq!(changes.slots.capacity(), 0);
        assert_eq!(changes.entries.capacity(), 0);
        assert_eq!(changes.names.capacity(), 0);
        assert_eq!(
            changes.trash.pages.iter().flatten().count(),
            v.slots().div_ceil(PAGE_SLOTS)
        );
    }
    let original = saved.view(&v).unwrap();
    assert!(
        v.ids()
            .all(|id| !original.metadata(id).flags.contains(F::TRASHED))
    );
    drop(original);
    assert_eq!(v.set_trashed_subtree(dir, false), count + 1);
    assert!(
        saved
            .0
            .changes
            .read()
            .unwrap()
            .trash
            .pages
            .iter()
            .flatten()
            .all(|p| p.iter().all(|&w| w == 0))
    );
    drop(saved);
    v.set_trashed_subtree(dir, true);
    assert!(!v.has_readers());
    Ok(())
}

#[test]
fn unchanged_events_do_not_allocate_history() -> std::io::Result<()> {
    let mut v = VolumeIndex::new(
        Volume {
            id: super::VolumeId(1),
            mount: "/".into(),
            uuid: "test".into(),
            name: "Mac".into(),
        },
        Metadata::default(),
    )?;
    let folder = Metadata {
        flags: F::IS_DIR,
        inode: 1,
        ..Metadata::default()
    };
    let dir = v.insert(Id::ROOT, b"Example.app", folder)?;
    let file = Metadata {
        inode: 2,
        logical: 123,
        allocated: 4096,
        ..Metadata::default()
    };
    let child = v.insert(dir, b".hidden", file)?;
    let saved = v.pin();
    let revision = v.revision();
    for _ in 0..100 {
        v.update(dir, folder);
        v.rekey_directory(dir, folder);
        v.update(child, file);
    }
    assert_eq!(revision, v.revision());
    assert!(saved.0.changes.read().unwrap().slots.is_empty());
    v.update(
        child,
        Metadata {
            modified: 10,
            ..file
        },
    );
    assert_eq!(saved.0.changes.read().unwrap().entries.len(), 1);
    assert_eq!(saved.view(&v).unwrap().metadata(child).modified, 0);
    Ok(())
}
