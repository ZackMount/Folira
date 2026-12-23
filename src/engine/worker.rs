use super::{
    Arc, Atomic, Duration, IndexTarget, Instant, MOUNT_POLL_INTERVAL, Notice, Ordering, Projection,
    Receiver, Refresh, Result, Rows, Task, Worker, json, mounts_changed, parser,
};
use ui_kit::macos::Presentation;
#[derive(Default, Clone, Copy)]
struct Cycle(u8);
impl Cycle {
    const QUERY: u8 = 1;
    const DISK: u8 = 2;
    const PUMP: u8 = 4;
    const MOUNTS: u8 = 8;
    fn publications(self, panels: u8, search: &Refresh, disk: &Refresh) -> (bool, bool) {
        let now = Instant::now();
        let interval = super::REFRESH_COALESCE;
        let query_due =
            panels & Self::QUERY != 0 && search.due_after(now, self.has(Self::QUERY), interval);
        let disk_due =
            panels & Self::DISK != 0 && disk.due_after(now, self.has(Self::DISK), interval);
        // Coalesce passive publications on one index revision. Explicit input
        // still wakes only its own view.
        if !self.has(Self::QUERY | Self::DISK) && (query_due || disk_due) {
            (
                search.dirty && panels & Self::QUERY != 0,
                disk.dirty && panels & Self::DISK != 0,
            )
        } else {
            (query_due, disk_due)
        }
    }
    fn set(&mut self, bit: u8) {
        self.0 |= bit;
    }
    fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }
}
impl Worker {
    pub(super) fn notify(&self, n: Notice) {
        if self.send.send(n).is_err() {
            eprintln!("desktop receiver closed");
        }
        if self.background_notices.load(Atomic::Acquire)
            || (self.presentation == Presentation::Active && self.ui_visible.load(Atomic::Acquire))
        {
            self.ctx
                .request_repaint_after(crate::engine::BACKGROUND_REPAINT);
        }
    }
    fn discover_mounts(&mut self) {
        let mounts = match &self.target {
            IndexTarget::Paused => Ok(Vec::new()),
            IndexTarget::FullDisk => fs_macos::volumes::mounted(),
            IndexTarget::Scoped(roots) => Ok(roots
                .iter()
                .map(|p| {
                    fs_macos::volumes::inspect(p).unwrap_or_else(|_| fs_macos::volumes::Mount {
                        path: p.clone(),
                        total: 0,
                        available: 0,
                        device: 0,
                        fs_type: String::new(),
                        read_only: false,
                    })
                })
                .collect()),
        };
        match mounts {
            Ok(list) => {
                let changed = self
                    .last_mounts
                    .as_deref()
                    .is_none_or(|prev| mounts_changed(prev, &list));
                if changed {
                    self.last_mounts = Some(list.clone());
                    self.notify(Notice::Mounts(Ok(list)));
                }
            }
            Err(err) => {
                self.last_mounts = None;
                self.notify(Notice::Mounts(Err(err)));
            }
        }
    }
    fn next_wait(
        &self,
        active: bool,
        pump_more: bool,
        discovery: Option<Instant>,
        search_refresh: &Refresh,
        disk_refresh: &Refresh,
    ) -> Option<Duration> {
        if pump_more {
            return Some(Duration::from_millis(16));
        }
        if !active {
            // Inactive or occluded: zero periodic timer wakeups and zero GPU repaints.
            // FSEvents still wake `rx.recv()` via `Task::Wake` to keep the in-memory index fresh,
            // and returning to `Presentation::Active` publishes any dirty deltas in one frame.
            return None;
        }
        let now = Instant::now();
        let mut soonest = discovery.map_or(Duration::ZERO, |last| {
            MOUNT_POLL_INTERVAL.saturating_sub(now.duration_since(last))
        });
        let interval = super::REFRESH_COALESCE;
        for rem in [
            (self.panels & 4 != 0)
                .then(|| self.volumes_refresh.remaining(now, interval))
                .flatten(),
            (self.panels & Cycle::QUERY != 0)
                .then(|| search_refresh.remaining(now, interval))
                .flatten(),
            (self.panels & Cycle::QUERY != 0)
                .then(|| {
                    self.query_deadline
                        .map(|deadline| deadline.saturating_duration_since(now))
                })
                .flatten(),
            (self.panels & Cycle::DISK != 0)
                .then(|| disk_refresh.remaining(now, interval))
                .flatten(),
        ]
        .into_iter()
        .flatten()
        {
            soonest = soonest.min(rem);
        }
        Some(soonest)
    }
    fn handle_time_changed(&mut self, cycle: &mut Cycle) {
        if self
            .query
            .as_ref()
            .is_some_and(parser::Query::is_time_dependent)
        {
            self.query_deadline = Some(Instant::now());
            if self.presentation == Presentation::Active
                && self.ui_visible.load(Atomic::Acquire)
                && self.panels & Cycle::QUERY != 0
            {
                cycle.set(Cycle::QUERY);
            }
        }
    }
    fn handle_visible(
        &mut self,
        state: Presentation,
        discovery: Option<Instant>,
        search_refresh: &Refresh,
        disk_refresh: &Refresh,
        cycle: &mut Cycle,
    ) {
        let before = self.presentation;
        self.presentation = state;
        self.log
            .debug(|| json!({"event":"presentation","state":format!("{state:?}")}));
        if state != Presentation::Occluded
            && (before == Presentation::Occluded || state == Presentation::Active)
        {
            cycle.set(Cycle::PUMP);
            if search_refresh.dirty || self.query_is_stale() {
                cycle.set(Cycle::QUERY);
            }
            if disk_refresh.dirty {
                cycle.set(Cycle::DISK);
            }
            if discovery.is_some_and(|last| last.elapsed() >= Duration::from_secs(5)) {
                cycle.set(Cycle::MOUNTS);
            }
        }
    }
    fn handle_task(
        &mut self,
        task: Task,
        discovery: Option<Instant>,
        search_refresh: &Refresh,
        disk_refresh: &Refresh,
        cycle: &mut Cycle,
    ) -> bool {
        match task {
            #[cfg(test)]
            Task::Gap(id, queued) => {
                self.inject_gap(id);
                queued.send(()).expect("test waiting for dispatch");
            }
            #[cfg(test)]
            Task::CheckpointDue(id) => self.activity.checkpoint_due(id),
            Task::Stop => return false,
            Task::PolicyApplied(revision) => {
                self.catalog.write().expect("catalog").policy = revision;
            }
            Task::Wake => cycle.set(Cycle::PUMP),
            Task::RefreshMounts => cycle.set(Cycle::MOUNTS),
            Task::TimeChanged => self.handle_time_changed(cycle),
            Task::Panels(mask) => {
                cycle.set((mask & !self.panels) & (Cycle::QUERY | Cycle::DISK));
                self.panels = mask;
                if mask & Cycle::QUERY != 0 && self.query_is_stale() {
                    cycle.set(Cycle::QUERY);
                }
            }
            Task::Visible(state) => {
                self.handle_visible(state, discovery, search_refresh, disk_refresh, cycle);
            }
            Task::Query(f, t) => {
                self.filter = *f;
                self.ticket = t;
                cycle.set(Cycle::QUERY);
            }
            Task::Disk(r) => {
                self.disk = r;
                cycle.set(Cycle::DISK);
            }
            Task::Remove(id) => {
                self.activity.remove(id);
                let mut c = self.catalog.write().expect("catalog");
                let removed = c.volumes.remove(&id);
                c.epoch += 1;
                c.rows_pending = true;
                drop(c);
                drop(removed);
                cycle.set(Cycle::QUERY | Cycle::DISK);
            }
            Task::SetTarget(target) => {
                if self.target != target {
                    self.target = target;
                    self.last_mounts = None;
                    cycle.set(Cycle::MOUNTS);
                }
            }
            Task::UpdateExclusions {
                excluded,
                scope,
                home,
                scoped,
            } => {
                if self.apply_exclusions_incremental(&excluded, &scope, &home, scoped) {
                    cycle.set(Cycle::PUMP | Cycle::QUERY | Cycle::DISK);
                }
            }
            Task::MarkTrashed(items) => {
                if self.apply_mark_trashed(items) {
                    cycle.set(Cycle::QUERY);
                }
            }
            Task::RestoreTrashed(items) => {
                if self.apply_restore_trashed(items) {
                    cycle.set(Cycle::QUERY | Cycle::DISK);
                }
            }
            Task::RemoveTrashed(items) => {
                if self.apply_remove_trashed(items) {
                    cycle.set(Cycle::QUERY | Cycle::DISK);
                }
            }
            Task::ReconcileItem(item, ready) => self.reconcile_item(item, ready),
            Task::Load(_, progress, _) if progress.cancelled.load(Atomic::Relaxed) => (),
            Task::Load(id, _, Err(e)) => {
                self.notify(Notice::Failed(id, super::VolumeFailure::from_error(&e)));
            }
            Task::Load(id, _, Ok(v)) => self.install_loaded(id, v, cycle),
        }
        true
    }
    fn install_loaded(
        &mut self,
        id: fs_index::VolumeId,
        mut v: Box<super::Loaded>,
        cycle: &mut Cycle,
    ) {
        v.coordinator.index.defer_compaction();
        v.coordinator.index.defer_sort_drop();
        let cold = v.cold;
        self.activity.install(id, &v);
        self.log
            .info(|| json!({"event":"state","volume":id.0,"state":"CatchingUp"}));
        let reason = v.coordinator.discarded.clone();
        {
            let mut c = self.catalog.write().expect("catalog");
            let old = c.volumes.insert(id, *v);
            c.epoch += 1;
            c.rows_pending = true;
            drop(c);
            drop(old);
        }
        if cold {
            self.initial_checkpoint(id);
        }
        self.notify(Notice::Loaded(id, reason));
        cycle.set(Cycle::PUMP | Cycle::QUERY | Cycle::DISK);
    }
    pub(super) fn run(mut self, rx: &Receiver<Task>) -> Result<()> {
        let mut discovery: Option<Instant> = None;
        let mut disk_refresh = Refresh::default();
        let mut search_refresh = Refresh::default();
        let mut pump_more = false;
        loop {
            let active =
                self.presentation == Presentation::Active && self.ui_visible.load(Atomic::Acquire);
            if discovery.is_none()
                || (active && discovery.is_some_and(|last| last.elapsed() >= MOUNT_POLL_INTERVAL))
            {
                discovery = Some(Instant::now());
                self.discover_mounts();
            }
            let wait = self.next_wait(active, pump_more, discovery, &search_refresh, &disk_refresh);
            let wait = wait
                .into_iter()
                .chain(self.activity.delay(Instant::now()))
                .min();
            let first = match wait {
                Some(timeout) => match rx.recv_timeout(timeout) {
                    Ok(t) => Some(t),
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => None,
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return self.stop(),
                },
                None => match rx.recv() {
                    Ok(t) => Some(t),
                    Err(_) => return self.stop(),
                },
            };
            let mut cycle = Cycle(if pump_more { Cycle::PUMP } else { 0 });
            for task in first.into_iter().chain(rx.try_iter()) {
                if !self.handle_task(task, discovery, &search_refresh, &disk_refresh, &mut cycle) {
                    return self.stop();
                }
            }
            if cycle.has(Cycle::MOUNTS) {
                discovery = Some(Instant::now());
                self.discover_mounts();
            }
            if cycle.has(Cycle::PUMP) {
                self.wake_pending.store(false, Atomic::Release);
            }
            pump_more = self.pump(&mut search_refresh, &mut disk_refresh);
            let time_expired = self.presentation == Presentation::Active
                && self.ui_visible.load(Atomic::Acquire)
                && self.panels & Cycle::QUERY != 0
                && self.query_is_stale();
            if time_expired {
                cycle.set(Cycle::QUERY);
            }
            let want_query = cycle.has(Cycle::QUERY);
            let want_disk = cycle.has(Cycle::DISK);
            search_refresh.dirty |= want_query;
            disk_refresh.dirty |= want_disk;
            let active =
                self.presentation == Presentation::Active && self.ui_visible.load(Atomic::Acquire);
            if !active && !want_query && !want_disk {
                continue;
            }
            if !self.ui_visible.load(Atomic::Acquire) {
                continue;
            }
            let interval = super::REFRESH_COALESCE;
            let (query_due, disk_due) =
                cycle.publications(self.panels, &search_refresh, &disk_refresh);
            let run_search = query_due && self.search(time_expired);
            if run_search
                || (time_expired
                    && self.generation.check(self.ticket).is_ok()
                    && !self.query_is_stale())
            {
                search_refresh.published(Instant::now());
            }
            let project = disk_due && self.ui_visible.load(Atomic::Acquire);
            if project {
                self.project();
                disk_refresh.published(Instant::now());
            }
            let volumes = active
                && self.panels & 4 != 0
                && self
                    .volumes_refresh
                    .due_after(Instant::now(), false, interval);
            if volumes {
                self.volumes_refresh.published(Instant::now());
            }
            if active && (run_search || project || volumes) {
                if run_search || project {
                    self.ctx.request_repaint();
                } else {
                    self.ctx
                        .request_repaint_after(crate::engine::BACKGROUND_REPAINT);
                }
            }
        }
    }
    fn query_is_stale(&self) -> bool {
        self.query.as_ref().is_some_and(|q| {
            q.is_time_dependent()
                && (self.query_deadline.is_some_and(|d| Instant::now() >= d)
                    || q.is_stale(self.clock.now()))
        })
    }

