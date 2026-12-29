mod coverage;
mod journal;
mod merge;
mod trash;
use crate::{
    actions::TrashedItem,
    apfs::{self, Policy},
    denials::{DenialLedger, DenialSource},
    fsevents::{WakeCallback, Watch, current_id},
    scanner::{ScanProgress, scan_with},
};
use coverage::Coverage;
use fs_events::{EventKind, LiveEvent, Origin, RawFsEvent};
use fs_index::{EntryFlags as F, EntryId as Id, Volume, VolumeIndex, snapshot::SnapshotError};
pub use journal::{Observation, Probe};
pub use merge::{Ready, Repair, RepairStream};
use std::sync::Arc;
use std::{
    ffi::OsStr,
    fs, io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};
pub use trash::TrashEdit;
const HISTORY: u32 = 0x10;
const GAP: u32 = 7;
const INVALIDATED: u32 = 8 | 32;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    CatchingUp,
    Live,
    NeedsRescan,
}
const PENDING_EVENT_CAP: usize = 100_000;

pub struct IndexCoordinator {
    pub index: VolumeIndex,
    pending_events: std::collections::VecDeque<LiveEvent>,
    lost_events: u64,
    deferred: std::collections::VecDeque<LiveEvent>,
    pub state: State,
    pub discarded: Option<String>,
    pub coverage_known: bool,
    pub scan_errors: Vec<(PathBuf, io::Error)>,
    pub denials: DenialLedger,
    pub denied_events: u64,
    pub local_errors: u64,
    pub vanished: u64,
    pub last_denial: Option<PathBuf>,
    policy: Arc<Policy>,
    watch: Watch,
    trash_registry_revision: u64,
    trash_edits: Option<Vec<TrashEdit>>,
    trashed_by_original: std::collections::BTreeMap<PathBuf, TrashedItem>,
    trashed_by_trash: std::collections::HashMap<PathBuf, PathBuf>,
}
fn kind(flags: u32, before: Option<u64>, after: Option<u64>) -> EventKind {
    if flags & GAP != 0 {
        return EventKind::Rescan;
    }
    let dir = flags & 0x20000 != 0;
    if flags & 0x200 != 0 && after.is_none() {
        if dir {
            EventKind::DirRemoved
        } else {
            EventKind::Removed
        }
    } else if flags & 0x800 != 0 {
        EventKind::Renamed
    } else if flags & 0x0040_0000 != 0 {
        EventKind::Cloned
    } else if flags & 0x100 != 0 && before.is_none() {
        if dir {
            EventKind::DirCreated
        } else {
            EventKind::Created
        }
    } else if flags & 0x1000 != 0 || before != after {
        EventKind::Modified
    } else {
        EventKind::Metadata
    }
}
/// Summary of an in-place exclusion policy update without full volume rescanning.
pub struct ExclusionDelta {
    /// Number of excluded subtrees or files pruned directly from the in-memory index.
    pub pruned: usize,
    /// Single files or symlinks restored inline after being removed from exclusions.
    pub restored_files: usize,
    /// Un-excluded directory subtrees queued for targeted background repair.
    pub repairs: Vec<Repair>,
}

