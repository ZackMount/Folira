mod activity;
mod checkpoint;
mod mutations;

pub(super) use activity::{Activity, Metrics};

use super::{Notice, Refresh, State, Worker};
use activity::{Active, CHECKPOINT, Delta, MIN_CHANGES, REPLAY_LIMIT, Volume, joined};
use anyhow::Result;
use fs_events::RawFsEvent;
use fs_index::VolumeId;
use fs_macos::coordinator::{IndexCoordinator, Ready, Repair};
use serde_json::json;
use std::{
    io,
    sync::atomic::Ordering::Relaxed,
    time::{Duration, Instant},
};

impl Worker {
    // Do not let the journal cursor pass a pending repair. If shutdown interrupts
    // a walk the last on-disk checkpoint remains the replay boundary.
    pub(super) fn stop(mut self) -> Result<()> {
        let mut failures = vec![];
        if let Err(e) = self.flush_trash() {
            failures.push(e.to_string());
        }
        for (id, mut volume) in std::mem::take(&mut self.activity.volumes) {
            self.log.debug(|| {
                let stats = volume.inbox.stats();
                json!({"event":"journal_summary","volume":id.0,"overflows":stats.overflows,
                       "callbacks":stats.callbacks,"max_callback_us":stats.longest_us})
            });
            if volume.settled() {
                if let Err(e) = self.save_if_changed(id, &volume) {
                    failures.push(e.to_string());
                }
            } else {
                self.activity.cancel(id, &mut volume);
            }
        }
        // Cancellation closes the scan pipe. A syscall already in the kernel
        // can outlive it (for example, a macOS data-access prompt on open).
        // Detached repair threads only read the filesystem and cannot publish.
        for (id, job) in self.activity.retiring {
            if job.is_finished() {
                if let Err(e) = joined(job) {
                    failures.push(e.to_string());
                }
            } else {
                self.log
                    .info(|| json!({"event":"repair_cancelled_on_exit","volume":id.0}));
            }
        }
        anyhow::ensure!(failures.is_empty(), "{}", failures.join(", "));
        Ok(())
    }

    pub(super) fn failure(&self, id: VolumeId, e: &dyn std::fmt::Display) {
        self.log
            .info(|| json!({"event":"sync_error","volume":id.0,"error":e.to_string()}));
        self.notify(Notice::Error(format!("volume {}: {e}", id.0)));
    }

    fn scoped_query(&self) -> bool {
        !matches!(self.filter.state.scope, crate::unified::Scope::Global)
    }

    fn search_affected(
        &self,
        old: fs_index::sort::Changes,
        columns: fs_index::sort::Changes,
    ) -> bool {
        let sort_affected = match self.filter.state.sort {
            fs_query::SearchSort::Column(col, _) => columns.affects(old, col),
            fs_query::SearchSort::Relevance => columns.entries != old.entries,
        };
        self.scoped_query()
            || sort_affected
            || self
                .query
                .as_ref()
                .is_some_and(|q| q.affected(old, columns))
    }

    fn paint_changes(&self, id: VolumeId, delta: &mut Delta, immediate: bool, metadata: bool) {
        if immediate && self.presentation == ui_kit::macos::Presentation::Active && self.visible() {
            self.ctx.request_repaint();
        } else if immediate || (metadata && self.filter.enabled.contains(&id)) {
            // Size and date labels may change without affecting filtering or sort.
            // Share the volume repaint timer instead of enqueuing another search.
            delta.mark(Delta::PAINT, true);
        }
    }