    fn search(&mut self, time_refresh: bool) -> bool {
        self.metrics.searches.fetch_add(1, Atomic::Relaxed);
        let start = Instant::now();
        let clock = Arc::clone(&self.clock);
        let state = &self.filter.state;
        let result = parser::combined_at(
            &state.text,
            state.effective_options(),
            &state.expression(),
            state.extension.as_ref().map(|e| e.value.as_slice()),
            &*clock,
        );
        self.query_deadline = result.as_ref().map_or_else(
            |_| None,
            |q| {
                q.initial_refresh_delay()
                    .map(|delay| Instant::now() + delay)
            },
        );
        let c = self.catalog.read().expect("catalog");
        let resolution = self.filter.resolve(&c);
        self.query = result.as_ref().map_or_else(|_| None, |q| Some(q.clone()));
        let mut highlights = parser::Highlights::default();
        let (rows, error) = match result {
            Err(e) => (Rows::default(), Some(e)),
            Ok(query) => {
                let indices: Vec<_> = resolution
                    .bindings
                    .iter()
                    .map(|b| (c.volumes[&b.volume].index(), b.domain))
                    .collect();
                match query.highlights() {
                    Ok(h) => highlights = h,
                    Err(e) => self.notify(Notice::Error(e.to_string())),
                }
                let sort = self.filter.state.sort;
                let g = &self.generation;
                let ticket = self.ticket;
                let prepared =
                    self.multi
                        .prepare_domains(indices.iter().copied(), &query, sort, g, ticket);
                let retired: Vec<_> = indices
                    .into_iter()
                    .flat_map(|(v, _)| v.take_retired_sorts())
                    .collect();
                drop(retired);
                let Ok(rows) = prepared else {
                    return false;
                };
                (rows, None)
            }
        };
        let unchanged_time_refresh = time_refresh
            && c.ticket == self.ticket
            && c.resolution == resolution
            && !c.result_dirty
            && error.is_none()
            && c.query_error.is_none()
            && !c.rows_pending
            && rows.len() == c.rows.len()
            && rows
                .page(0..rows.len(), |id| c.volumes[&id].index())
                .eq(c.page(0..c.rows.len()));
        drop(c);
        let mut c = self.catalog.write().expect("catalog");
        if self.generation.check(self.ticket).is_err() {
            return false;
        }
        if unchanged_time_refresh {
            drop(c);
            drop((rows, highlights));
            return false;
        }
        let old = std::mem::replace(&mut c.rows, rows);
        c.rows_pending = false;
        if time_refresh {
            c.epoch += 1;
        }
        let old_highlights = std::mem::replace(&mut c.highlights, highlights);
        c.published = self.filter.clone();
        c.resolution = resolution;
        c.publication += 1;
        c.result_dirty = false;
        c.error_input = error.as_ref().map(|e| e.input);
        c.query_error = error.map(|e| e.error);
        c.elapsed = start.elapsed();
        c.ticket = self.ticket;
        drop(c);
        drop((old, old_highlights));
        self.log
            .debug(|| json!({"event":"search","elapsed_us":start.elapsed().as_micros()}));
        true
    }
    fn project(&mut self) {
        self.metrics.projects.fetch_add(1, Atomic::Relaxed);
        let c = self.catalog.read().expect("catalog");
        let next = if let Some(r) = &self.disk
            && let Some(v) = c.index(r.volume)
            && v.revision().0 == r.instance
            && r.root.current(v)
            && v.is_dir(r.root.id)
        {
            let mut next = if c.disk.revision.is_some_and(|rev| rev.0 == r.instance) {
                (*c.disk).clone()
            } else {
                self.order = Ordering::default();
                Projection::default()
            };
            next.build(v, r, &mut self.order);
            next
        } else {
            self.order = Ordering::default();
            Projection::default()
        };
        drop(c);
        let next = Arc::new(next);
        let old = std::mem::replace(&mut self.catalog.write().expect("catalog").disk, next);
        drop(old);
    }
}
