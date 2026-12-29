use super::super::{
    FileChange, FileReceipt, Notice, Refresh, VolumeFailure, Worker, snapshot_cache_path,
};
use super::Delta;
use super::activity::MIN_CHANGES;
use fs_index::VolumeId;
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

fn overlaps_repair(root: &Path, receipt: &FileReceipt) -> bool {
    let overlaps = |path: &Path| path.starts_with(root) || root.starts_with(path);
    overlaps(&receipt.original_path)
        || overlaps(&receipt.target.path)
        || match &receipt.change {
            FileChange::Trashed(item) => overlaps(&item.trash_path),
            FileChange::Restored(path) => overlaps(path),
            FileChange::Removed => false,
        }
}

#[test]
fn receipt_overlaps_both_sides_and_descendants_of_a_repair() {
    use fs_index::{EntryId, GlobalEntryId};
    use fs_macos::actions::{Target, TrashedItem};

    let mut receipt = FileReceipt {
        key: GlobalEntryId {
            volume: VolumeId(1),
            entry: EntryId(4),
        },
        instance: 1,
        target: Target {
            path: "/staged/package".into(),
            device: 1,
            inode: 9,
            created: 1,
        },
        original_path: "/project/build".into(),
        change: FileChange::Removed,
    };
    for root in [
        "/project",
        "/project/build",
        "/project/build/lib",
        "/staged",
        "/staged/package/lib",
    ] {
        assert!(overlaps_repair(Path::new(root), &receipt));
    }
    assert!(!overlaps_repair(Path::new("/project/build2"), &receipt));
    receipt.change = FileChange::Restored("/restored/package".into());
    assert!(overlaps_repair(Path::new("/restored"), &receipt));
    receipt.change = FileChange::Trashed(TrashedItem {
        original_path: receipt.original_path.clone(),
        trash_path: "/trash/package".into(),
        inode: 9,
        device: 1,
        created: 1,
    });
    assert!(overlaps_repair(Path::new("/trash"), &receipt));
    assert!(!overlaps_repair(Path::new("/other"), &receipt));
}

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

    pub(in crate::engine) fn apply_receipts(
        &mut self,
        receipts: Vec<FileReceipt>,
        search: &mut Refresh,
        disk: &mut Refresh,
    ) {
        // Preserve command order within each volume, but publish a single index
        // revision for each batch of acknowledged operations.
        let mut batches: std::collections::BTreeMap<VolumeId, Vec<FileReceipt>> =
            std::collections::BTreeMap::new();
        for receipt in receipts {
            batches.entry(receipt.key.volume).or_default().push(receipt);
        }
        for (id, batch) in batches {
            let Some(volume) = self.activity.volumes.get(&id) else {
                continue;
            };
            let active = volume.active.as_ref().map(|job| job.path.clone());
            let mut restart = false;
            let mut delta = Delta::default();
            let mut errors = Vec::new();
            let result = self.write(id, &mut delta, false, |c| {
                c.index.begin_batch();
                for receipt in batch {
                    if receipt.instance != c.index.revision().0
                        || !c.matches_receipt(
                            receipt.key.entry,
                            &receipt.original_path,
                            &receipt.target,
                        )
                    {
                        continue;
                    }
                    if !restart {
                        restart = active
                            .as_deref()
                            .is_some_and(|root| overlaps_repair(root, &receipt));
                    }
                    match receipt.change {
                        FileChange::Trashed(item) => {
                            c.mark_trashed(item);
                        }
                        FileChange::Restored(path) => {
                            if let Err(err) =
                                c.restore_trashed_in_place(&receipt.original_path, &path)
                            {
                                errors.push(err);
                            }
                        }
                        FileChange::Removed => {
                            c.remove_trashed_in_place(&receipt.original_path);
                        }
                    }
                }
                c.index.finish_batch();
                Ok(())
            });
            if let Err(err) = result {
                self.failure(id, &err);
            }
            for error in errors {
                self.failure(id, &error);
            }
            let volume = self
                .activity
                .volumes
                .get_mut(&id)
                .expect("installed volume");
            // Receipts bypass journal replay. Buffered pages can still contain
            // the old directory tree, including entries the user just removed.
            if restart && let Some(job) = volume.active.take() {
                self.activity.retiring.push((id, job.stream.cancel()));
                let c = self.catalog.read().expect("catalog");
                let coordinator = &c.volumes[&id].coordinator;
                volume
                    .queue
                    .enqueue(coordinator.repair(job.path, "gap"), Instant::now());
            }
            volume.include_edits(&delta);
            self.update_views(&delta, search, disk);
            self.paint_refresh.expedite();
            // FSEvents may have already applied this exact change. Bring forward
            // that outstanding publication but don't rerun a settled query.
            if self.filter.enabled.contains(&id) {
                search.expedite();
            }
            if self.disk.as_ref().is_some_and(|r| r.volume == id) {
                disk.expedite();
            }
        }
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
                        let repaint = c.reconcile_rows(id);
                        if repaint && self.visible() {
                            self.ctx.request_repaint();
                        }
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
            self.paint_refresh.dirty = true;
        }
        any_changed
    }
}