    fn write<T>(
        &self,
        id: VolumeId,
        delta: &mut Delta,
        repair: bool,
        edit: impl FnOnce(&mut IndexCoordinator) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut catalog = self.catalog.write().expect("catalog");
        let start = Instant::now();
        let c = &mut catalog
            .volumes
            .get_mut(&id)
            .expect("installed volume")
            .coordinator;
        let old = c.index.changes();
        let before_edits = c.index.edits();
        let before_trash = c.index.trash_epoch();
        let before_registry = c.trash_registry_revision();
        let state = c.state;
        let errors = c.local_errors;
        let denied_before = c.denied_events;
        let previous_totals =
            (self.panels & 4 != 0).then(|| c.index.totals(fs_index::EntryId::ROOT));
        let result = edit(c);
        delta.mark(
            Delta::PAINT,
            c.denied_events != denied_before
                || previous_totals
                    .is_some_and(|before| before != c.index.totals(fs_index::EntryId::ROOT)),
        );
        let columns = c.index.changes();
        let edits = c.index.edits() - before_edits;
        let changed = edits != 0;
        let trash_changed = c.index.trash_epoch() != before_trash;
        let registry_changed = c.trash_registry_revision() != before_registry;
        let transition = (state != c.state).then_some(c.state);
        let error = (errors != c.local_errors).then(|| (c.local_errors, c.last_denial.clone()));
        let mut events = c.take_events();
        if changed {
            catalog.epoch += 1;
        }
        let refresh = self.filter.enabled.contains(&id)
            && ((changed && self.search_affected(old, columns))
                || (trash_changed
                    && self
                        .query
                        .as_ref()
                        .is_some_and(fs_query::parser::Query::depends_on_trash))
                || transition == Some(State::NeedsRescan)
                || (self.scoped_query() && error.is_some()));
        if transition.is_some() || error.is_some() {
            catalog.resolution.incomplete =
                (matches!(catalog.published.state.scope, crate::unified::Scope::Global)
                    && catalog.published.enabled.len() != catalog.resolution.bindings.len())
                    || catalog.resolution.bindings.iter().any(|b| {
                        catalog.volumes.get(&b.volume).is_none_or(|l| {
                            !l.coordinator.complete() || l.coordinator.state != State::Live
                        })
                    });
        }
        catalog.result_dirty |= refresh;
        let compacted = changed && catalog.reconcile_rows(id);
        drop(catalog);
        self.paint_changes(id, delta, compacted || trash_changed, changed && !refresh);
        let elapsed = start.elapsed().as_micros() as u64;
        if repair {
            self.metrics.max_slice_us.fetch_max(elapsed, Relaxed);
        } else {
            self.metrics.max_write_us.fetch_max(elapsed, Relaxed);
        }
        delta.mark(Delta::TRASH, registry_changed);
        delta.mark(Delta::SEARCH, refresh);
        if changed {
            delta.changed += edits;
            delta.mark(
                Delta::DISK,
                self.disk.as_ref().is_some_and(|r| r.volume == id),
            );
        }
        if let Some(state) = transition {
            self.log
                .info(|| json!({"event":"state","volume":id.0,"state":format!("{state:?}")}));
        }
        if let Some((count, path)) = error {
            self.log.info(||{
                let catalog=self.catalog.read().expect("catalog");
                let sample=catalog.volumes[&id].coordinator.scan_errors.last().map(|(p,e)|format!("{}: {e}",p.display()));
                json!({"event":"partial","volume":id.0,"errors":count,"last_denial":path.map(|p|p.display().to_string()),"sample":sample})
            });
        }
        if elapsed >= 5000 {
            self.log
                .info(|| json!({"event":"slow_commit","volume":id.0,"repair":repair,"us":elapsed}));
        }
        delta.filter_maintenance(&self.home, &mut events, repair, edits, |path| {
            self.owns_snapshot(path)
        });
        self.feed.publish(events.0, events.1);
        result
    }

    pub(super) fn pump(&mut self, search: &mut Refresh, disk: &mut Refresh) -> bool {
        let mut more = false;
        let mut i = 0;
        while i < self.activity.retiring.len() {
            if self.activity.retiring[i].1.is_finished() {
                let (id, job) = self.activity.retiring.swap_remove(i);
                if let Err(e) = joined(job) {
                    self.failure(id, &e);
                }
            } else {
                i += 1;
            }
        }
        let mut ids: Vec<_> = self.activity.volumes.keys().copied().collect();
        if let Some(last) = self.activity.last_started {
            let first = ids.partition_point(|id| *id <= last);
            ids.rotate_left(first);
        }
        for id in ids {
            let mut volume = self.activity.volumes.remove(&id).expect("scheduled volume");
            let mut delta = Delta::default();
            match self.service(id, &mut volume, &mut delta) {
                Ok(work) => more |= work,
                Err(e) => {
                    self.failure(id, &e);
                    self.activity.cancel(id, &mut volume);
                    let catalog = self.catalog.read().expect("catalog");
                    let loaded = &catalog.volumes[&id];
                    let c = &loaded.coordinator;
                    if c.state == State::NeedsRescan {
                        search.dirty |= self.filter.enabled.contains(&id);
                        let cache = loaded.cache.clone();
                        drop(catalog);
                        let watch = self
                            .catalog
                            .write()
                            .expect("catalog")
                            .volumes
                            .get_mut(&id)
                            .expect("installed volume")
                            .coordinator
                            .detach_watch();
                        drop(watch);
                        if let Err(error) = std::fs::remove_file(cache)
                            && error.kind() != io::ErrorKind::NotFound
                        {
                            self.failure(id, &error);
                        }
                        continue;
                    }
                    // One covering reconciliation repairs any partially applied page.
                    // A second failure keeps the older checkpoint until manual recovery.
                    if !volume.failed {
                        volume.failed = true;
                        volume.queue.enqueue(
                            c.repair(c.index.volume.mount.clone(), "reconcile"),
                            Instant::now(),
                        );
                    }
                    more |= volume.inbox.pending() || !volume.replay.is_empty();
                }
            }
            if volume.finish_inspection() {
                self.ctx.request_repaint();
            }
            if delta.changed > 0 {
                let replacement = self.catalog.read().expect("catalog").volumes[&id]
                    .index()
                    .pending_compaction();
                if let Some(replacement) = replacement {
                    let old = self
                        .catalog
                        .write()
                        .expect("catalog")
                        .volumes
                        .get_mut(&id)
                        .expect("installed volume")
                        .coordinator
                        .index
                        .install_compaction(replacement);
                    drop(old);
                }
            }
            self.update_views(&delta, search, disk);
            volume.include_edits(&delta);
            self.activity.volumes.insert(id, volume);
        }
        more
    }

