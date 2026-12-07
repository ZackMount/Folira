mod diag;
mod schedule;
mod sync;
mod worker;
use crate::disk::{Ordering, Projection, Request};
use anyhow::Result;
use crossbeam_channel::{Receiver, Sender, unbounded};
use diag::Log;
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
use serde_json::json;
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
use sync::{Activity, Metrics};
// egui subtracts one predicted frame from delayed requests.
pub(crate) const BACKGROUND_REPAINT: Duration = Duration::from_millis(125);

const REFRESH_COALESCE: Duration = Duration::from_millis(1500);
const MOUNT_POLL_INTERVAL: Duration = Duration::from_secs(30);
const MOUNT_FREE_DELTA_BYTES: u64 = 32 * 1024 * 1024;

pub struct Loaded {
    cold: bool,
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
    #[cfg(test)]
    Gap(VolumeId, Sender<()>),
    #[cfg(test)]
    CheckpointDue(VolumeId),
    Load(VolumeId, Arc<ScanProgress>, Result<Box<Loaded>>),
    Remove(VolumeId),
    Query(Filter, u64),
    Disk(Option<Request>),
    Wake,
    RefreshMounts,
    Visible(ui_kit::macos::Presentation),
    Panels(u8),
    Stop,
}
pub struct Engine {
    pub timeline: crate::timeline::Timeline,
    pub catalog: Arc<RwLock<Catalog>>,
    pub notices: Receiver<Notice>,
    tx: Sender<Task>,
    generation: Arc<Generation>,
    wake: WakeCallback,
    log: Log,
    excluded: Vec<PathBuf>,
    ui_visible: Arc<AtomicBool>,
    panels: u8,
    worker: Option<thread::JoinHandle<Result<()>>>,
    #[cfg(test)]
    metrics: Arc<Metrics>,
    scans: Vec<(VolumeId, Arc<ScanProgress>, thread::JoinHandle<()>)>,
    home: PathBuf,
    scoped: bool,
}
impl Engine {
    pub fn new(ctx: &egui::Context, home: &Path, roots: Vec<PathBuf>) -> Result<Self> {
        let catalog = Arc::new(RwLock::new(Catalog::default()));
        let generation = Arc::new(Generation::default());
        let wake_pending = Arc::new(AtomicBool::new(false));
        let ui_visible = Arc::new(AtomicBool::new(!ui_kit::macos::is_hidden()));
        let (tx, rx) = unbounded();
        let (send, notices) = unbounded();
        let scoped = !roots.is_empty();
        let timeline = crate::timeline::Timeline::new(ctx.clone())?;
        let log = Log::new(home);
        let metrics = Arc::new(Metrics::default());
        let wake: WakeCallback = {
            let tx = tx.clone();
            let pending = wake_pending.clone();
            Arc::new(move || {
                if !pending.swap(true, Atomic::AcqRel) && tx.try_send(Task::Wake).is_err() {
                    pending.store(false, Atomic::Release);
                }
            })
        };
        let worker = Worker {
            wake: wake.clone(),
            log: log.clone(),
            activity: Activity::default(),
            metrics: metrics.clone(),
            query: None,
            presentation: ui_kit::macos::Presentation::Active,
            panels: 7,
            volumes_refresh: Refresh::default(),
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
            wake,
            log,
            excluded: vec![],
            #[cfg(test)]
            metrics,
            ui_visible,
            panels: 7,
            worker: Some(worker),
            scans: vec![],
            home: home.into(),
            scoped,
        })
    }
    #[cfg(test)]
    pub fn visibility_notifier(&self) -> impl Fn(bool) + Send + Sync + 'static {
        let notify = self.presentation_notifier();
        move |visible| {
            notify(if visible {
                ui_kit::macos::Presentation::Active
            } else {
                ui_kit::macos::Presentation::Occluded
            });
        }
    }
    pub fn presentation_notifier(
        &self,
    ) -> impl Fn(ui_kit::macos::Presentation) + Send + Sync + 'static {
        let tx = self.tx.clone();
        let visible = self.ui_visible.clone();
        let generation = self.generation.clone();
        move |state| {
            let presented = state != ui_kit::macos::Presentation::Occluded;
            generation.set_suspended(!presented);
            visible.store(presented, Atomic::Release);
            if tx.send(Task::Visible(state)).is_err() && presented {
                eprintln!("presentation receiver closed");
            }
        }
    }
    pub fn panels(&mut self, search: bool, disk: bool, volumes: bool) -> Result<()> {
        let mask = u8::from(search) | u8::from(disk) << 1 | u8::from(volumes) << 2;
        if mask != self.panels {
            self.send(Task::Panels(mask))?;
            self.panels = mask;
        }
        Ok(())
    }
    pub fn mount_notifier(&self) -> impl Fn() + Send + Sync + 'static {
        let tx = self.tx.clone();
        move || {
            if tx.send(Task::RefreshMounts).is_err() {
                // Worker exited during shutdown.
            }
        }
    }
    pub fn set_exclusions(&mut self, paths: &[PathBuf]) {
        let mut next = paths.to_vec();
        next.sort();
        next.dedup();
        self.excluded = next;
    }
    pub fn exclusions(&self) -> &[PathBuf] {
        &self.excluded
    }
    pub fn cancel_scan(&mut self, id: VolumeId) {
        for (v, p, _) in &self.scans {
            if *v == id {
                p.cancelled.store(true, Atomic::Relaxed);
            }
        }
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
        let wake = self.wake.clone();
        let log = self.log.clone();
        let mut excluded = self.excluded.clone();
        if log.enabled() {
            excluded.push(home.join("Library/Logs/Folira"));
        }
        excluded.sort();
        excluded.dedup();
        let job = thread::Builder::new()
            .name("Folira scan".into())
            .spawn(move || {
                let result = load(
                    id,
                    &mount,
                    LoadOptions {
                        home: &home,
                        scoped,
                        fresh,
                        progress: &p,
                        wake,
                        excluded: &excluded,
                        log: &log,
                    },
                )
                .map(Box::new);
                if let Err(e) = &result {
                    log.info(
                        || json!({"event":"load_error","volume":id.0,"error":format!("{e:#}")}),
                    );
                }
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
            // Cancelled loads have no catalog or snapshot authority. A blocked
            // filesystem syscall must not keep the window's exit handler alive.
            if job.is_finished() {
                job.join()
                    .map_err(|_| anyhow::anyhow!("scan thread panicked"))?;
            }
        }
        let result = worker
            .join()
            .map_err(|_| anyhow::anyhow!("index thread panicked"))?;
        self.timeline.shutdown()?;
        result
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        if let Err(e) = self.shutdown() {
            eprintln!("{e:#}");
        }
    }
}
struct LoadOptions<'a> {
    home: &'a Path,
    scoped: bool,
    fresh: bool,
    progress: &'a ScanProgress,
    wake: WakeCallback,
    excluded: &'a [PathBuf],
    log: &'a Log,
}
fn load(id: VolumeId, mount: &Mount, options: LoadOptions<'_>) -> Result<Loaded> {
    use std::{
        hash::{DefaultHasher, Hash, Hasher},
        os::unix::fs::MetadataExt,
    };
    let LoadOptions {
        home,
        scoped,
        fresh,
        progress,
        wake,
        excluded,
        log,
    } = options;
    let start = Instant::now();
    let volume = apfs::volume(id, &mount.path)?;
    let mut name = volume.uuid.clone();
    if scoped {
        let mut h = DefaultHasher::new();
        volume.mount.hash(&mut h);
        name = format!("{name}-{:016x}", h.finish());
    }
    // Distinct coverage policies cannot safely share a replay cursor.
    if !excluded.is_empty() {
        let mut hash = DefaultHasher::new();
        excluded.hash(&mut hash);
        name = format!("{name}-exclude-{:016x}", hash.finish());
    }
    let cache = fs_index::snapshot::cache_path(home, &name);
    let data_device = if volume.mount == Path::new("/") {
        std::fs::metadata("/System/Volumes/Data")?.dev()
    } else {
        mount.device
    };
    let had_cache = !fresh && cache.try_exists()?;
    let coordinator = IndexCoordinator::configured(
        volume,
        (!fresh).then_some(cache.as_path()),
        progress,
        Some(wake),
        excluded,
    )?;
    let cold = !had_cache || coordinator.discarded.is_some();
    log.info(|| {
        let profile = if fresh {
            "manual"
        } else if cold {
            "initial"
        } else {
            "snapshot"
        };
        json!({
            "event":"load", "volume":id.0, "path":mount.path.display().to_string(),
            "profile":profile, "entries":coordinator.index.count(),
            "errors":coordinator.scan_errors.len(), "vanished":coordinator.vanished,
            "sample":coordinator.scan_errors.first().map(|(p,e)|format!("{}: {e}",p.display())),
            "discarded":coordinator.discarded, "elapsed_ms":start.elapsed().as_millis()
        })
    });
    Ok(Loaded {
        cold,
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
    #[cfg(test)]
    fn due(&self, now: Instant, explicit: bool) -> bool {
        self.due_after(now, explicit, REFRESH_COALESCE)
    }
    fn due_after(&self, now: Instant, explicit: bool, interval: Duration) -> bool {
        explicit || self.dirty && self.last.is_none_or(|t| now.duration_since(t) >= interval)
    }
    fn remaining(&self, now: Instant, interval: Duration) -> Option<Duration> {
        if !self.dirty {
            return None;
        }
        Some(self.last.map_or(Duration::ZERO, |t| {
            interval.saturating_sub(now.duration_since(t))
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
    volumes_refresh: Refresh,
    presentation: ui_kit::macos::Presentation,
    panels: u8,
    wake: WakeCallback,
    log: Log,
    activity: Activity,
    metrics: Arc<Metrics>,
    query: Option<parser::Query>,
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
#[cfg(test)]
mod tests;
