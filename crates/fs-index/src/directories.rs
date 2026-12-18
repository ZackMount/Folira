use super::{Dir, EntryId};
use std::ops::Index;

// Only directories own a rollup record. The dense entry-to-slot column keeps
// directory access independent of load factor and the directory/file ratio.
#[derive(Default)]
pub(super) struct Directories {
    slots: Vec<EntryId>,
    rows: Vec<Dir>,
    free: Vec<EntryId>,
}
impl Directories {
    pub fn begin_rollup(&mut self) {
        for row in &mut self.rows {
            row.dirs = 0;
            row.bounds = Bounds::EMPTY;
        }
    }
    pub fn slot_count(&self) -> usize {
        self.rows.len()
    }
    pub fn slot(&self, id: EntryId) -> usize {
        self.slots[id.i()].i()
    }
    pub fn reserve(&mut self, entries: usize, directories: usize) {
        self.slots.reserve(entries);
        self.rows.reserve(directories);
    }
    pub fn insert(&mut self, id: EntryId, dir: Dir) {
        if id.i() >= self.slots.len() {
            self.slots.resize(id.i() + 1, EntryId::NONE);
        }
        let slot = if let Some(slot) = self.free.pop() {
            self.rows[slot.i()] = dir;
            slot
        } else {
            let slot = EntryId(self.rows.len() as u32);
            self.rows.push(dir);
            slot
        };
        self.slots[id.i()] = slot;
    }
    pub fn remove(&mut self, id: EntryId) {
        let slot = std::mem::replace(&mut self.slots[id.i()], EntryId::NONE);
        self.free.push(slot);
    }
    pub fn get(&self, id: EntryId) -> Option<&Dir> {
        let slot = *self.slots.get(id.i())?;
        self.rows.get(slot.i())
    }
    pub fn get_mut(&mut self, id: EntryId) -> Option<&mut Dir> {
        let slot = *self.slots.get(id.i())?;
        self.rows.get_mut(slot.i())
    }
    pub fn iter(&self) -> impl Iterator<Item = (EntryId, &Dir)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| self.rows.get(slot.i()).map(|row| (EntryId(i as u32), row)))
    }
    pub fn shrink_to_fit(&mut self) {
        self.slots.shrink_to_fit();
        self.rows.shrink_to_fit();
        self.free.shrink_to_fit();
    }
}
impl Index<&EntryId> for Directories {
    type Output = Dir;
    fn index(&self, id: &EntryId) -> &Dir {
        &self.rows[self.slots[id.i()].i()]
    }
}

// The two metrics can have different winners (sparse files and hard-link aliases).
// Historical maxima can only overestimate after a delete, move or shrink.
#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub upper: [u64; 2],
    others: [u64; 2],
    winner: [EntryId; 2],
}
impl Bounds {
    pub const EMPTY: Self = Self {
        upper: [0; 2],
        others: [0; 2],
        winner: [EntryId::NONE; 2],
    };
    pub fn include(&mut self, id: EntryId, sizes: [u64; 2]) {
        for (i, size) in sizes.into_iter().enumerate() {
            if self.winner[i] == id {
                self.upper[i] = self.upper[i].max(size);
            } else if size > self.upper[i] {
                self.others[i] = self.upper[i];
                self.upper[i] = size;
                self.winner[i] = id;
            } else {
                self.others[i] = self.others[i].max(size);
            }
        }
    }
}
impl super::VolumeIndex {
    /// Small directories store siblings as a linked list. Scan it once per
    /// set of exact names, and use indexed lookups for wide directories.
    #[must_use]
    pub fn has_named_child(
        &self,
        parent: EntryId,
        names: &[&[u8]],
        accept: impl Fn(EntryId) -> bool,
    ) -> bool {
        if self.wide_dirs.contains_key(&parent) {
            return names
                .iter()
                .any(|name| self.child(parent, name).is_some_and(&accept));
        }
        self.children(parent)
            .any(|id| names.contains(&self.name(id)) && accept(id))
    }

    /// A candidate is conclusive only when every other child falls below the cutoff.
    #[must_use]
    pub fn sole_large_child(
        &self,
        parent: EntryId,
        allocated: bool,
        minimum: u64,
    ) -> Option<EntryId> {
        let bounds = &self.dirs[&parent].bounds;
        let metric = usize::from(allocated);
        if bounds.others[metric] >= minimum || bounds.upper[metric] < minimum {
            return None;
        }
        let child = bounds.winner[metric];
        if !self.live(child) || self.parent(child) != parent {
            return None;
        }
        let size = if allocated {
            self.allocated(child)
        } else {
            self.logical(child)
        };
        (size >= minimum).then_some(child)
    }
}

#[test]
fn upper_bounds_never_hide_a_second_match_after_move_reuse_or_restore() {
    use super::{EntryFlags as F, EntryId as Id, Metadata, Volume, VolumeId, VolumeIndex};
    let mut index = VolumeIndex::new(
        Volume {
            id: VolumeId(0),
            mount: "/".into(),
            uuid: "bounds".into(),
            name: "Test".into(),
        },
        Metadata::default(),
    )
    .unwrap();
    let folder = Metadata {
        flags: F::IS_DIR,
        ..Metadata::default()
    };
    let a = index.insert(Id::ROOT, b"a", folder).unwrap();
    let b = index.insert(Id::ROOT, b"b", folder).unwrap();
    let file = |inode, logical, allocated| Metadata {
        inode,
        logical,
        allocated,
        ..Metadata::default()
    };
    let large = index.insert(a, b"large", file(5, 100, 10)).unwrap();
    let small = index.insert(a, b"small", file(6, 20, 60)).unwrap();
    let check = |index: &VolumeIndex| {
        for parent in [a, b, Id::ROOT] {
            for min in [0, 1, 20, 21, 30, 60, 61, 99, 100, 101, 512] {
                for allocated in [true, false] {
                    if let Some(id) = index.sole_large_child(parent, allocated, min) {
                        let matches: Vec<_> = index
                            .children(parent)
                            .filter(|&child| {
                                let size = if allocated {
                                    index.allocated(child)
                                } else {
                                    index.logical(child)
                                };
                                size >= min
                            })
                            .collect();
                        assert_eq!(matches, [id]);
                    }
                }
            }
        }
    };
    assert_eq!(index.sole_large_child(a, false, 30), Some(large));
    assert_eq!(index.sole_large_child(a, true, 30), Some(small));
    check(&index);
    index.edit_batch(|index| index.update(small, file(6, 100, 60)));
    assert_eq!(index.sole_large_child(a, false, 100), None);
    check(&index);
    index.move_entry(large, b, b"moved").unwrap();
    check(&index);
    index.remove(small);
    assert_eq!(index.insert(b, b"other", file(7, 25, 100)).unwrap(), small);
    check(&index);
    index.edit_batch(|index| index.update(large, file(5, 10, 512)));
    check(&index);
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("bound.idx");
    index.save(&path).unwrap();
    let loaded = VolumeIndex::load(index.volume.clone(), &path).unwrap();
    check(&loaded);
    assert_eq!(loaded.sole_large_child(b, true, 101), Some(large));
}
