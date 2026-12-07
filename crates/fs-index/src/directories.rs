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
