use super::IndexCoordinator;
use crate::actions::{self, Target, TrashedItem};
use fs_index::EntryId as Id;
use std::{
    fs, io,
    os::{macos::fs::MetadataExt as MacMetadata, unix::fs::MetadataExt},
    path::{Path, PathBuf},
};

pub(super) fn trash_entry_live_on_disk(item: &TrashedItem) -> bool {
    let Ok(meta) = fs::symlink_metadata(&item.trash_path) else {
        return false;
    };
    meta.ino() == item.inode
        && meta.dev() == item.device
        && crate::apfs::normalize_birthtime(meta.st_birthtime()) == item.created
}

pub(super) fn path_exists_same_object(path: &Path, item: &TrashedItem) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    meta.ino() == item.inode
        && meta.dev() == item.device
        && crate::apfs::normalize_birthtime(meta.st_birthtime()) == item.created
}

pub enum TrashEdit {
    Store(TrashedItem),
    Forget(TrashedItem),
}

impl IndexCoordinator {
    /// Only collect registry edits made by the current journal or receipt slice.
    /// Loading a snapshot or changing scope does not move files in or out of Trash.
    ///
    /// # Panics
    /// The slice must not start another recording on the same coordinator.
    pub fn capture_trash_edits<T>(
        &mut self,
        edit: impl FnOnce(&mut Self) -> T,
    ) -> (T, Vec<TrashEdit>) {
        self.trash_edits = Some(Vec::new());
        let result = edit(self);
        (
            result,
            self.trash_edits.take().expect("active trash edit slice"),
        )
    }

    /// Registry changes include permanent removals, which do not toggle a live flag.
    #[must_use]
    pub fn trash_registry_revision(&self) -> u64 {
        self.trash_registry_revision
    }

    fn identity_matches(&self, id: Id, inode: u64, device: u64, created: i64) -> bool {
        let m = self.index.metadata(id);
        m.inode == inode
            && m.created == created
            && self.policy.accepts(device)
            && (m.flags & fs_index::EntryFlags::DATA_DEVICE) == self.policy.device(device)
    }

    /// Delayed file operations must still address the captured object at the captured
    /// on-disk path. In particular an old delete cannot remove a file put back in place.
    #[must_use]
    pub fn matches_receipt(&self, id: Id, original: &Path, target: &Target) -> bool {
        id != Id::ROOT
            && self.lookup(original) == Some(id)
            && self.identity_matches(id, target.inode, target.device, target.created)
            && self.resolve_disk_path(original) == target.path
    }

    pub(super) fn find_trashed_ancestor(&self, orig_path: &Path) -> Option<(PathBuf, TrashedItem)> {
        if self.trashed_by_original.is_empty() {
            return None;
        }
        let mut cur = Some(orig_path);
        while let Some(path) = cur {
            if let Some(item) = self.trashed_by_original.get(path) {
                return Some((path.to_path_buf(), item.clone()));
            }
            cur = path.parent();
        }
        None
    }

    pub(super) fn has_live_trashed_at(&self, path: &Path) -> bool {
        let norm = self.visible_path(path);
        self.find_trashed_ancestor(&norm)
            .is_some_and(|(_, item)| trash_entry_live_on_disk(&item))
    }

    pub(super) fn drop_trashed_under(&mut self, root: &Path) {
        let norm = self.visible_path(root);
        let drop_keys: Vec<PathBuf> = self
            .trashed_by_original
            .range(norm.clone()..)
            .take_while(|(p, _)| p.starts_with(&norm))
            .map(|(p, _)| p.clone())
            .collect();
        for key in drop_keys {
            self.unregister_trashed_original(&key);
        }
    }

    pub(super) fn unregister_trashed_original(&mut self, orig: &Path) -> Option<TrashedItem> {
        let removed = self.trashed_by_original.remove(orig)?;
        self.trashed_by_trash.remove(&removed.trash_path);
        if let Some(edits) = &mut self.trash_edits {
            edits.push(TrashEdit::Forget(removed.clone()));
        }
        self.trash_registry_revision = self.trash_registry_revision.wrapping_add(1);
        Some(removed)
    }

