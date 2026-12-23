use super::{Catalog, Engine, Task};
use crate::{browser, unified::Unavailable};
use fs_index::{EntryId, GlobalEntryId};
use fs_macos::{actions::Target, coordinator::State};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IndexedItem {
    pub key: GlobalEntryId,
    pub target: Target,
    instance: u64,
}

impl IndexedItem {
    pub fn capture(c: &Catalog, key: GlobalEntryId) -> Result<Self, Unavailable> {
        let loaded = c.volumes.get(&key.volume).ok_or(Unavailable::Offline)?;
        if loaded.coordinator.state == State::NeedsRescan {
            return Err(Unavailable::NeedsRescan);
        }
        if !c.live(key) {
            return Err(Unavailable::Missing);
        }
        let index = loaded.index();
        let path = browser::path(index, key.entry);
        if !loaded.coordinator.covers(&path) {
            return Err(Unavailable::Excluded);
        }
        Ok(Self {
            key,
            target: browser::target(loaded, key.entry),
            instance: index.revision().0,
        })
    }

    pub fn current(&self, c: &Catalog) -> bool {
        // The slot may have been reused or the same inode moved to another path.
        Self::capture(c, self.key).is_ok_and(|item| item == *self)
    }

    pub fn root(&self, c: &Catalog) -> Target {
        browser::target(&c.volumes[&self.key.volume], EntryId::ROOT)
    }

    pub fn needs_listing(&self, c: &Catalog) -> bool {
        let coordinator = &c.volumes[&self.key.volume].coordinator;
        let index = &coordinator.index;
        let id = self.key.entry;
        id != EntryId::ROOT
            && index.is_dir(id)
            && !index.flags(id).contains(fs_index::EntryFlags::IS_DATALESS)
            && !index.is_trashed(id)
            && coordinator.denials.needs_enumeration(&self.target.path)
    }
}

impl Engine {
    pub(crate) fn reconcile_item(&self, item: IndexedItem) -> anyhow::Result<()> {
        self.send(Task::ReconcileItem(item, None))
    }

    pub(crate) fn recover_directory(
        &self,
        item: IndexedItem,
    ) -> anyhow::Result<crossbeam_channel::Receiver<()>> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.send(Task::ReconcileItem(item, Some(tx)))?;
        Ok(rx)
    }
}
