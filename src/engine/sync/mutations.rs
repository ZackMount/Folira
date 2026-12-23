use super::super::{Notice, VolumeFailure, Worker, snapshot_cache_path, trash_store};
use super::activity::MIN_CHANGES;
use fs_index::VolumeId;
use std::{path::PathBuf, time::Instant};

impl Worker {
    pub(in crate::engine) fn reconcile_item(
        &mut self,
        item: super::super::IndexedItem,
        ready: Option<crossbeam_channel::Sender<()>>,
    ) {
        let id = item.key.volume;
        let Some(volume) = self.activity.volumes.get_mut(&id) else {
            return;
        };
        let c = self.catalog.read().expect("catalog");
        if !item.current(&c) || item.key.entry == fs_index::EntryId::ROOT {
            return;
        }
        let coordinator = &c.volumes[&id].coordinator;
        if let Some(ready) = ready {
            volume.inspection = Some((item.target.path.clone(), ready));
            if !item.needs_listing(&c)
                || volume
                    .active
                    .as_ref()
                    .is_some_and(|job| item.target.path.starts_with(&job.path))
            {
                return;
            }
        }
        // The repair re-reads the path after any intervening journal edits. Never
        // prune a whole parent or replace an in-place Trash mapping with a scan.
        if !coordinator.index.is_trashed(item.key.entry) {
            volume.queue.enqueue(
                coordinator.repair(item.target.path, "inspection"),
                Instant::now(),
            );
        }
    }

    pub(in crate::engine) fn persist_trash_state(&self) {
        let items: Vec<fs_macos::actions::TrashedItem> = {
            let c = self.catalog.read().expect("catalog");
            c.volumes
                .values()
                .flat_map(|loaded| loaded.coordinator.tracked_trashed())
                .collect()
        };
        trash_store::save(&self.home, &items);
    }

    pub(in crate::engine) fn apply_mark_trashed(
        &self,
        items: Vec<(VolumeId, fs_macos::actions::TrashedItem)>,
    ) -> bool {
        let mut any = false;
        {
            let mut c = self.catalog.write().expect("catalog");
            for (vol, item) in items {
                if let Some(loaded) = c.volumes.get_mut(&vol)
                    && loaded.coordinator.mark_trashed(item)
                {
                    any = true;
                    c.result_dirty |= self
                        .query
                        .as_ref()
                        .is_some_and(fs_query::parser::Query::depends_on_trash);
                }
            }
        }
        if any {
            self.persist_trash_state();
            self.ctx.request_repaint();
        }
        any && self
            .query
            .as_ref()
            .is_some_and(fs_query::parser::Query::depends_on_trash)
    }

    pub(in crate::engine) fn apply_restore_trashed(
        &mut self,
        items: Vec<(VolumeId, PathBuf, PathBuf)>,
    ) -> bool {
        let mut any_flag = false;
        let mut structural = false;
        {
            let mut c = self.catalog.write().expect("catalog");
            for (vol, orig, restored) in items {
                if let Some(loaded) = c.volumes.get_mut(&vol) {
                    let before = loaded.index().edits();
                    match loaded
                        .coordinator
                        .restore_trashed_in_place(&orig, &restored)
                    {
                        Ok(true) => {
                            any_flag = true;
                            if loaded.index().edits() != before {
                                structural = true;
                            }
                        }
                        Ok(false) => {}
                        Err(e) => crate::logging::warn(
                            "trash_restore",
                            &format!("{}: {e}", orig.display()),
                        ),
                    }
                }
            }
            if any_flag
                && self
                    .query
                    .as_ref()
                    .is_some_and(fs_query::parser::Query::depends_on_trash)
            {
                c.result_dirty = true;
            }
            if structural {
                c.result_dirty = true;
                c.epoch += 1;
            }
        }
        if any_flag || structural {
            self.persist_trash_state();
            self.ctx.request_repaint();
        }
        if structural {
            self.volumes_refresh.dirty = true;
        }
        structural
            || (any_flag
                && self
                    .query
                    .as_ref()
                    .is_some_and(fs_query::parser::Query::depends_on_trash))
    }

    pub(in crate::engine) fn apply_remove_trashed(
        &mut self,
        items: Vec<(VolumeId, PathBuf)>,
    ) -> bool {
        let mut removed = false;
        {
            let mut c = self.catalog.write().expect("catalog");
            for (vol, orig) in items {
                if let Some(loaded) = c.volumes.get_mut(&vol)
                    && loaded.coordinator.remove_trashed_in_place(&orig)
                {
                    removed = true;
                }
            }
            if removed {
                c.result_dirty = true;
                c.epoch += 1;
            }
        }
        if removed {
            self.persist_trash_state();
            self.volumes_refresh.dirty = true;
        }
        removed
    }

    /// Update exclusions across all loaded volumes in memory without triggering any full rescan.
    /// Newly excluded subtrees/files are pruned directly in `O(subtree + depth)`; un-excluded
    /// directories enqueue only targeted incremental repairs.
    pub(in crate::engine) fn apply_exclusions_incremental(
        &mut self,
        excluded: &[PathBuf],
        scope: &fs_macos::apfs::AccessScope,
        home: &std::path::Path,
        scoped: bool,
    ) -> bool {
        let ids: Vec<VolumeId> = {
            let c = self.catalog.read().expect("catalog");
            c.volumes.keys().copied().collect()
        };
        let now = Instant::now();
        let mut any_changed = false;
        let mut excluded_roots = Vec::new();
        for id in ids {
            let mut c = self.catalog.write().expect("catalog");
            let Some(loaded) = c.volumes.get_mut(&id) else {
                continue;
            };
            let uuid = loaded.index().volume.uuid.clone();
            let mount = loaded.index().volume.mount.clone();
            match loaded.coordinator.update_exclusions(excluded, scope) {
                Ok(delta) => {
                    loaded.cache =
                        snapshot_cache_path(home, &uuid, &mount, scoped, excluded, scope);
                    let touched = delta.pruned > 0 || delta.restored_files > 0;
                    // A covering repair may be walking an ancestor under the old policy.
                    // Requeue the same root using the updated policy before accepting more pages.
                    if let Some(vol) = self.activity.volumes.get_mut(&id) {
                        vol.persisted = None;
                        let coordinator = &loaded.coordinator;
                        vol.queue.rebind(coordinator);
                        if let Some(active) = vol.active.take() {
                            self.activity.retiring.push((id, active.stream.cancel()));
                            if coordinator.covers(&active.path) {
                                vol.queue
                                    .enqueue(coordinator.repair(active.path, "policy"), now);
                            }
                        }
                        for repair in delta.repairs {
                            vol.queue.enqueue(repair, now);
                        }
                        if touched {
                            vol.changes = vol.changes.saturating_add(MIN_CHANGES);
                        }
                    }
                    if touched {
                        c.epoch += 1;
                        c.rows_pending = true;
                    }
                    c.result_dirty = true;
                    any_changed = true;
                }
                Err(e) => {
                    let removed = c.volumes.remove(&id);
                    c.result_dirty = true;
                    c.epoch += 1;
                    c.rows_pending = true;
                    drop(c);
                    drop(removed);
                    self.activity.remove(id);
                    excluded_roots.push((id, e));
                    any_changed = true;
                }
            }
        }
        for (id, err) in excluded_roots {
            self.notify(Notice::Failed(
                id,
                VolumeFailure::from_error(&anyhow::Error::from(err)),
            ));
        }
        if any_changed {
            self.volumes_refresh.dirty = true;
        }
        any_changed
    }
}