    /// Record a file or folder moved to macOS Trash and mark its indexed subtree `TRASHED` in
    /// place without removing it or changing ancestor rollups / Treemap layout.
    pub fn mark_trashed(&mut self, mut item: TrashedItem) -> bool {
        let orig = self.visible_path(&item.original_path);
        let trash = self.visible_path(&item.trash_path);
        let Some(id) = self.lookup(&orig) else {
            return false;
        };
        if id == Id::ROOT || !self.identity_matches(id, item.inode, item.device, item.created) {
            return false;
        }
        item.original_path.clone_from(&orig);
        item.trash_path.clone_from(&trash);
        if self.trashed_by_original.get(&orig) == Some(&item) {
            return false;
        }
        if let Some(edits) = &mut self.trash_edits {
            edits.push(TrashEdit::Store(item.clone()));
        }
        if let Some(old) = self.trashed_by_original.insert(orig.clone(), item) {
            self.trashed_by_trash.remove(&old.trash_path);
        }
        self.trash_registry_revision = self.trash_registry_revision.wrapping_add(1);
        self.trashed_by_trash.insert(trash, orig);
        self.index.set_trashed_subtree(id, true);
        true
    }

    /// Clear `TRASHED` in place after an item has been restored back from macOS Trash to disk.
    ///
    /// # Errors
    /// Reports index rename errors when collision resolution restored the item under a new name.
    pub fn restore_trashed_in_place(
        &mut self,
        original_path: &Path,
        restored_path: &Path,
    ) -> io::Result<bool> {
        let orig = self.visible_path(original_path);
        let restored = self.visible_path(restored_path);
        if self.unregister_trashed_original(&orig).is_some() {
            let Some(id) = self.lookup(&orig) else {
                return Ok(false);
            };
            self.index.set_trashed_subtree(id, false);
            if restored != orig
                && let Ok((parent, name)) = self.destination(&restored)
            {
                self.index.move_entry(id, parent, name)?;
            }
            return Ok(true);
        }
        if let Some((anc, _)) = self.find_trashed_ancestor(&orig) {
            if let Some(id) = self.lookup(&orig) {
                self.index.set_trashed_subtree(id, false);
                // Clear `TRASHED` on recreated live parent directories up to `anc`.
                let mut cur = self.index.parent(id);
                let anc_id = self.lookup(&anc);
                while cur != Id::NONE && cur != Id::ROOT {
                    self.index.set_trashed_single(cur, false);
                    if Some(cur) == anc_id {
                        break;
                    }
                    cur = self.index.parent(cur);
                }
                if restored != orig
                    && let Ok((parent, name)) = self.destination(&restored)
                {
                    self.index.move_entry(id, parent, name)?;
                }
                return Ok(true);
            }
            return Ok(false);
        }
        // Item resided physically inside `.Trash` / `.Trashes`: remove its old Trash node so the
        // restored destination appears cleanly via journal/probe without duplicating size.
        if actions::is_trash_entry_path(&orig)
            && let Some(id) = self.lookup(&orig)
        {
            self.index.remove(id);
            return Ok(true);
        }
        Ok(false)
    }

    /// Permanently remove a trashed item from the in-memory index after it has been deleted from
    /// macOS Trash on disk, bumping index generation so lists and Treemap animate its exit.
    pub fn remove_trashed_in_place(&mut self, original_path: &Path) -> bool {
        let orig = self.visible_path(original_path);
        let Some(id) = self.lookup(&orig) else {
            return false;
        };
        if id == Id::ROOT || !(self.index.is_trashed(id) || actions::is_trash_entry_path(&orig)) {
            return false;
        }
        if self.index.is_dir(id) {
            self.drop_trashed_under(&orig);
        } else {
            self.unregister_trashed_original(&orig);
        }
        self.index.remove(id);
        true
    }

    /// Resolve the actual on-disk path for an indexed path: maps in-place `TRASHED` entries (and
    /// descendants inside trashed folders) to their real path inside macOS Trash.
    #[must_use]
    pub fn resolve_disk_path(&self, indexed_path: &Path) -> PathBuf {
        let norm = self.visible_path(indexed_path);
        if self
            .lookup(&norm)
            .is_some_and(|id| !self.index.is_trashed(id))
        {
            return indexed_path.to_path_buf();
        }
        if let Some((anc, item)) = self.find_trashed_ancestor(&norm)
            && let Ok(rel) = norm.strip_prefix(&anc)
        {
            return if rel.as_os_str().is_empty() {
                item.trash_path
            } else {
                item.trash_path.join(rel)
            };
        }
        indexed_path.to_path_buf()
    }

