use crate::disk::{Ordering, Projection, Request};
use anyhow::Result;
use crossbeam_channel::{Receiver, Sender, unbounded};
use fs_index::{
    GlobalEntryId as Key, VolumeId, VolumeIndex as Index,
    sort::{SortColumn as Col, SortOrder as Order},
};
use fs_macos::{
    apfs,
    coordinator::{IndexCoordinator, State},
    fsevents::WakeCallback,
    scanner::ScanProgress,
    volumes::Mount,
};
use fs_query::{
    executor::Generation,
    parser::{self, ParseError},
    volumes::{MergedRows as Rows, VolumeSearch},
};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering as Atomic},
    },
    thread,
    time::{Duration, Instant},
};

const REFRESH_COALESCE: Duration = Duration::from_millis(1500);
const MOUNT_POLL_INTERVAL: Duration = Duration::from_secs(30);
const MOUNT_FREE_DELTA_BYTES: u64 = 32 * 1024 * 1024;

pub struct Loaded {
    pub coordinator: IndexCoordinator,
    pub cache: PathBuf,
    pub device: u64,
    pub data_device: u64,
}
impl Loaded {
    pub fn index(&self) -> &Index {
        &self.coordinator.index
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub options: parser::Options,
    pub text: String,
    pub column: Col,
    pub order: Order,
    pub enabled: HashSet<VolumeId>,
}
impl Default for Filter {
    fn default() -> Self {
        Self {
            options: parser::Options::default(),
            text: String::new(),
            column: Col::AllocSize,
            order: Order::Desc,
            enabled: HashSet::new(),
        }
    }
}
#[derive(Default)]
pub struct Catalog {
    pub volumes: BTreeMap<VolumeId, Loaded>,
    pub rows: Rows,
    pub highlights: parser::Highlights,
    pub query_error: Option<ParseError>,
    pub elapsed: Duration,
    pub ticket: u64,
    pub disk: Arc<Projection>,
    pub rows_pending: bool,
    pub epoch: u64,
}
impl Catalog {
    pub fn page(&self, range: std::ops::Range<usize>) -> impl Iterator<Item = Key> + '_ {
        self.rows.page(range, |id| self.volumes[&id].index())
    }
    pub fn at(&self, i: usize) -> Key {
        self.page(i..i + 1).next().expect("visible row")
    }

