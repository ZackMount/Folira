use super::{Loaded, Notice, Refresh, State, Worker, schedule::Schedule};
use anyhow::Result;
use fs_events::RawFsEvent;
use fs_index::VolumeId;
use fs_macos::{
    coordinator::{IndexCoordinator, Ready, Repair, RepairStream},
    fsevents::Inbox,
};
use serde_json::json;
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    thread::JoinHandle,
    time::{Duration, Instant},
};

const MAX_SCANS: usize = 2;
const CHECKPOINT: Duration = Duration::from_secs(600);
const MIN_CHANGES: u64 = 500;
const REPLAY_LIMIT: usize = 8192;
#[derive(Default)]
pub(super) struct Metrics {
    pub searches: AtomicU64,
    pub projects: AtomicU64,
    pub finished: AtomicU64,
    pub repairs: AtomicU64,
    pub max_write_us: AtomicU64,
    pub max_slice_us: AtomicU64,
    pub checkpoints: AtomicU64,
}
struct Active {
    path: PathBuf,
    stream: RepairStream,
    start: Instant,
}
struct Volume {
    inbox: Inbox,
    queue: Schedule,
    active: Option<Active>,
    replay: VecDeque<RawFsEvent>,
    cursor: u64,
    changes: u64,
    saved: Instant,
    overflows: u64,
    failed: bool,
}
impl Volume {
    fn settled(&self) -> bool {
        self.active.is_none()
            && self.queue.empty()
            && self.replay.is_empty()
            && !self.failed
            && !self.inbox.pending()
    }
}
#[derive(Default)]
pub(super) struct Activity {
    volumes: BTreeMap<VolumeId, Volume>,
    last_started: Option<VolumeId>,
    retiring: Vec<(VolumeId, JoinHandle<io::Result<()>>)>,
}
impl Activity {
    pub fn install(&mut self, id: VolumeId, loaded: &Loaded) {
        self.remove(id);
        self.volumes.insert(
            id,
            Volume {
                inbox: loaded.coordinator.inbox(),
                queue: Schedule::default(),
                active: None,
                replay: VecDeque::new(),
                cursor: loaded.index().last_fsevent_id,
                changes: 0,
                saved: Instant::now(),
                overflows: 0,
                failed: false,
            },
        );
    }
    pub fn remove(&mut self, id: VolumeId) {
        if let Some(mut volume) = self.volumes.remove(&id) {
            self.cancel(id, &mut volume);
        }
    }
    fn cancel(&mut self, id: VolumeId, v: &mut Volume) {
        if let Some(active) = v.active.take() {
            self.retiring.push((id, active.stream.cancel()));
        }
    }
    fn available(&self, id: VolumeId) -> bool {
        self.retiring.len() + self.volumes.values().filter(|v| v.active.is_some()).count()
            < MAX_SCANS
            && !self.retiring.iter().any(|(old, _)| *old == id)
    }
    pub fn delay(&self, now: Instant) -> Option<Duration> {
        let mut delay = (!self.retiring.is_empty()).then_some(Duration::from_millis(100));
        for (&id, v) in &self.volumes {
            let next = if v.active.is_none() && self.available(id) && !v.queue.empty() {
                v.queue.delay(now)
            } else if v.settled() && v.changes >= MIN_CHANGES {
                Some(CHECKPOINT.saturating_sub(now.duration_since(v.saved)))
            } else {
                None
            };
            delay = delay.into_iter().chain(next).min();
        }
        delay
    }
}
fn joined(job: JoinHandle<io::Result<()>>) -> Result<()> {
    match job
        .join()
        .map_err(|_| anyhow::anyhow!("repair thread panicked"))?
    {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(()),
        Err(e) => Err(e.into()),
    }
}
struct Delta {
    search: bool,
    disk: bool,
    volumes: bool,
    changed: u64,
}
impl Worker {
    // Do not let the journal cursor pass a pending repair. If shutdown interrupts
    // a walk the last on-disk checkpoint remains the replay boundary.
    pub(super) fn stop(mut self) -> Result<()> {
        let mut failures = vec![];
        for (id, mut volume) in std::mem::take(&mut self.activity.volumes) {
            self.log.debug(|| {
                let stats = volume.inbox.stats();
                json!({"event":"journal_summary","volume":id.0,"overflows":stats.overflows,
                       "callbacks":stats.callbacks,"max_callback_us":stats.longest_us})
            });
            if volume.settled() {
                if let Err(e) = self.checkpoint(id, "shutdown") {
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
    pub(super) fn checkpoint(&self, id: VolumeId, reason: &str) -> Result<()> {
        let start = Instant::now();
        let cache = {
            let catalog = self.catalog.read().expect("catalog");
            let loaded = &catalog.volumes[&id];
            if loaded.coordinator.state == State::NeedsRescan || loaded.index().last_fsevent_id == 0
            {
                return Ok(());
            }
            loaded.cache.clone()
        };
        std::fs::create_dir_all(cache.parent().expect("snapshot directory"))?;
        let snapshot = fs_index::snapshot::SnapshotFile::create(&cache)?;
        let cursor = {
            let catalog = self.catalog.read().expect("catalog");
            let index = catalog.volumes[&id].index();
            index.encode_snapshot(&snapshot)?;
            index.last_fsevent_id
        };
        let result = snapshot.commit();
        self.log.info(||json!({"event":"checkpoint","reason":reason,"volume":id.0,"cursor":cursor,"elapsed_ms":start.elapsed().as_millis(),"error":result.as_ref().err().map(ToString::to_string)}));
        result?;
        self.metrics.checkpoints.fetch_add(1, Relaxed);
        Ok(())
    }
    pub(super) fn failure(&self, id: VolumeId, e: &dyn std::fmt::Display) {
        self.log
            .info(|| json!({"event":"sync_error","volume":id.0,"error":e.to_string()}));
        self.notify(Notice::Error(format!("volume {}: {e}", id.0)));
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
        let state = c.state;
        let errors = c.local_errors;
        let previous_totals =
            (self.panels & 4 != 0).then(|| c.index.totals(fs_index::EntryId::ROOT));
        let result = edit(c);
        delta.volumes |=
            previous_totals.is_some_and(|before| before != c.index.totals(fs_index::EntryId::ROOT));
        let columns = c.index.changes();
        let edits = c.index.edits() - before_edits;
        let changed = edits != 0;
        let transition = (state != c.state).then_some(c.state);
        let error = (errors != c.local_errors).then(|| (c.local_errors, c.last_denial.clone()));
        let events = c.take_events();
        if changed {
            catalog.epoch += 1;
        }
        drop(catalog);
        let elapsed = start.elapsed().as_micros() as u64;
        if repair {
            self.metrics.max_slice_us.fetch_max(elapsed, Relaxed);
        } else {
            self.metrics.max_write_us.fetch_max(elapsed, Relaxed);
        }
        if changed {
            delta.changed += edits;
            delta.disk |= self.disk.as_ref().is_some_and(|r| r.volume == id);
            delta.search |= self.filter.enabled.contains(&id)
                && (columns.affects(old, self.filter.column)
                    || self
                        .query
                        .as_ref()
                        .is_some_and(|q| q.affected(old, columns)));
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
            let mut delta = Delta {
                search: false,
                disk: false,
                volumes: false,
                changed: 0,
            };
            match self.service(id, &mut volume, &mut delta) {
                Ok(work) => more |= work,
                Err(e) => {
                    self.failure(id, &e);
                    self.activity.cancel(id, &mut volume);
                    let catalog = self.catalog.read().expect("catalog");
                    let loaded = &catalog.volumes[&id];
                    let c = &loaded.coordinator;
                    if c.state == State::NeedsRescan {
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
            self.volumes_refresh.dirty |= delta.volumes;
            search.dirty |= delta.search;
            disk.dirty |= delta.disk;
            volume.changes += delta.changed;
            self.activity.volumes.insert(id, volume);
        }
        more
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
                    Ok(()) => v.changes = 0,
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
#[cfg(test)]
impl Activity {
    pub(super) fn checkpoint_due(&mut self, id: VolumeId) {
        let v = self.volumes.get_mut(&id).unwrap();
        v.saved = Instant::now().checked_sub(CHECKPOINT).unwrap();
        v.changes = MIN_CHANGES;
    }
}