    fn update_views(&mut self, delta: &Delta, search: &mut Refresh, disk: &mut Refresh) {
        if delta.has(Delta::TRASH) {
            self.trash_write.get_or_insert_with(Instant::now);
        }
        self.paint_refresh.dirty |= delta.has(Delta::PAINT);
        search.dirty |= delta.has(Delta::SEARCH);
        disk.dirty |= delta.has(Delta::DISK);
    }

    fn service(&mut self, id: VolumeId, v: &mut Volume, delta: &mut Delta) -> Result<bool> {
        let start = Instant::now();
        let mut received = false;
        while start.elapsed() < Duration::from_millis(4) {
            let batch = if v.active.is_none() && !v.replay.is_empty() {
                v.replay.drain(..v.replay.len().min(128)).collect()
            } else if v.inbox.pending() {
                v.inbox.receive(Duration::ZERO)?
            } else {
                break;
            };
            received = true;
            self.ingest(id, v, batch, delta)?;
        }
        let mut more = v.inbox.pending();
        let was_active = v.active.is_some();
        if let Some(active) = &mut v.active {
            let budget = Instant::now();
            loop {
                match active.stream.ready() {
                    Ready::Waiting => break,
                    Ready::Finished => {
                        let done = v.active.take().expect("finished scan");
                        done.stream.finish()?;
                        self.metrics.finished.fetch_add(1, Relaxed);
                        if done.path
                            == self.catalog.read().expect("catalog").volumes[&id]
                                .index()
                                .volume
                                .mount
                        {
                            v.failed = false;
                        }
                        v.queue.completed(&done.path, Instant::now());
                        self.log.info(|| {
                            let catalog=self.catalog.read().expect("catalog");
                            let c=&catalog.volumes[&id].coordinator;
                            json!({
                                "event":"repair_done","volume":id.0,"path":done.path.display().to_string(),
                                "elapsed_ms":done.start.elapsed().as_millis(),
                                "volume_errors":c.local_errors,"volume_vanished":c.vanished,
                                "max_commit_us":self.metrics.max_slice_us.load(Relaxed)
                            })
                        });
                        break;
                    }
                    Ready::Slice => {
                        let owners = active.stream.resolve_links(
                            &self.catalog.read().expect("catalog").volumes[&id].coordinator,
                        );
                        if self.write(id, delta, true, |c| {
                            active.stream.commit_prepared(c, owners)
                        })? {
                            active.stream.advance();
                        }
                        if budget.elapsed() >= Duration::from_millis(5) {
                            more = true;
                            break;
                        }
                    }
                }
            }
        }
        if !was_active
            && v.active.is_none()
            && v.replay.is_empty()
            && self.activity.available(id)
            && let Some(pending) = v.queue.take(Instant::now())
        {
            let path = pending.repair.path.clone();
            self.log.info(||json!({"event":"repair_start","volume":id.0,"path":path.display().to_string(),"reason":pending.repair.reason,"merged":pending.merged,"profile":"background"}));
            let stream = pending.repair.start(self.wake.clone())?;
            self.activity.last_started = Some(id);
            self.metrics.repairs.fetch_add(1, Relaxed);
            v.active = Some(Active {
                path,
                stream,
                start: Instant::now(),
            });
        }
        if v.settled() && self.settle(id, v, delta)? {
            more = true;
        }
        if received {
            let stats = v.inbox.stats();
            if stats.overflows != v.overflows {
                self.log.info(||json!({"event":"overflow","volume":id.0,"total":stats.overflows,"callbacks":stats.callbacks,"max_callback_us":stats.longest_us}));
                v.overflows = stats.overflows;
            }
        }
        Ok(more || v.active.is_none() && !v.replay.is_empty())
    }