    pub fn index(&self, id: VolumeId) -> Option<&Index> {
        self.volumes.get(&id).map(Loaded::index)
    }
    pub fn live(&self, key: Key) -> bool {
        self.index(key.volume)
            .is_some_and(|v| (key.entry.0 as usize) < v.slots() && v.live(key.entry))
    }
}
pub enum Notice {
    Mounts(std::io::Result<Vec<Mount>>),
    Loaded(VolumeId, Option<String>),
    Failed(VolumeId, String),
    Error(String),
}
enum Task {
    Load(VolumeId, Arc<ScanProgress>, Result<Box<Loaded>>),
    Remove(VolumeId),
    Query(Filter, u64),
    Disk(Option<Request>),
    Wake,
    RefreshMounts,
    Visible(bool),
    Stop,
}
pub struct Engine {
    pub timeline: crate::timeline::Timeline,
    pub catalog: Arc<RwLock<Catalog>>,
    pub notices: Receiver<Notice>,
    tx: Sender<Task>,
    generation: Arc<Generation>,
    wake_pending: Arc<AtomicBool>,
    ui_visible: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    scans: Vec<(VolumeId, Arc<ScanProgress>, thread::JoinHandle<()>)>,
    home: PathBuf,
    scoped: bool,
}
impl Engine {
    pub fn new(ctx: &egui::Context, home: &Path, roots: Vec<PathBuf>) -> Result<Self> {
        let catalog = Arc::new(RwLock::new(Catalog::default()));
        let generation = Arc::new(Generation::default());
        let wake_pending = Arc::new(AtomicBool::new(false));
        let ui_visible = Arc::new(AtomicBool::new(true));
        let (tx, rx) = unbounded();
        let (send, notices) = unbounded();
        let scoped = !roots.is_empty();
        let timeline = crate::timeline::Timeline::new(ctx.clone())?;
        let worker = Worker {
            feed: timeline.journal.clone(),
            roots,
            ctx: ctx.clone(),
            catalog: catalog.clone(),
            generation: generation.clone(),
            wake_pending: Arc::clone(&wake_pending),
            ui_visible: Arc::clone(&ui_visible),
            send,
            filter: Filter::default(),
            ticket: 0,
            disk: None,
            last_mounts: None,
            multi: VolumeSearch::default(),
            order: Ordering::default(),
        };
        let worker = thread::Builder::new()
            .name("Folira index".into())
            .spawn(move || worker.run(&rx))?;
        Ok(Self {
            timeline,
            catalog,
            notices,
            tx,
            generation,
            wake_pending,
            ui_visible,
            worker: Some(worker),
            scans: vec![],
            home: home.into(),
            scoped,
        })
    }
    pub fn visibility_notifier(&self) -> impl Fn(bool) + Send + Sync + 'static {
        let tx = self.tx.clone();
        let visible = Arc::clone(&self.ui_visible);
        move |is_visible| {
            let prev = visible.swap(is_visible, Atomic::AcqRel);
            if prev != is_visible && tx.send(Task::Visible(is_visible)).is_err() {
                // Worker exited during shutdown.
            }
        }
    }
    pub fn mount_notifier(&self) -> impl Fn() + Send + Sync + 'static {
        let tx = self.tx.clone();
        move || {
            if tx.send(Task::RefreshMounts).is_err() {
                // Worker exited during shutdown.
            }
        }
    }
    fn fsevents_wake(&self) -> WakeCallback {
        let tx = self.tx.clone();
        let pending = Arc::clone(&self.wake_pending);
        Arc::new(move || {
            if !pending.swap(true, Atomic::AcqRel) && tx.send(Task::Wake).is_err() {
                pending.store(false, Atomic::Release);
            }
        })
    }
    fn send(&self, task: Task) -> Result<()> {
        self.tx
            .send(task)
            .map_err(|_| anyhow::anyhow!("index worker disconnected"))
    }
    pub fn scoped(&self) -> bool {
        self.scoped
    }
    pub fn query(&self, filter: Filter) -> Result<u64> {
        let ticket = self.generation.next();
        self.send(Task::Query(filter, ticket))?;
        Ok(ticket)
    }
    pub fn disk(&self, request: Option<Request>) -> Result<()> {
        self.send(Task::Disk(request))
    }
    pub fn remove(&self, id: VolumeId) -> Result<()> {
        for (v, p, _) in &self.scans {
            if *v == id {
                p.cancelled.store(true, Atomic::Relaxed);
            }
        }
        self.send(Task::Remove(id))
    }
    pub fn load(&mut self, id: VolumeId, mount: Mount, fresh: bool) -> Result<Arc<ScanProgress>> {
        let mut i = 0;
        while i < self.scans.len() {
            if self.scans[i].2.is_finished() {
                self.scans
                    .swap_remove(i)
                    .2
                    .join()
                    .map_err(|_| anyhow::anyhow!("scan thread panicked"))?;
            } else {
                i += 1;
            }
        }
        let progress = Arc::new(ScanProgress::default());
        let p = progress.clone();
        let tx = self.tx.clone();
        let home = self.home.clone();
        let scoped = self.scoped;
        let wake = self.fsevents_wake();
        let job = thread::Builder::new()
            .name("Folira scan".into())
            .spawn(move || {
                let result = load(id, &mount, &home, scoped, fresh, &p, wake).map(Box::new);
                if tx.send(Task::Load(id, p.clone(), result)).is_err()
                    && !p.cancelled.load(Atomic::Relaxed)
                {
                    eprintln!("scan receiver closed");
                }
            })?;
        self.scans.push((id, progress.clone(), job));
        Ok(progress)
    }
    pub fn shutdown(&mut self) -> Result<()> {
        let Some(worker) = self.worker.take() else {
            return Ok(());
        };
        self.generation.next();
        for (_, p, _) in &self.scans {
            p.cancelled.store(true, Atomic::Relaxed);
        }
        self.send(Task::Stop)?;
        for (_, _, job) in self.scans.drain(..) {
            job.join()
                .map_err(|_| anyhow::anyhow!("scan thread panicked"))?;
        }
        worker
            .join()
            .map_err(|_| anyhow::anyhow!("index thread panicked"))?;
        self.timeline.shutdown()?;
        for loaded in self.catalog.read().expect("catalog").volumes.values() {
            let c = &loaded.coordinator;
            if c.state != State::NeedsRescan && c.index.last_fsevent_id != 0 {
                c.checkpoint_available(&loaded.cache)?;
            }
        }
        Ok(())
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        if let Err(e) = self.shutdown() {
            eprintln!("{e:#}");
        }
    }
}
fn load(
    id: VolumeId,
    mount: &Mount,
    home: &Path,
    scoped: bool,
    fresh: bool,
    p: &ScanProgress,
    wake: WakeCallback,
) -> Result<Loaded> {
    use std::{
        hash::{DefaultHasher, Hash, Hasher},
        os::unix::fs::MetadataExt,
    };
    let start = Instant::now();
    let volume = apfs::volume(id, &mount.path)?;
    let mut name = volume.uuid.clone();
    if scoped {
        let mut h = DefaultHasher::new();
        volume.mount.hash(&mut h);
        name = format!("{name}-{:016x}", h.finish());
    }
    let cache = fs_index::snapshot::cache_path(home, &name);
    let data_device = if volume.mount == Path::new("/") {
        std::fs::metadata("/System/Volumes/Data")?.dev()
    } else {
        mount.device
    };
    let had_cache = !fresh && cache.exists();
    let coordinator = if fresh {
        IndexCoordinator::rescan_volume_with_wake(volume, p, wake)?
    } else {
        IndexCoordinator::open_with_wake(volume, &cache, p, wake)?
    };
    // Prepare common text columns on the scan thread before the first click.
    for column in [Col::Name, Col::Extension] {
        coordinator.index.sorted(column, Order::Asc);
    }
    if (!had_cache || coordinator.discarded.is_some())
        && coordinator.state != State::NeedsRescan
        && coordinator.index.last_fsevent_id != 0
        && let Err(err) = coordinator.checkpoint_available(&cache)
    {
        eprintln!("Folira · snapshot save failed: {err:#}");
    }
    eprintln!(
        "Folira · {} entries · {} scan errors · index and five views ready in {:?}",
        coordinator.index.count(),
        coordinator.scan_errors.len(),
        start.elapsed()
    );
    Ok(Loaded {
        coordinator,
        cache,
        device: mount.device,
        data_device,
    })
}
#[derive(Default)]
struct Refresh {
    dirty: bool,
    last: Option<Instant>,
}
impl Refresh {
    fn due(&self, now: Instant, explicit: bool) -> bool {
        explicit
            || self.dirty
                && self
                    .last
                    .is_none_or(|t| now.duration_since(t) >= REFRESH_COALESCE)
    }
    fn remaining(&self, now: Instant) -> Option<Duration> {
        if !self.dirty {
            return None;
        }
        Some(self.last.map_or(Duration::ZERO, |t| {
            REFRESH_COALESCE.saturating_sub(now.duration_since(t))
        }))
    }
    fn published(&mut self, now: Instant) {
        self.last = Some(now);
        self.dirty = false;
    }
}
fn mounts_changed(prev: &[Mount], next: &[Mount]) -> bool {
    prev.len() != next.len()
        || prev.iter().zip(next).any(|(a, b)| {
            a.path != b.path
                || a.device != b.device
                || a.total != b.total
                || a.available.abs_diff(b.available) >= MOUNT_FREE_DELTA_BYTES
        })
}
struct Worker {
    feed: crate::timeline::Feed,
    roots: Vec<PathBuf>,
    ctx: egui::Context,
    catalog: Arc<RwLock<Catalog>>,
    generation: Arc<Generation>,
    wake_pending: Arc<AtomicBool>,
    ui_visible: Arc<AtomicBool>,
    send: Sender<Notice>,
    filter: Filter,
    ticket: u64,
    disk: Option<Request>,
    last_mounts: Option<Vec<Mount>>,
    multi: VolumeSearch,
    order: Ordering,
}
#[derive(Default, Clone, Copy)]
struct Cycle(u8);
impl Cycle {
    const QUERY: u8 = 1;
    const DISK: u8 = 2;
    const PUMP: u8 = 4;
    const MOUNTS: u8 = 8;
    fn set(&mut self, bit: u8) {
        self.0 |= bit;
    }
    fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }
}
impl Worker {
    fn notify(&self, n: Notice) {
        if self.send.send(n).is_err() {
            eprintln!("desktop receiver closed");
        }
        self.ctx.request_repaint();
    }
    fn discover_mounts(&mut self) {
        let mounts = if self.roots.is_empty() {
            fs_macos::volumes::mounted()
        } else {
            self.roots
                .iter()
                .map(|p| fs_macos::volumes::inspect(p))
                .collect()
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
        visible: bool,
        pump_more: bool,
        discovery: Option<Instant>,
        search_refresh: &Refresh,
        disk_refresh: &Refresh,
    ) -> Option<Duration> {
        if pump_more {
            return Some(Duration::from_millis(16));
        }
        if !visible {
            // Hidden in menu bar: block with zero timer wakeups until FSEvents, mount
            // change, unhide, or shutdown arrives.
            return None;
        }
        let now = Instant::now();
        let mut soonest = discovery.map_or(Duration::ZERO, |last| {
            MOUNT_POLL_INTERVAL.saturating_sub(now.duration_since(last))
        });
        for rem in [search_refresh.remaining(now), disk_refresh.remaining(now)]
            .into_iter()
            .flatten()
        {
            soonest = soonest.min(rem);
        }
        Some(soonest)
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
            Task::Stop => return false,
            Task::Wake => cycle.set(Cycle::PUMP),
            Task::RefreshMounts => cycle.set(Cycle::MOUNTS),
            Task::Visible(now_visible) => {
                if now_visible {
                    cycle.set(Cycle::PUMP);
                    if search_refresh.dirty {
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
            Task::Query(f, t) => {
                self.filter = f;
                self.ticket = t;
                cycle.set(Cycle::QUERY);
            }
            Task::Disk(r) => {
                self.disk = r;
                cycle.set(Cycle::DISK);
            }
            Task::Remove(id) => {
                let mut c = self.catalog.write().expect("catalog");
                let removed = c.volumes.remove(&id);
                c.epoch += 1;
                c.rows_pending = true;
                drop(c);
                drop(removed);
                cycle.set(Cycle::QUERY | Cycle::DISK);
            }
            Task::Load(_, progress, _) if progress.cancelled.load(Atomic::Relaxed) => (),
            Task::Load(id, _, Err(e)) => self.notify(Notice::Failed(id, format!("{e:#}"))),
            Task::Load(id, _, Ok(v)) => {
                let reason = v.coordinator.discarded.clone();
                {
                    let mut c = self.catalog.write().expect("catalog");
                    let old = c.volumes.insert(id, *v);
                    c.epoch += 1;
                    c.rows_pending = true;
                    drop(c);
                    drop(old);
                }
                self.notify(Notice::Loaded(id, reason));
                cycle.set(Cycle::PUMP | Cycle::QUERY | Cycle::DISK);
            }
        }
        true
    }
    fn run(mut self, rx: &Receiver<Task>) {
        let mut discovery: Option<Instant> = None;
        let mut disk_refresh = Refresh::default();
        let mut search_refresh = Refresh::default();
        let mut pump_more = false;
        loop {
            let visible = self.ui_visible.load(Atomic::Acquire);
            if discovery.is_none()
                || (visible && discovery.is_some_and(|last| last.elapsed() >= MOUNT_POLL_INTERVAL))
            {
                discovery = Some(Instant::now());
                self.discover_mounts();
            }
            let wait = Self::next_wait(
                visible,
                pump_more,
                discovery,
                &search_refresh,
                &disk_refresh,
            );
            let first = match wait {
                Some(timeout) => match rx.recv_timeout(timeout) {
                    Ok(t) => Some(t),
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => None,
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                },
                None => match rx.recv() {
                    Ok(t) => Some(t),
                    Err(_) => return,
                },
            };
            let mut cycle = Cycle(if pump_more { Cycle::PUMP } else { 0 });
            for task in first.into_iter().chain(rx.try_iter()) {
                if !self.handle_task(task, discovery, &search_refresh, &disk_refresh, &mut cycle) {
                    return;
                }
            }
            if cycle.has(Cycle::MOUNTS) {
                discovery = Some(Instant::now());
                self.discover_mounts();
            }
            if cycle.has(Cycle::PUMP) {
                self.wake_pending.store(false, Atomic::Release);
                let (changed, rows_pending, more) = self.pump();
                pump_more = more;
                if changed {
                    search_refresh.dirty = true;
                    disk_refresh.dirty = true;
                }
                if rows_pending {
                    search_refresh.dirty = true;
                    if self.ui_visible.load(Atomic::Acquire) {
                        cycle.set(Cycle::QUERY);
                    }
                }
            }
            let visible = self.ui_visible.load(Atomic::Acquire);
            let now = Instant::now();
            let want_query = cycle.has(Cycle::QUERY);
            let run_search =
                (visible && search_refresh.due(now, want_query)) || (!visible && want_query);
            if run_search {
                self.search();
                search_refresh.published(Instant::now());
            }
            let want_disk = cycle.has(Cycle::DISK);
            let project =
                (visible && disk_refresh.due(Instant::now(), want_disk)) || (!visible && want_disk);
            if project {
                self.project();
                disk_refresh.published(Instant::now());
            }
            if visible && (run_search || project) {
                self.ctx.request_repaint();
            }
        }
    }
    fn pump(&self) -> (bool, bool, bool) {
        let pending: Vec<_> = self
            .catalog
            .read()
            .expect("catalog")
            .volumes
            .iter()
            .filter(|(_, v)| v.coordinator.state != State::NeedsRescan && v.coordinator.pending())
            .map(|(&id, _)| id)
            .collect();
        let mut changed = false;
        let mut rows_pending = false;
        let mut any_more = false;
        for id in pending {
            let start = Instant::now();
            loop {
                // Only the coordinator mutates the in-place SoA. Publish events and run
                // all sorting, queries and projection work outside the exclusive section.
                let (result, events, lost, more) = {
                    let mut catalog = self.catalog.write().expect("catalog");
                    let coordinator = &mut catalog
                        .volumes
                        .get_mut(&id)
                        .expect("worker owns volume membership")
                        .coordinator;
                    let old = coordinator.index.revision();
                    let result = coordinator.pump(Duration::ZERO);
                    let (events, lost) = coordinator.take_events();
                    let more = coordinator.pending();
                    if old != coordinator.index.revision() {
                        catalog.epoch += 1;
                        if catalog.rows.requires_comparison() {
                            catalog.rows_pending = true;
                            rows_pending = true;
                        }
                        changed = true;
                    }
                    (result, events, lost, more)
                };
                self.feed.publish(events, lost);
                if let Err(e) = result {
                    self.notify(Notice::Error(e.to_string()));
                    break;
                }
                if !more {
                    break;
                }
                if start.elapsed() >= Duration::from_millis(12) {
                    any_more = true;
                    break;
                }
            }
        }
        (changed, rows_pending, any_more)
    }
    fn search(&mut self) {
        let start = Instant::now();
        let result = parser::parse_with(&self.filter.text, self.filter.options);
        let mut highlights = parser::Highlights::default();
        let (rows, error) = match result {
            Err(e) => (Rows::default(), Some(e)),
            Ok(query) => {
                let c = self.catalog.read().expect("catalog");
                let indices: Vec<_> = c
                    .volumes
                    .iter()
                    .filter(|(id, _)| self.filter.enabled.contains(id))
                    .map(|(_, v)| v.index())
                    .collect();
                match query.highlights() {
                    Ok(h) => highlights = h,
                    Err(e) => self.notify(Notice::Error(e.to_string())),
                }
                let col = self.filter.column;
                let order = self.filter.order;
                let g = &self.generation;
                let ticket = self.ticket;
                let Ok(rows) = self.multi.prepare(indices, &query, col, order, g, ticket) else {
                    return;
                };
                (rows, None)
            }
        };
        if self.generation.check(self.ticket).is_err() {
            return;
        }
        let mut c = self.catalog.write().expect("catalog");
        let old = std::mem::replace(&mut c.rows, rows);
        c.rows_pending = false;
        c.highlights = highlights;
        c.query_error = error;
        c.elapsed = start.elapsed();
        c.ticket = self.ticket;
        drop(c);
        drop(old);
    }
    fn project(&mut self) {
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

#[cfg(test)]
mod tests;
