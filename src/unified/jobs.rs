mod pinned;
pub(super) use pinned::Pinned;

use super::{Depth, Location, Unavailable};
use crate::{
    browser::Selection,
    engine::{Catalog, Loaded},
};
use crossbeam_channel::{Receiver, bounded};
use fs_index::{EntryId as Id, GlobalEntryId as Key, VolumeId};
use fs_macos::{coordinator::State, fsevents::WakeCallback};
use fs_query::executor::Generation;
use std::{
    io,
    sync::{
        Arc, RwLock, RwLockReadGuard,
        atomic::{
            AtomicBool, AtomicU64, AtomicUsize,
            Ordering::{AcqRel, Acquire, Release},
        },
    },
    thread,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Unavailable(Unavailable),
    Stale,
    Cancelled,
    Hidden,
    Busy,
    Invalid,
    Io(io::ErrorKind),
    Worker,
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e.kind())
    }
}
impl From<Unavailable> for Error {
    fn from(e: Unavailable) -> Self {
        Self::Unavailable(e)
    }
}
pub type Outcome<T> = Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResultId {
    pub ticket: u64,
    pub publication: u64,
}
impl Catalog {
    pub fn result_id(&self) -> Option<ResultId> {
        (!self.result_dirty
            && !self.rows_pending
            && self.publication != 0
            && self.query_error.is_none()
            && self.resolution.unavailable.is_none())
        .then_some(ResultId {
            ticket: self.ticket,
            publication: self.publication,
        })
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revision {
    pub volume: VolumeId,
    pub index: (u64, u64),
    pub trash: u64,
    pub state: State,
    pub denials: u64,
    pub incomplete: bool,
}
impl Revision {
    fn new(l: &Loaded) -> Self {
        let c = &l.coordinator;
        let v = l.index();
        Self {
            volume: v.volume.id,
            index: v.revision(),
            trash: v.trash_epoch(),
            state: c.state,
            denials: c.denials.revision(),
            incomplete: !c.complete() || c.state != State::Live,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub revisions: Vec<Revision>,
    pub result: Option<ResultId>,
    pub selection: Option<u64>,
    pub incomplete: bool,
    policy: u64,
}

struct Control {
    cancel: AtomicBool,
    done: AtomicUsize,
}
pub struct Job<T> {
    pub snapshot: Snapshot,
    pub total: usize,
    control: Arc<Control>,
    pub finished: Receiver<Outcome<T>>,
}
impl<T> Job<T> {
    pub fn cancel(&self) {
        self.control.cancel.store(true, Release);
    }
    #[must_use]
    pub fn progress(&self) -> usize {
        self.control.done.load(Acquire)
    }
}
impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Clone)]
pub struct Jobs {
    catalog: Arc<RwLock<Catalog>>,
    visible: Arc<AtomicBool>,
    generation: Arc<Generation>,
    count: Arc<AtomicUsize>,
    policy: Arc<AtomicU64>,
    suspension: Arc<AtomicU64>,
    notify: WakeCallback,
    pub(super) cache: super::stats::Cache,
}
impl Jobs {
    pub(crate) fn new(
        catalog: Arc<RwLock<Catalog>>,
        visible: Arc<AtomicBool>,
        generation: Arc<Generation>,
        notify: WakeCallback,
    ) -> Self {
        Self {
            catalog,
            visible,
            generation,
            count: Arc::default(),
            policy: Arc::default(),
            suspension: Arc::default(),
            notify,
            cache: Arc::default(),
        }
    }
    pub(crate) fn invalidate(&self) -> u64 {
        let revision = self.policy.fetch_add(1, AcqRel) + 1;
        self.clear();
        revision
    }
    pub(crate) fn policy_revision(&self) -> Arc<AtomicU64> {
        self.policy.clone()
    }
    pub(crate) fn clear(&self) {
        self.suspension.fetch_add(1, AcqRel);
        self.cache.lock().expect("stats cache").take();
    }
    pub(super) fn catalog(&self) -> Outcome<RwLockReadGuard<'_, Catalog>> {
        self.catalog.try_read().map_err(|e| match e {
            std::sync::TryLockError::Poisoned(_) => Error::Worker,
            std::sync::TryLockError::WouldBlock => Error::Busy,
        })
    }
    pub(crate) fn check(&self, c: &Catalog, s: &Snapshot) -> Outcome<()> {
        if s.policy != c.policy
            || s.policy != self.policy.load(Acquire)
            || s.result.is_some_and(|r| {
                c.result_id() != Some(r) || self.generation.check(r.ticket).is_err()
            })
            || s.revisions.iter().any(|r| {
                c.volumes
                    .get(&r.volume)
                    .is_none_or(|l| Revision::new(l) != *r)
            })
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    // Only presentation and query text can bridge revisions of the same view.
    // File actions and new computations require an exact snapshot through validate.
    pub(crate) fn same_view(&self, s: &Snapshot) -> Outcome<bool> {
        let c = self.catalog()?;
        Ok(s.policy == c.policy
            && s.policy == self.policy.load(Acquire)
            && s.result.is_none_or(|r| {
                r.ticket == c.ticket
                    && self.generation.check(r.ticket).is_ok()
                    && !c.rows_pending
                    && c.query_error.is_none()
                    && c.resolution.unavailable.is_none()
            })
            && s.revisions.iter().all(|r| {
                c.volumes.get(&r.volume).is_some_and(|l| {
                    l.index().revision().0 == r.index.0 && l.coordinator.state != State::NeedsRescan
                })
            }))
    }
    /// # Errors
    /// Returns Busy during a write, or Stale for an obsolete result, policy, index or selection.
    pub fn validate(&self, s: &Snapshot, selection: Option<&Selection>) -> Outcome<()> {
        if s.selection.is_some() && s.selection != selection.map(Selection::revision) {
            return Err(Error::Stale);
        }
        self.check(&*self.catalog()?, s)
    }
    pub(super) fn capture(
        &self,
        c: &Catalog,
        ids: impl IntoIterator<Item = VolumeId>,
        result: Option<ResultId>,
    ) -> Outcome<Snapshot> {
        if !self.visible.load(Acquire) {
            return Err(Error::Hidden);
        }
        let mut revisions = Vec::new();
        for id in ids {
            if revisions.iter().any(|r: &Revision| r.volume == id) {
                continue;
            }
            let loaded = c.volumes.get(&id).ok_or(Unavailable::Offline)?;
            let r = Revision::new(loaded);
            if r.state == State::NeedsRescan {
                return Err(Unavailable::NeedsRescan.into());
            }
            revisions.push(r);
        }
        let incomplete =
            revisions.iter().any(|r| r.incomplete) || (result.is_some() && c.resolution.incomplete);
        let stamp = Snapshot {
            revisions,
            result,
            selection: None,
            incomplete,
            policy: self.policy.load(Acquire),
        };
        self.check(c, &stamp)?;
        Ok(stamp)
    }
    pub(super) fn start<T: Send + 'static>(
        &self,
        snapshot: Snapshot,
        total: usize,
        task: impl FnOnce(&Work) -> Outcome<T> + Send + 'static,
    ) -> Outcome<Job<T>> {
        self.spawn(snapshot, total, None, task)
    }
    pub(super) fn spawn<T: Send + 'static>(
        &self,
        snapshot: Snapshot,
        total: usize,
        pinned: Option<Pinned>,
        task: impl FnOnce(&Work) -> Outcome<T> + Send + 'static,
    ) -> Outcome<Job<T>> {
        if !self.visible.load(Acquire) {
            return Err(Error::Hidden);
        }
        self.count
            .try_update(AcqRel, Acquire, |n| (n < 4).then_some(n + 1))
            .map_err(|_| Error::Busy)?;
        let control = Arc::new(Control {
            cancel: AtomicBool::new(false),
            done: AtomicUsize::new(0),
        });
        let work = Work {
            pinned,
            control: control.clone(),
            jobs: self.clone(),
            snapshot: snapshot.clone(),
            suspension: self.suspension.load(Acquire),
        };
        let (tx, finished) = bounded(1);
        let permit = Permit(self.count.clone());
        thread::Builder::new()
            .name("Folira search data".into())
            .spawn(move || {
                let result = task(&work);
                drop(permit);
                if tx.send(result).is_ok() && work.jobs.visible.load(Acquire) {
                    (work.jobs.notify)();
                }
            })?;
        Ok(Job {
            snapshot,
            total,
            control,
            finished,
        })
    }
}
struct Permit(Arc<AtomicUsize>);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, AcqRel);
    }
}