    fn settle(&self, id: VolumeId, v: &mut Volume, delta: &mut Delta) -> Result<bool> {
        let live = {
            let catalog = self.catalog.read().expect("catalog");
            let c = &catalog.volumes[&id].coordinator;
            let live = c.state == State::Live;
            let deferred = c.has_deferred_events();
            let advance = v.cursor > c.index.last_fsevent_id;
            drop(catalog);
            if deferred && self.write(id, delta, true, |c| Ok(c.finish_events()))? {
                return Ok(true);
            }
            if advance {
                self.catalog
                    .write()
                    .expect("catalog")
                    .volumes
                    .get_mut(&id)
                    .expect("volume")
                    .coordinator
                    .index
                    .last_fsevent_id = v.cursor;
            }
            live
        };
        if v.changes >= MIN_CHANGES && v.saved.elapsed() >= CHECKPOINT {
            if live {
                match self.checkpoint(id, "periodic") {
                    Ok(Some(saved)) => {
                        v.record_checkpoint(saved);
                        // The new image includes this batch, too.
                        delta.checkpointed = true;
                    }
                    Ok(None) => (),
                    Err(e) => self.failure(id, &e),
                }
            }
            v.saved = Instant::now();
        }
        Ok(false)
    }

    fn ingest(
        &mut self,
        id: VolumeId,
        v: &mut Volume,
        batch: Vec<RawFsEvent>,
        delta: &mut Delta,
    ) -> Result<()> {
        let mut direct = vec![];
        {
            let catalog = self.catalog.read().expect("catalog");
            let c = &catalog.volumes[&id].coordinator;
            for event in batch {
                v.cursor = v.cursor.max(event.id);
                if let Some(active) = &mut v.active
                    && event.flags & (8 | 16 | 32) == 0
                {
                    let path = c.visible_path(&event.path);
                    if path.starts_with(&active.path) && event.flags & 7 != 0 {
                        // Coalesced gaps bypass the normal probe path, so apply the
                        // same coverage policy before scheduling an ancestor recheck.
                        if c.covers(&path) {
                            v.queue
                                .enqueue(c.repair(active.path.clone(), "gap"), Instant::now());
                        }
                        continue;
                    }
                    if path.starts_with(&active.path) || active.path.starts_with(&path) {
                        if active.path != path
                            && active.path.starts_with(&path)
                            && event.flags & 7 != 0
                        {
                            direct.push(event);
                            continue;
                        }
                        if path.starts_with(&active.path)
                            && active.stream.accept_file(c, &path, event.flags)
                        {
                            direct.push(event);
                            continue;
                        }
                        if v.replay.len() >= REPLAY_LIMIT {
                            v.replay.clear();
                            v.queue.enqueue(
                                c.repair(c.index.volume.mount.clone(), "gap"),
                                Instant::now(),
                            );
                        }
                        v.replay.push_back(event);
                        continue;
                    }
                }
                direct.push(event);
            }
        }
        if direct.is_empty() {
            return Ok(());
        }
        let plan = self.catalog.read().expect("catalog").volumes[&id]
            .coordinator
            .plan(&direct);
        if plan.is_empty() {
            return Ok(());
        }
        let observations = plan
            .into_iter()
            .map(fs_macos::coordinator::Probe::inspect)
            .collect::<io::Result<Vec<_>>>()?;
        let owners = self.catalog.read().expect("catalog").volumes[&id]
            .coordinator
            .resolve_hardlinks(&observations);
        let requests = self.write(id, delta, false, |c| {
            c.commit_prepared(observations, owners)
        })?;
        for repair in requests {
            self.enqueue(id, v, repair);
        }
        Ok(())
    }

    fn enqueue(&mut self, id: VolumeId, v: &mut Volume, repair: Repair) {
        let repair = if v.queue.full() {
            let catalog = self.catalog.read().expect("catalog");
            let c = &catalog.volumes[&id].coordinator;
            c.repair(c.index.volume.mount.clone(), "gap")
        } else {
            repair
        };
        if v.active
            .as_ref()
            .is_some_and(|a| a.path.starts_with(&repair.path) && a.path != repair.path)
        {
            self.activity.cancel(id, v);
        }
        v.queue.enqueue(repair, Instant::now());
    }
}

#[cfg(test)]
impl Worker {
    pub(super) fn inject_gap(&mut self, id: VolumeId) {
        let catalog = self.catalog.read().expect("catalog");
        let c = &catalog.volumes[&id].coordinator;
        let v = self.activity.volumes.get_mut(&id).unwrap();
        v.queue.enqueue(
            c.repair(c.index.volume.mount.clone(), "gap"),
            Instant::now(),
        );
    }
}
