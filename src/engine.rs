mod diag;
mod inspection;
mod loader;
mod schedule;
mod sync;
mod trash_store;
mod types;
mod worker;

pub(crate) use inspection::IndexedItem;
pub use types::{Catalog, Filter, IndexTarget, Loaded, Notice, VolumeFailure};

use crate::disk::{Ordering, Projection, Request};
use anyhow::Result;
use crossbeam_channel::{Receiver, Sender, unbounded};
use diag::Log;
use fs_index::VolumeId;
use fs_macos::{
    actions::{Target, TrashedItem},
    apfs,
    coordinator::State,
    fsevents::WakeCallback,
    scanner::ScanProgress,
    volumes::Mount,
};
use fs_query::{
    executor::Generation,
    parser,
    volumes::{MergedRows as Rows, VolumeSearch},
};
use loader::{LoadOptions, load, snapshot_cache_path};
use serde_json::json;
use std::{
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

enum Task {
    #[cfg(test)]
    Gap(VolumeId, Sender<()>),
    #[cfg(test)]
    CheckpointDue(VolumeId),
    Load(VolumeId, Arc<ScanProgress>, Result<Box<Loaded>>),
    Remove(VolumeId),
    PolicyApplied(u64),
    SetTarget(IndexTarget),
    UpdateExclusions {
        excluded: Vec<PathBuf>,
        scope: apfs::AccessScope,
        home: PathBuf,
        scoped: bool,
    },
    FileReceipts(Vec<FileReceipt>),
    ReconcileItem(IndexedItem, Option<Sender<()>>),
    Query(Box<Filter>, u64),
    Disk(Option<Request>),
    Wake,
    RefreshMounts,
    TimeChanged,
    Visible(ui_kit::macos::Presentation),
    Panels(u8),
    Stop,
}

#[derive(Debug)]
pub(crate) enum FileChange {
    Trashed(TrashedItem),
    Restored(PathBuf),
    Removed,
}

#[derive(Debug)]
pub(crate) struct FileReceipt {
    pub key: fs_index::GlobalEntryId,
    pub instance: u64,
    pub target: Target,
    pub original_path: PathBuf,
    pub change: FileChange,
}

#[derive(Clone)]
pub(crate) struct FileReceipts(Sender<Task>);

impl FileReceipts {
    pub(crate) fn send(&self, receipts: Vec<FileReceipt>) -> Result<()> {
        if !receipts.is_empty() {
            self.0
                .send(Task::FileReceipts(receipts))
                .map_err(|_| anyhow::anyhow!("index worker disconnected"))?;
        }
        Ok(())
    }
}

pub struct Engine {
    pub(crate) background_notices: Arc<AtomicBool>,
    pub jobs: crate::unified::Jobs,
    pub timeline: crate::timeline::Timeline,
    pub catalog: Arc<RwLock<Catalog>>,
    pub notices: Receiver<Notice>,
    tx: Sender<Task>,
    generation: Arc<Generation>,
    wake: WakeCallback,
    log: Log,
    excluded: Vec<PathBuf>,
    access_scope: apfs::AccessScope,
    target: IndexTarget,
    ui_visible: Arc<AtomicBool>,
    panels: u8,
    worker: Option<thread::JoinHandle<Result<()>>>,
    #[cfg(test)]
    metrics: Arc<Metrics>,
    scans: Vec<(VolumeId, Arc<ScanProgress>, thread::JoinHandle<()>)>,
    home: PathBuf,
}

impl Engine {
    #[cfg(test)]
    pub fn new(ctx: &egui::Context, home: &Path, roots: Vec<PathBuf>) -> Result<Self> {
        let target = if roots.is_empty() {
            IndexTarget::FullDisk
        } else {
            IndexTarget::Scoped(roots)
        };
        Self::with_target(ctx, home, target)
    }

    pub fn with_target(ctx: &egui::Context, home: &Path, target: IndexTarget) -> Result<Self> {
        Self::with_target_and_clock(ctx, home, target, Arc::new(fs_query::time::LocalTimeSource))
    }

    pub(crate) fn with_target_and_clock(
        ctx: &egui::Context,
        home: &Path,
        target: IndexTarget,
        clock: Arc<dyn fs_query::time::TimeSource + Send + Sync>,
    ) -> Result<Self> {
        let catalog = Arc::new(RwLock::new(Catalog::default()));
        let generation = Arc::new(Generation::default());
        let wake_pending = Arc::new(AtomicBool::new(false));
        let ui_visible = Arc::new(AtomicBool::new(!ui_kit::macos::is_hidden()));
        let background_notices = Arc::new(AtomicBool::new(false));
        let (tx, rx) = unbounded();
        let (send, notices) = unbounded();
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
            background_notices: background_notices.clone(),
            wake: wake.clone(),
            log: log.clone(),
            activity: Activity::default(),
            metrics: metrics.clone(),
            query: None,
            query_deadline: None,
            clock,
            presentation: ui_kit::macos::Presentation::Active,
            panels: 7,
            paint_refresh: Refresh::default(),
            trash_write: trash_store::Pending::default(),
            feed: timeline.journal.clone(),
            target: target.clone(),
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
            home: home.to_path_buf(),
        };
        let worker = thread::Builder::new()
            .name("Folira index".into())
            .spawn(move || worker.run(&rx))?;
        let access_scope = match &target {
            IndexTarget::Scoped(roots) => apfs::AccessScope {
                approved: roots.clone(),
                include_media_libraries: false,
            },
            IndexTarget::Paused | IndexTarget::FullDisk => apfs::AccessScope::default(),
        };
        Ok(Self {
            background_notices,
            jobs: crate::unified::Jobs::new(
                catalog.clone(),
                ui_visible.clone(),
                generation.clone(),
                {
                    let ctx = ctx.clone();
                    Arc::new(move || ctx.request_repaint())
                },
            ),
            timeline,
            catalog,
            notices,
            tx,
            generation,
            wake,
            log,
            excluded: vec![],
            access_scope,
            target,
            #[cfg(test)]
            metrics,
            ui_visible,
            panels: 7,
            worker: Some(worker),
            scans: vec![],
            home: home.into(),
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
        let jobs = self.jobs.clone();
        let generation = self.generation.clone();
        move |state| {
            let presented = state != ui_kit::macos::Presentation::Occluded;
            generation.set_suspended(!presented);
            visible.store(presented, Atomic::Release);
            if !presented {
                jobs.clear();
            }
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

    pub fn time_change_notifier(&self) -> impl Fn() + Send + Sync + 'static {
        let tx = self.tx.clone();
        move || {
            if tx.send(Task::TimeChanged).is_err() {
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

    /// Update exclusions live in memory (`O(subtree)` prune for added exclusions and targeted
    /// subtree repair for removed exclusions) without triggering a full volume rescan.
    pub fn update_exclusions(&mut self, paths: &[PathBuf]) -> Result<()> {
        self.set_exclusions(paths);
        let excluded = self.effective_excluded();
        self.change_policy(Task::UpdateExclusions {
            excluded,
            scope: self.access_scope.clone(),
            home: self.home.clone(),
            scoped: self.scoped(),
        })
    }

    pub(crate) fn file_receipts(&self) -> FileReceipts {
        FileReceipts(self.tx.clone())
    }

    fn effective_excluded(&self) -> Vec<PathBuf> {
        let mut excluded = self.excluded.clone();
        if self.log.enabled() {
            excluded.push(self.home.join("Library/Logs/Folira"));
        }
        excluded.sort();
        excluded.dedup();
        excluded
    }

    pub fn exclusions(&self) -> &[PathBuf] {
        &self.excluded
    }

    pub fn access_scope(&self) -> &apfs::AccessScope {
        &self.access_scope
    }

    pub fn set_access_scope(&mut self, mut scope: apfs::AccessScope) {
        scope.approved.sort();
        scope.approved.dedup();
        self.access_scope = scope;
    }

    pub fn target(&self) -> &IndexTarget {
        &self.target
    }

    pub fn set_target(&mut self, target: IndexTarget) -> Result<()> {
        if self.target == target {
            return Ok(());
        }
        self.target = target.clone();
        self.change_policy(Task::SetTarget(target))
    }

    pub fn cancel_scan(&mut self, id: VolumeId) {
        for (v, p, _) in &self.scans {
            if *v == id {
                p.cancelled.store(true, Atomic::Relaxed);
            }
        }
    }

    fn change_policy(&self, task: Task) -> Result<()> {
        // Revoke outstanding work before enqueueing. New work waits for the index owner.
        let revision = self.jobs.invalidate();
        self.send(task)?;
        self.send(Task::PolicyApplied(revision))
    }

    fn send(&self, task: Task) -> Result<()> {
        self.tx
            .send(task)
            .map_err(|_| anyhow::anyhow!("index worker disconnected"))
    }

    pub fn scoped(&self) -> bool {
        matches!(self.target, IndexTarget::Scoped(_))
    }

    pub fn query(&self, filter: Filter) -> Result<u64> {
        let ticket = self.generation.next();
        self.send(Task::Query(Box::new(filter), ticket))?;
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
        self.change_policy(Task::Remove(id))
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
        let scoped = self.scoped();
        let wake = self.wake.clone();
        let log = self.log.clone();
        let excluded = self.effective_excluded();
        let scope = self.access_scope.clone();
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
                        scope: &scope,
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
        self.jobs.invalidate();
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

#[derive(Default)]
struct Refresh {
    dirty: bool,
    fast: bool,
    last: Option<Instant>,
}

impl Refresh {
    #[cfg(test)]
    fn due(&self, now: Instant, explicit: bool) -> bool {
        self.due_after(now, explicit, REFRESH_COALESCE)
    }

    fn expedite(&mut self) {
        self.fast = self.dirty;
    }

    fn interval(&self, interval: Duration) -> Duration {
        if self.fast {
            interval.min(Duration::from_millis(120))
        } else {
            interval
        }
    }

    fn due_after(&self, now: Instant, explicit: bool, interval: Duration) -> bool {
        explicit
            || self.dirty
                && self
                    .last
                    .is_none_or(|t| now.duration_since(t) >= self.interval(interval))
    }

    fn remaining(&self, now: Instant, interval: Duration) -> Option<Duration> {
        if !self.dirty {
            return None;
        }
        Some(self.last.map_or(Duration::ZERO, |t| {
            self.interval(interval)
                .saturating_sub(now.duration_since(t))
        }))
    }

    fn published(&mut self, now: Instant) {
        self.last = Some(now);
        self.dirty = false;
        self.fast = false;
    }
}

fn mounts_changed(prev: &[Mount], next: &[Mount]) -> bool {
    prev.len() != next.len()
        || prev.iter().zip(next).any(|(a, b)| {
            a.path != b.path
                || a.device != b.device
                || a.fs_type != b.fs_type
                || a.read_only != b.read_only
                || a.total != b.total
                || a.available.abs_diff(b.available) >= MOUNT_FREE_DELTA_BYTES
        })
}

struct Worker {
    background_notices: Arc<AtomicBool>,
    paint_refresh: Refresh,
    trash_write: trash_store::Pending,
    presentation: ui_kit::macos::Presentation,
    panels: u8,
    wake: WakeCallback,
    log: Log,
    activity: Activity,
    metrics: Arc<Metrics>,
    query: Option<parser::Query>,
    query_deadline: Option<Instant>,
    clock: Arc<dyn fs_query::time::TimeSource + Send + Sync>,
    feed: crate::timeline::Feed,
    target: IndexTarget,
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
    home: PathBuf,
}

// FSEvents registration and cursor RPCs compete across native GUI fixtures.
#[cfg(test)]
pub(crate) static DISK_FIXTURE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests;
