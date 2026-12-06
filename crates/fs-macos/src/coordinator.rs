use crate::{
    apfs::{self, Policy},
    fsevents::{WakeCallback, Watch, current_id},
    scanner::{ScanProgress, scan_with},
};
use fs_events::{EventKind, LiveEvent, Origin, RawFsEvent};
use fs_index::{EntryFlags as F, EntryId as Id, Volume, VolumeIndex, snapshot::SnapshotError};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::SystemTime,
};
const HISTORY: u32 = 0x10;
const GAP: u32 = 7;
const INVALIDATED: u32 = 8 | 32;
#[derive(Debug, PartialEq, Eq)]
pub enum State {
    CatchingUp,
    Live,
    NeedsRescan,
}
pub struct IndexCoordinator {
    pub index: VolumeIndex,
    pending_events: std::collections::VecDeque<LiveEvent>,
    lost_events: u64,
    pub state: State,
    pub discarded: Option<String>,
    pub scan_errors: Vec<(PathBuf, io::Error)>,
    pub denied_events: u64,
    pub last_denial: Option<PathBuf>,
    policy: Policy,
    watch: Watch,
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
        !self.watch.batches.is_empty()
    }
    fn start(
        volume: Volume,
        path: Option<&Path>,
        progress: &ScanProgress,
        wake: Option<WakeCallback>,
    ) -> io::Result<Self> {
        let policy = Policy::new(&volume.mount)?;
        let root_inode = fs::metadata(&volume.mount)?.ino();
        let cursor = current_id();
        let loaded = match path.map(|path| VolumeIndex::load(volume.clone(), path)) {
            None => Err(None),
            Some(result) => match result {
                Ok(v) if v.metadata(Id::ROOT).inode != root_inode => {
                    Err(Some("indexed root was replaced".into()))
                }
                Ok(v) if v.last_fsevent_id != 0 && v.last_fsevent_id <= cursor => Ok(v),
                Ok(_) => Err(Some("missing or expired event cursor".into())),
                Err(SnapshotError::Io(e)) if e.kind() == io::ErrorKind::NotFound => Err(None),
                Err(SnapshotError::Io(e)) => return Err(e),
                Err(e) => Err(Some(e.to_string())),
            },
        };
        let (mut index, discarded, scan_errors) = match loaded {
            Ok(v) => (v, None, vec![]),
            Err(reason) => {
                let mut scan = scan_with(volume, progress, &policy)?;
                scan.index.last_fsevent_id = cursor;
                (scan.index, reason, scan.errors)
            }
        };
        let watch = Watch::start_with_wake(&index.volume.mount, index.last_fsevent_id, wake)?;
        index.warm_numeric();
        Ok(Self {
            index,
            discarded,
            scan_errors,
            denied_events: 0,
            last_denial: None,
            policy,
            watch,
            state: State::CatchingUp,
            pending_events: std::collections::VecDeque::new(),
            lost_events: 0,
        })
    }
    #[must_use]
    pub fn complete(&self) -> bool {
        self.scan_errors.is_empty() && self.denied_events == 0 && self.state != State::NeedsRescan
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
        self.index.save(path).map_err(io::Error::other)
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
        std::thread::Builder::new().name("IndexCoordinator".into()).spawn(move||{
            loop{crossbeam_channel::select!{
                recv(stop) -> _signal => return Ok(self),
                recv(self.watch.batches) -> batch => {self.apply(&batch.map_err(io::Error::other)?)?;observe(&self);}
            }}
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
    /// # Errors
    /// A failed batch invalidates the checkpoint until a fresh scan.
    pub fn apply(&mut self, batch: &[RawFsEvent]) -> io::Result<()> {
        if self.state == State::NeedsRescan {
            return Err(io::Error::other("invalidated index"));
        }
        if let Err(error) = self.commit(batch) {
            self.state = State::NeedsRescan;
            self.index.last_fsevent_id = 0;
            return Err(error);
        }
        Ok(())
    }
    fn commit(&mut self, batch: &[RawFsEvent]) -> io::Result<()> {
        let mut gaps = std::collections::HashSet::new();
        let mut pending = batch.iter().peekable();
        while let Some(event) = pending.next() {
            let path = self.policy.visible(&event.path);
            if let Some(next) = pending.peek()
                && self.paired_move(event, &path, next)?
            {
                self.index.last_fsevent_id = self.index.last_fsevent_id.max(next.id);
                pending.next();
            } else if (event.flags & (INVALIDATED | HISTORY) != 0
                || event.flags & GAP == 0
                || gaps.insert(path.clone()))
                && let Err(error) = self.one(event, &path)
            {
                if error.kind() != io::ErrorKind::PermissionDenied {
                    return Err(error);
                }
                // TCC may deny a single subtree while unrelated paths remain live.
                // An incomplete volume must never be checkpointed.
                self.denied_events += 1;
                self.last_denial = Some(path);
            }
            self.index.last_fsevent_id = self.index.last_fsevent_id.max(event.id);
        }
        Ok(())
    }
    // Darwin can coalesce or split rename notifications. Only preserve IDs
    // when adjacent endpoints agree with the indexed device and inode.
    fn paired_move(&mut self, old: &RawFsEvent, from: &Path, new: &RawFsEvent) -> io::Result<bool> {
        let rename = |flags: u32| flags & (0x800 | INVALIDATED | HISTORY | GAP) == 0x800;
        if !rename(old.flags) || !rename(new.flags) {
            return Ok(false);
        }
        let Some(id) = self.lookup(from) else {
            return Ok(false);
        };
        let to = self.policy.visible(&new.path);
        if self.policy.excluded(&to)
            || self.lookup(&to).is_some()
            || !to
                .parent()
                .and_then(|p| self.lookup(p))
                .is_some_and(|p| self.index.is_dir(p))
        {
            return Ok(false);
        }
        let disk = match fs::symlink_metadata(&to) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(false),
            Err(e) => return Err(e),
        };
        let meta = apfs::metadata(&disk, &self.policy);
        if !self.policy.accepts(disk.dev())
            || !same_object(self.index.metadata(id), meta)
            || meta.flags.contains(F::MULTILINK)
        {
            return Ok(false);
        }
        let (parent, name) = self.destination(&to)?;
        let before = self.index.logical(id);
        let ext = self.index.ext(id);
        self.index.move_entry(id, parent, name)?;
        self.index.update(id, meta);
        self.record(old, from, ext, Some(before), None, EventKind::Renamed)?;
        self.record(
            new,
            &to,
            self.index.ext(id),
            None,
            Some(self.index.logical(id)),
            EventKind::Renamed,
        )?;
        Ok(true)
    }
    fn one(&mut self, event: &RawFsEvent, path: &Path) -> io::Result<()> {
        if event.flags & INVALIDATED != 0 {
            return Err(io::Error::other("journal wrapped or watched root changed"));
        }
        if event.flags & HISTORY != 0 {
            self.state = State::Live;
            return Ok(());
        }
        if self.policy.excluded(path) || !path.starts_with(&self.index.volume.mount) {
            return Ok(());
        }
        let old = self.lookup(path);
        let size_before = old.map(|n| self.index.logical(n));
        let old_ext = old.map(|n| self.index.ext(n));
        self.refresh(path, event.flags & GAP != 0)?;
        let new = self.lookup(path);
        let size_after = new.map(|n| self.index.logical(n));
        let ext_id = new
            .map(|n| self.index.ext(n))
            .or(old_ext)
            .unwrap_or(u16::MIN);
        self.record(
            event,
            path,
            ext_id,
            size_before,
            size_after,
            kind(event.flags, size_before, size_after),
        )
    }
    fn record(
        &mut self,
        event: &RawFsEvent,
        path: &Path,
        ext_id: u16,
        size_before: Option<u64>,
        size_after: Option<u64>,
        kind: EventKind,
    ) -> io::Result<()> {
        let timestamp_us = i64::try_from(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_micros(),
        )
        .map_err(io::Error::other)?;
        if self.pending_events.len() == fs_events::CAPACITY {
            self.pending_events.pop_front();
            self.lost_events += 1;
        }
        self.pending_events.push_back(LiveEvent {
            timestamp_us,
            kind,
            path: path.to_owned(),
            origin: Origin::Journal {
                volume: self.index.volume.id.0,
                id: event.id,
                flags: event.flags,
                replay: self.state == State::CatchingUp,
                ext_id,
                before: size_before,
                after: size_after,
            },
        });
        Ok(())
    }
    fn lookup(&self, path: &Path) -> Option<Id> {
        path.strip_prefix(&self.index.volume.mount)
            .ok()?
            .iter()
            .try_fold(Id::ROOT, |p, name| {
                self.index.child(p, name.as_encoded_bytes())
            })
    }
    fn refresh(&mut self, path: &Path, gap: bool) -> io::Result<()> {
        let mut target = path;
        while target != self.index.volume.mount
            && target.parent().is_some_and(|p| self.lookup(p).is_none())
        {
            target = target
                .parent()
                .ok_or_else(|| io::Error::other("missing parent"))?;
        }
        if target != self.index.volume.mount
            && target
                .parent()
                .and_then(|p| self.lookup(p))
                .is_some_and(|n| !self.index.is_dir(n))
        {
            return Ok(());
        }
        let old = self.lookup(target);
        let m = match fs::symlink_metadata(target) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound && target != self.index.volume.mount => {
                if let Some(n) = old {
                    self.index.remove(n);
                }
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        if !self.policy.accepts(m.dev()) {
            if let Some(n) = old.filter(|n| *n != Id::ROOT) {
                self.index.remove(n);
            }
            return Ok(());
        }
        let meta = apfs::metadata(&m, &self.policy);
        let same = old.filter(|&n| same_object(self.index.metadata(n), meta));
        if m.is_dir() && (gap || same.is_none()) && !meta.flags.contains(F::IS_DATALESS) {
            return self.rescan(target, old);
        }
        if let Some(n) = same {
            self.index.update(n, meta);
            return Ok(());
        }
        let (parent, name) = self.destination(target)?;
        if let Some(n) = old {
            self.index.remove(n);
        }
        self.index.insert(parent, name, meta)?;
        Ok(())
    }
    fn destination<'a>(&self, path: &'a Path) -> io::Result<(Id, &'a [u8])> {
        let parent = path
            .parent()
            .and_then(|p| self.lookup(p))
            .ok_or_else(|| io::Error::other("unindexed parent"))?;
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("missing component"))?;
        Ok((parent, name.as_encoded_bytes()))
    }
    fn rescan(&mut self, path: &Path, old: Option<Id>) -> io::Result<()> {
        let mut volume = self.index.volume.clone();
        path.clone_into(&mut volume.mount);
        let scan = scan_with(volume, &ScanProgress::default(), &self.policy)?;
        if let Some((p, e)) = scan.errors.into_iter().next() {
            return Err(io::Error::new(e.kind(), format!("{}: {e}", p.display())));
        }
        let source = scan.index;
        let root_meta = source.metadata(Id::ROOT);
        let root = if let Some(n) = old.filter(|&n| same_object(self.index.metadata(n), root_meta))
        {
            self.index.update(n, root_meta);
            n
        } else {
            let (parent, name) = self.destination(path)?;
            if let Some(n) = old {
                self.index.remove(n);
            }
            self.index.insert(parent, name, root_meta)?
        };
        let mut stack = vec![(Id::ROOT, root)];
        while let Some((from, to)) = stack.pop() {
            let removed: Vec<_> = self
                .index
                .children(to)
                .filter(|&id| source.child(from, self.index.name(id)).is_none())
                .collect();
            for id in removed {
                self.index.remove(id);
            }
            for child in source.children(from) {
                let name = source.name(child);
                let mut meta = source.metadata(child);
                if meta.flags.contains(F::IS_HARDLINK_DUP) {
                    meta.allocated = source
                        .links(child)
                        .map(|x| source.allocated(x))
                        .max()
                        .expect("link group");
                }
                let existing = self.index.child(to, name);
                let id = if let Some(id) =
                    existing.filter(|&id| same_object(self.index.metadata(id), meta))
                {
                    if self.index.metadata(id) != meta {
                        self.index.update(id, meta);
                    }
                    id
                } else {
                    if let Some(id) = existing {
                        self.index.remove(id);
                    }
                    self.index.insert(to, name, meta)?
                };
                if source.is_dir(child) {
                    stack.push((child, id));
                }
            }
        }
        Ok(())
    }
}
fn same_object(before: fs_index::Metadata, after: fs_index::Metadata) -> bool {
    before.inode == after.inode
        && !(before.flags ^ after.flags).intersects(F::IS_DIR | F::DATA_DEVICE | F::IS_SYMLINK)
}