impl IndexCoordinator {
    #[must_use]
    pub fn events(&self) -> &std::collections::VecDeque<LiveEvent> {
        &self.pending_events
    }
    pub fn take_events(&mut self) -> (std::collections::VecDeque<LiveEvent>, u64) {
        (
            std::mem::take(&mut self.pending_events),
            std::mem::take(&mut self.lost_events),
        )
    }
    /// Capture the journal cursor before scanning to cover concurrent mutations.
    /// # Errors
    /// Reports root, journal and cache I/O failures.
    pub fn open(volume: Volume, path: &Path, progress: &ScanProgress) -> io::Result<Self> {
        Self::start(volume, Some(path), progress, None)
    }
    /// Open or scan `volume`, invoking `wake` whenever `FSEvents` queues a batch.
    /// # Errors
    /// Reports root, journal and cache I/O failures.
    pub fn open_with_wake(
        volume: Volume,
        path: &Path,
        progress: &ScanProgress,
        wake: WakeCallback,
    ) -> io::Result<Self> {
        Self::start(volume, Some(path), progress, Some(wake))
    }
    /// # Errors
    /// Propagates volume access, scan and journal startup failures.
    pub fn rescan_volume(volume: Volume, progress: &ScanProgress) -> io::Result<Self> {
        Self::start(volume, None, progress, None)
    }
    /// Rescan `volume`, invoking `wake` whenever `FSEvents` queues a batch.
    /// # Errors
    /// Propagates volume access, scan and journal startup failures.
    pub fn rescan_volume_with_wake(
        volume: Volume,
        progress: &ScanProgress,
        wake: WakeCallback,
    ) -> io::Result<Self> {
        Self::start(volume, None, progress, Some(wake))
    }
    #[must_use]
    pub fn pending(&self) -> bool {
        self.watch.inbox.pending()
    }
    fn start(
        volume: Volume,
        path: Option<&Path>,
        progress: &ScanProgress,
        wake: Option<WakeCallback>,
    ) -> io::Result<Self> {
        Self::configured(volume, path, progress, wake, &[])
    }
    /// # Errors
    /// Reports invalid exclusion settings, volume and journal failures.
    pub fn configured(
        volume: Volume,
        path: Option<&Path>,
        progress: &ScanProgress,
        wake: Option<WakeCallback>,
        excluded: &[PathBuf],
    ) -> io::Result<Self> {
        let scope = if volume.mount == Path::new("/") {
            apfs::AccessScope::default()
        } else {
            apfs::AccessScope {
                approved: vec![volume.mount.clone()],
                include_media_libraries: false,
            }
        };
        Self::configured_with_scope(volume, path, progress, wake, excluded, &scope)
    }
    /// # Errors
    /// Reports invalid exclusion settings, volume and journal failures.
    pub fn configured_with_scope(
        volume: Volume,
        path: Option<&Path>,
        progress: &ScanProgress,
        wake: Option<WakeCallback>,
        excluded: &[PathBuf],
        scope: &apfs::AccessScope,
    ) -> io::Result<Self> {
        let policy = Arc::new(Policy::with_scope(&volume.mount, excluded, scope)?);
        let root_inode = fs::metadata(&volume.mount)?.ino();
        let cursor = current_id();
        let loaded = match path.map(|path| Coverage::load(volume.clone(), path)) {
            None => Err(None),
            Some(result) => match result {
                Ok((v, _)) if v.metadata(Id::ROOT).inode != root_inode => {
                    Err(Some("indexed root was replaced".into()))
                }
                Ok((v, record)) if v.last_fsevent_id != 0 && v.last_fsevent_id <= cursor => {
                    Ok((v, record))
                }
                Ok(_) => Err(Some("missing or expired event cursor".into())),
                Err(SnapshotError::Io(e)) if e.kind() == io::ErrorKind::NotFound => Err(None),
                Err(SnapshotError::Io(e)) => return Err(e),
                Err(e) => Err(Some(e.to_string())),
            },
        };
        let (index, discarded, coverage, vanished) = match loaded {
            Ok((mut v, record)) => {
                reconcile_firmlinks(&mut v, &policy);
                (v, None, record, 0)
            }
            Err(reason) => {
                let mut scan = scan_with(volume, progress, &policy)?;
                scan.index.last_fsevent_id = cursor;
                let record = Coverage::scanned(scan.errors, policy.full_disk_access());
                (scan.index, reason, record, scan.vanished)
            }
        };
        let denials = coverage.denials;
        let denied_events = denials.total_events();
        let last_denial = denials.last_path().map(Path::to_path_buf);
        let watch = Watch::start_with_wake(&index.volume.mount, index.last_fsevent_id, wake)?;

        Ok(Self {
            index,
            discarded,
            coverage_known: coverage.known,
            scan_errors: coverage.errors,
            denials,
            denied_events,
            local_errors: 0,
            vanished,
            last_denial,
            policy,
            watch,
            state: State::CatchingUp,
            pending_events: std::collections::VecDeque::new(),
            lost_events: 0,
            deferred: std::collections::VecDeque::new(),
            trash_registry_revision: 0,
            trash_edits: None,
            trashed_by_original: std::collections::BTreeMap::new(),
            trashed_by_trash: std::collections::HashMap::new(),
        })
    }
    #[must_use]
    pub fn complete(&self) -> bool {
        self.coverage_known
            && self.scan_errors.is_empty()
            && self.denied_events == 0
            && self.state != State::NeedsRescan
    }
    /// Known gaps elsewhere on a volume need not disqualify a fully indexed project.
    #[must_use]
    pub fn complete_under(&self, root: &Path) -> bool {
        let intersects = |path: &Path| path.starts_with(root) || root.starts_with(path);
        self.coverage_known
            && self.state == State::Live
            && self.covers(root)
            && !self.scan_errors.iter().any(|(p, _)| intersects(p))
            && !self
                .denials
                .entries()
                .iter()
                .any(|entry| intersects(&entry.path))
            && !self.policy.excluded_paths().iter().any(|p| intersects(p))
    }
    /// Update exclusion policy in-place without rescanning the volume:
    /// - newly excluded files/directories are pruned directly in memory in `O(subtree + depth)`
    /// - un-excluded files are reconciled inline, and un-excluded directories return targeted
    ///   [`Repair`] jobs covering only those subtrees.
    ///
    /// # Errors
    /// Reports invalid exclusion settings or if the indexed root itself is now excluded.
    pub fn update_exclusions(
        &mut self,
        excluded: &[PathBuf],
        scope: &apfs::AccessScope,
    ) -> io::Result<ExclusionDelta> {
        let old_policy = self.policy.clone();
        let new_policy = Arc::new(Policy::with_scope(
            &self.index.volume.mount,
            excluded,
            scope,
        )?);
        let added: Vec<PathBuf> = new_policy
            .excluded_paths()
            .iter()
            .filter(|p| !old_policy.excluded(p))
            .cloned()
            .collect();
        let removed: Vec<PathBuf> = old_policy
            .excluded_paths()
            .iter()
            .filter(|p| !new_policy.excluded(p))
            .cloned()
            .collect();
        self.policy = new_policy;

        let mut pruned = 0usize;
        for path in &added {
            self.drop_trashed_under(path);
            if let Some(id) = self.lookup(path)
                && id != Id::ROOT
            {
                self.index.remove(id);
                pruned += 1;
            }
        }

        let mut repairs = Vec::new();
        let mut restore_events = Vec::new();
        let root = self.index.volume.mount.clone();
        for path in removed {
            let mut target = path;
            while target != root {
                let Some(parent) = target.parent() else {
                    break;
                };
                if self.lookup(parent).is_some_and(|id| self.index.is_dir(id)) {
                    break;
                }
                target.pop();
            }
            match fs::symlink_metadata(&target) {
                Ok(meta) if meta.is_dir() => {
                    repairs.push(self.repair(target, "unexclude"));
                }
                Ok(_) => {
                    restore_events.push(RawFsEvent {
                        path: target,
                        flags: 0,
                        id: self.index.last_fsevent_id,
                    });
                }
                Err(_) => {}
            }
        }
        let mut restored_files = 0usize;
        if !restore_events.is_empty() {
            let before = self.index.edits();
            let probes = self.plan(&restore_events);
            let observations = probes
                .into_iter()
                .map(Probe::inspect)
                .collect::<io::Result<Vec<_>>>()?;
            let extra = self.commit(observations)?;
            repairs.extend(extra);
            if self.index.edits() != before {
                restored_files = restore_events.len();
            }
        }
        Ok(ExclusionDelta {
            pruned,
            restored_files,
            repairs,
        })
    }
    /// Persist only a complete scan and a successfully applied journal cursor.
    /// # Errors
    /// Reports incomplete coverage and snapshot write failures.
    pub fn checkpoint(&self, path: &Path) -> io::Result<()> {
        if !self.complete() {
            return Err(io::Error::other("incomplete index cannot be checkpointed"));
        }
        self.save_snapshot(path)
    }
    /// Persist a finished scan even when macOS TCC skipped protected directories,
    /// so cold start still reopens instantaneously until Full Disk Access is granted.
    /// Invalidated or cursorless volumes are never persisted.
    /// # Errors
    /// Reports invalidated index state and snapshot write failures.
    pub fn checkpoint_available(&self, path: &Path) -> io::Result<()> {
        if self.state == State::NeedsRescan || self.index.last_fsevent_id == 0 {
            return Err(io::Error::other("invalidated index cannot be checkpointed"));
        }
        self.save_snapshot(path)
    }
    fn save_snapshot(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let snapshot = fs_index::snapshot::SnapshotFile::create(path).map_err(io::Error::other)?;
        self.encode_snapshot(&snapshot)?;
        snapshot.commit().map_err(io::Error::other)
    }
    /// Own the index on one worker until the stop sender sends or disconnects.
    /// The observer runs after each committed batch.
    /// # Errors
    /// Reports thread startup failure. The join result carries journal errors.
    pub fn spawn(
        mut self,
        stop: crossbeam_channel::Receiver<()>,
        mut observe: impl FnMut(&Self) + Send + 'static,
    ) -> io::Result<std::thread::JoinHandle<io::Result<Self>>> {
        std::thread::Builder::new()
            .name("IndexCoordinator".into())
            .spawn(move || {
                while let Some(batch) = self.watch.inbox.select(&stop)? {
                    self.apply(&batch)?;
                    observe(&self);
                }
                Ok(self)
            })
    }
    /// Pump on the owning background thread. A timeout leaves the cursor unchanged.
    /// # Errors
    /// Reports stream closure or reconciliation failures.
    pub fn pump(&mut self, timeout: std::time::Duration) -> io::Result<bool> {
        match self.watch.receive(timeout) {
            Ok(batch) => {
                self.apply(&batch)?;
                Ok(true)
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => Ok(false),
            Err(e) => Err(io::Error::other(e)),
        }
    }
    #[must_use]
    pub fn inbox(&self) -> crate::fsevents::Inbox {
        self.watch.inbox.clone()
    }
    /// Drop the returned stream owner after unlocking the catalog.
    pub fn detach_watch(&mut self) -> Option<crate::fsevents::Running> {
        self.watch.detach()
    }
    #[must_use]
    pub fn has_deferred_events(&self) -> bool {
        !self.deferred.is_empty()
    }
    /// Complete a bounded page of journal deltas once directory sizes are known.
    pub fn finish_events(&mut self) -> bool {
        for _ in 0..128 {
            let Some(mut event) = self.deferred.pop_front() else {
                return false;
            };
            if let Origin::Journal {
                flags,
                ext_id,
                before,
                after,
                ..
            } = &mut event.origin
            {
                let current = self.lookup(&event.path);
                *after = current.map(|id| self.index.logical(id));
                if let Some(id) = current {
                    *ext_id = self.index.ext(id);
                }
                event.kind = kind(*flags, *before, *after);
            }
            self.publish(event);
        }
        self.has_deferred_events()
    }
    /// Synchronous entry point for standalone journal consumers.
    /// # Errors
    /// Reports volume invalidation or an incomplete reconciliation.
    pub fn apply(&mut self, batch: &[RawFsEvent]) -> io::Result<()> {
        let probes = self.plan(batch);
        let observations = probes
            .into_iter()
            .map(Probe::inspect)
            .collect::<io::Result<Vec<_>>>()?;
        let mut requests = self.commit(observations)?;
        requests.sort_by(|a, b| a.path.cmp(&b.path));
        let mut covered = None;
        for repair in requests {
            if covered
                .as_ref()
                .is_some_and(|p: &PathBuf| repair.path.starts_with(p))
            {
                continue;
            }
            covered = Some(repair.path.clone());
            repair.run_inline(self)?;
        }
        while self.finish_events() {}
        for event in batch {
            self.index.last_fsevent_id = self.index.last_fsevent_id.max(event.id);
        }
        Ok(())
    }
    fn invalidate(&mut self, why: &str) -> io::Error {
        self.state = State::NeedsRescan;
        self.index.last_fsevent_id = 0;
        io::Error::other(why)
    }
    pub(super) fn record_issue(&mut self, path: PathBuf, error: io::Error, source: DenialSource) {
        self.local_errors += 1;
        if error.kind() == io::ErrorKind::PermissionDenied {
            self.denials
                .record(path.clone(), &error, source, self.policy.full_disk_access());
            self.denied_events = self.denials.total_events();
            self.last_denial = Some(path.clone());
        }
        if self.scan_errors.len() < 1024 {
            self.scan_errors.push((path, error));
        }
    }
    fn publish(&mut self, event: LiveEvent) {
        if self.pending_events.len() == PENDING_EVENT_CAP {
            self.pending_events.pop_front();
            self.lost_events += 1;
        }
        self.pending_events.push_back(event);
    }
    fn journal_event(
        &self,
        timestamp_us: i64,
        event: &RawFsEvent,
        ext_id: u32,
        size_before: Option<u64>,
        size_after: Option<u64>,
        kind: EventKind,
    ) -> LiveEvent {
        LiveEvent {
            timestamp_us,
            kind,
            path: event.path.clone(),
            origin: Origin::Journal {
                volume: self.index.volume.id.0,
                id: event.id,
                flags: event.flags,
                replay: self.state == State::CatchingUp,
                ext_id,
                before: size_before,
                after: size_after,
            },
        }
    }
    fn lookup(&self, path: &Path) -> Option<Id> {
        lookup_in(&self.index, path)
    }
    fn destination<'a>(&self, path: &'a Path) -> io::Result<(Id, &'a [u8])> {
        let parent = path
            .parent()
            .and_then(|p| self.lookup(p))
            .filter(|&id| self.index.is_dir(id))
            .ok_or_else(|| io::Error::other("unindexed parent"))?;
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("missing component"))?;
        Ok((parent, name.as_encoded_bytes()))
    }
}
fn lookup_in(index: &VolumeIndex, path: &Path) -> Option<Id> {
    let Ok(relative) = path.strip_prefix(&index.volume.mount) else {
        return None;
    };
    relative
        .iter()
        .try_fold(Id::ROOT, |p, name| index.child(p, name.as_encoded_bytes()))
}
fn reconcile_firmlinks(index: &mut VolumeIndex, policy: &Policy) {
    if !policy.is_boot() {
        return;
    }
    let mut paths: Vec<PathBuf> = index
        .children(Id::ROOT)
        .filter(|&id| index.is_dir(id))
        .map(|id| Path::new("/").join(OsStr::from_bytes(index.name(id))))
        .collect();
    for path in policy.firmlinks() {
        if !paths.iter().any(|p| p == path) {
            paths.push(path.to_owned());
        }
    }
    for path in paths {
        let Some(id) = lookup_in(index, &path) else {
            continue;
        };
        if !index.is_dir(id) {
            continue;
        }
        if let Ok(stat) = fs::symlink_metadata(&path)
            && stat.is_dir()
            && policy.accepts(stat.dev())
        {
            let meta = apfs::metadata(&stat, policy);
            if !same_object(index.metadata(id), meta) {
                index.rekey_directory(id, meta);
            }
        }
    }
}
fn same_object(before: fs_index::Metadata, after: fs_index::Metadata) -> bool {
    before.inode == after.inode
        && !(before.flags ^ after.flags).intersects(F::IS_DIR | F::DATA_DEVICE | F::IS_SYMLINK)
}