    /// Resolve `(current_trash_path, restore_destination_path)` for Put Back from either the
    /// in-place Trash registry or Finder's `.DS_Store` (`ptbL`/`ptbN`) for pre-existing Trash items.
    #[must_use]
    pub fn resolve_restore_target(&self, indexed_path: &Path) -> Option<(PathBuf, PathBuf)> {
        let norm = self.visible_path(indexed_path);
        if self
            .lookup(&norm)
            .is_none_or(|id| self.index.is_trashed(id))
            && let Some((anc, item)) = self.find_trashed_ancestor(&norm)
            && let Ok(rel) = norm.strip_prefix(&anc)
        {
            let trash_path = if rel.as_os_str().is_empty() {
                item.trash_path
            } else {
                item.trash_path.join(rel)
            };
            return Some((trash_path, norm));
        }
        if actions::is_trash_entry_path(&norm) {
            let dest = actions::ds_store_put_back_path(&norm, &self.index.volume.mount)?;
            return Some((norm, dest));
        }
        None
    }

    #[must_use]
    pub fn tracked_trashed(&self) -> Vec<TrashedItem> {
        self.trashed_by_original.values().cloned().collect()
    }

    /// Reconcile saved in-place Trash mappings after loading a snapshot or rescanning a volume:
    /// still-trashed items stay marked in place, items restored while Folira was closed clear
    /// `TRASHED`, and items emptied from Trash while closed are pruned cleanly.
    pub fn reconcile_trashed(&mut self, saved: &[TrashedItem]) -> bool {
        let mut structural_change = false;
        for item in saved {
            let orig = self.visible_path(&item.original_path);
            let Some(id) = self.lookup(&orig) else {
                continue;
            };
            if id == Id::ROOT || !self.identity_matches(id, item.inode, item.device, item.created) {
                continue;
            }
            if trash_entry_live_on_disk(item) {
                self.mark_trashed(item.clone());
            } else if path_exists_same_object(&orig, item) {
                self.index.set_trashed_subtree(id, false);
            } else if self.index.is_trashed(id) {
                self.index.remove(id);
                structural_change = true;
            }
        }
        // Clean any stale `TRASHED` flag left over from a snapshot with no matching registry record.
        let orphan_roots = self.index.trashed_roots();
        for id in orphan_roots {
            if !self.index.live(id) {
                continue;
            }
            let mut buf = Vec::new();
            self.index.write_path(id, false, &mut buf);
            let path = PathBuf::from(
                <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(buf),
            );
            if self.find_trashed_ancestor(&path).is_some() {
                continue;
            }
            if fs::symlink_metadata(&path).is_ok() {
                self.index.set_trashed_subtree(id, false);
            } else {
                self.index.remove(id);
                structural_change = true;
            }
        }
        structural_change
    }

    /// Check all tracked in-place Trash entries whose `trash_path` sits under `trash_dir` (e.g.
    /// after Finder empties Trash) and permanently remove any entries that vanished from disk.
    pub(super) fn sweep_trashed_under(&mut self, trash_dir: &Path) -> usize {
        if self.trashed_by_original.is_empty() {
            return 0;
        }
        let norm_dir = self.visible_path(trash_dir);
        let candidates: Vec<(PathBuf, TrashedItem)> = self
            .trashed_by_original
            .iter()
            .filter(|(_, item)| item.trash_path.starts_with(&norm_dir))
            .map(|(orig, item)| (orig.clone(), item.clone()))
            .collect();
        let mut removed = 0usize;
        for (orig, item) in candidates {
            if trash_entry_live_on_disk(&item) {
                continue;
            }
            self.unregister_trashed_original(&orig);
            if let Some(id) = self.lookup(&orig) {
                if path_exists_same_object(&orig, &item) {
                    self.index.set_trashed_subtree(id, false);
                } else if self.index.is_trashed(id) {
                    self.index.remove(id);
                    removed += 1;
                } else {
                    removed += self.prune_trashed_descendants(id);
                }
            }
        }
        removed
    }

    fn prune_trashed_descendants(&mut self, root: Id) -> usize {
        let mut to_remove = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            for child in self.index.children(id) {
                if self.index.is_trashed(child) {
                    to_remove.push(child);
                } else if self.index.is_dir(child) {
                    stack.push(child);
                }
            }
        }
        let mut removed = 0usize;
        for id in to_remove {
            if self.index.live(id) {
                self.index.remove(id);
                removed += 1;
            }
        }
        removed
    }
}

#[cfg(test)]
mod tests;