pub(super) struct Work {
    pinned: Option<Pinned>,
    jobs: Jobs,
    control: Arc<Control>,
    pub snapshot: Snapshot,
    suspension: u64,
}
impl Work {
    fn cancelled(&self) -> bool {
        self.control.cancel.load(Acquire)
            || !self.jobs.visible.load(Acquire)
            || self.suspension != self.jobs.suspension.load(Acquire)
    }
    fn acquire(&self) -> Outcome<RwLockReadGuard<'_, Catalog>> {
        let c = self.jobs.catalog.read().map_err(|_| Error::Worker)?;
        if self.cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(c)
    }
    pub fn read(&self) -> Outcome<RwLockReadGuard<'_, Catalog>> {
        let c = self.acquire()?;
        if self.pinned.is_some() {
            Pinned::validate(&self.jobs, &c, &self.snapshot)?;
        } else {
            self.jobs.check(&c, &self.snapshot)?;
        }
        Ok(c)
    }
    pub fn advance(&self, count: usize) {
        self.control.done.fetch_add(count, Release);
    }
    pub fn complete<T>(&self, value: T) -> Outcome<T> {
        drop(self.read()?);
        Ok(value)
    }
}
pub(super) const CHUNK: usize = 2048;
pub(super) enum Rows {
    Results,
    Pinned(fs_query::volumes::MergedRows),
    Folder(Key, Depth),
    Selected(Box<Selection>),
}
impl Jobs {
    pub(super) fn results(&self, c: &Catalog, id: ResultId) -> Outcome<Snapshot> {
        self.capture(c, c.resolution.bindings.iter().map(|b| b.volume), Some(id))
    }
    pub(super) fn selected(&self, c: &Catalog, selection: &Selection) -> Outcome<(Snapshot, Rows)> {
        let (volumes, frozen) = selection.freeze(c).ok_or(Error::Stale)?;
        let mut stamp = self.capture(c, volumes, None)?;
        stamp.selection = Some(selection.revision());
        Ok((stamp, Rows::Selected(Box::new(frozen))))
    }
    pub(super) fn folder(
        &self,
        c: &Catalog,
        location: &Location,
        depth: Depth,
    ) -> Outcome<(Snapshot, Rows)> {
        let key = location.resolve(c)?;
        if !c.volumes[&key.volume].index().is_dir(key.entry) {
            return Err(Unavailable::NotDirectory.into());
        }
        Ok((
            self.capture(c, [key.volume], None)?,
            Rows::Folder(key, depth),
        ))
    }
}
impl Rows {
    pub fn len(&self, c: &Catalog) -> usize {
        match self {
            Self::Results => c.rows.len(),
            Self::Pinned(rows) => rows.len(),
            Self::Selected(s) => s.len(),
            Self::Folder(key, depth) => {
                let v = c.volumes[&key.volume].index();
                if *depth == Depth::Children {
                    return v.child_count(key.entry) as usize;
                }
                let t = v.totals(key.entry);
                t.files as usize + t.dirs as usize
            }
        }
    }
    pub(super) fn small_keys(&self, c: &Catalog, total: usize) -> Vec<Key> {
        match self {
            Self::Results | Self::Pinned(_) => c.page(0..total).collect(),
            Self::Selected(s) => {
                let mut keys = s.collect_keys_limit(c, total);
                keys.sort_unstable_by_key(|k| (k.volume, k.entry));
                keys
            }
            Self::Folder(root, depth) => {
                let v = c.volumes[&root.volume].index().view();
                std::iter::successors(v.first_child(root.entry), |&id| {
                    successor(&v, id, root.entry, *depth)
                })
                .map(|entry| Key {
                    volume: root.volume,
                    entry,
                })
                .collect()
            }
        }
    }
    // Release the catalog before every I/O flush. The DFS cursor stores only the next child
    // and climbs the parent chain, so a million siblings need no stack of pending paths.
    pub fn walk<T>(
        &self,
        work: &Work,
        visit: impl FnMut(&Catalog, &[Key]) -> Outcome<T>,
        mut flush: impl FnMut(T) -> Outcome<()>,
    ) -> Outcome<()> {
        self.each(work, visit, |n, data| {
            flush(data)?;
            work.advance(n);
            Ok(())
        })
    }
    pub fn walk_untracked(
        &self,
        work: &Work,
        visit: impl FnMut(&Catalog, &[Key]) -> Outcome<()>,
    ) -> Outcome<()> {
        self.each(work, visit, |_, ()| Ok(()))
    }
    fn each<T>(
        &self,
        work: &Work,
        mut visit: impl FnMut(&Catalog, &[Key]) -> Outcome<T>,
        mut flush: impl FnMut(usize, T) -> Outcome<()>,
    ) -> Outcome<()> {
        let mut keys = Vec::with_capacity(CHUNK);
        let mut emit = |c: RwLockReadGuard<'_, Catalog>, keys: &mut Vec<Key>| {
            let data = visit(&c, keys)?;
            drop(c);
            flush(keys.len(), data)?;
            keys.clear();
            Ok::<(), Error>(())
        };
        match self {
            Self::Results | Self::Pinned(_) => {
                let n = self.len(&*work.read()?);
                for start in (0..n).step_by(CHUNK) {
                    let c = work.read()?;
                    let rows = match self {
                        Self::Pinned(rows) => rows,
                        _ => &c.rows,
                    };
                    keys.extend(
                        rows.page(start..start + CHUNK, |volume| c.volumes[&volume].index()),
                    );
                    emit(c, &mut keys)?;
                }
            }
            Self::Folder(root, depth) => {
                if *depth == Depth::Recursive
                    && let Some(mask) = large_tree(work, *root)?
                {
                    let volume = root.volume;
                    let n = work.view(&*work.read()?, volume).slots();
                    for start in (0..n).step_by(CHUNK) {
                        let c = work.read()?;
                        let v = work.view(&c, volume);
                        keys.extend(
                            (start..n.min(start + CHUNK))
                                .map(|i| Id(i as u32))
                                .filter(|&id| mask.contains_view(&v, id))
                                .map(|entry| Key { volume, entry }),
                        );
                        drop(v);
                        if !keys.is_empty() {
                            emit(c, &mut keys)?;
                        }
                    }
                    return Ok(());
                }
                let mut next = work
                    .view(&*work.read()?, root.volume)
                    .first_child(root.entry);
                while next.is_some() {
                    let c = work.read()?;
                    let v = work.view(&c, root.volume);
                    for _ in 0..CHUNK {
                        let Some(entry) = next else {
                            break;
                        };
                        keys.push(Key {
                            volume: root.volume,
                            entry,
                        });
                        next = successor(&v, entry, root.entry, *depth);
                    }
                    drop(v);
                    emit(c, &mut keys)?;
                }
            }
            Self::Selected(selection) => {
                if let Some(items) = selection.explicit_keys() {
                    for chunk in items.chunks(CHUNK) {
                        keys.extend_from_slice(chunk);
                        emit(work.read()?, &mut keys)?;
                    }
                    return Ok(());
                }
                for r in &work.snapshot.revisions {
                    let volume = r.volume;
                    let n = work.view(&*work.read()?, volume).slots();
                    for start in (0..n).step_by(CHUNK) {
                        let c = work.read()?;
                        let v = work.view(&c, volume);
                        keys.extend(
                            (start..n.min(start + CHUNK))
                                .map(|i| Key {
                                    volume,
                                    entry: Id(i as u32),
                                })
                                .filter(|&key| v.live(key.entry) && selection.contains(key)),
                        );
                        drop(v);
                        if !keys.is_empty() {
                            emit(c, &mut keys)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
fn successor(v: &fs_index::IndexView<'_>, mut id: Id, root: Id, depth: Depth) -> Option<Id> {
    if depth == Depth::Recursive
        && v.is_dir(id)
        && let Some(child) = v.first_child(id)
    {
        return Some(child);
    }
    loop {
        if let Some(next) = v.next_sibling(id) {
            return Some(next);
        }
        id = v.parent(id);
        if id == root {
            return None;
        }
    }
}

fn large_tree(w: &Work, root: Key) -> Outcome<Option<fs_index::DirectoryMask>> {
    let c = w.read()?;
    let v = w.view(&c, root.volume);
    let n = v.slots();
    let Some(mut mask) = fs_index::DirectoryMask::for_large_view(&v, root.entry) else {
        return Ok(None);
    };
    drop(v);
    drop(c);
    for start in (0..n).step_by(CHUNK) {
        let c = w.read()?;
        mask.observe_view(&w.view(&c, root.volume), start..n.min(start + CHUNK));
    }
    Ok(Some(mask))
}
