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
            self.capture_before(id);
        }
    }

    fn capture_before(&mut self, id: Id) {
        // Exclusive access to the index rules out simultaneous registration.
        let mut readers = std::mem::take(self.history.0.get_mut().expect("snapshot registry"));
        readers.retain(|reader| {
            let Some(start) = reader.upgrade() else {
                return false;
            };
            if id.i() < start.slots {
                start
                    .changes
                    .write()
                    .expect("index history")
                    .remember(self, id);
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
            let totals = v.totals(id);
            self.entries.push(Entry {
                name: offset..self.names.len(),
                meta: v.metadata(id),
                parent: v.parent(id),
                next: v.next_sibling(id),
                first: v.children(id).next(),
                files: totals.files,
                dirs: totals.dirs,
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
        self.previous(id)
            .map_or_else(|| self.index.metadata(id), |row| row.meta)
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
