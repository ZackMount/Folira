use super::{IndexCoordinator, Policy, same_object};
use crate::{
    denials::DenialSource,
    fsevents::WakeCallback,
    scanner::{
        PAGE, ScanProgress,
        background::{self, Part},
    },
};
use crossbeam_channel::{Receiver, TryRecvError, bounded};
use fs_index::{EntryFlags as F, EntryId as Id, Metadata, VolumeIndex};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    io,
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    thread,
};

#[cfg(test)]
mod tests;

#[derive(Clone)]
pub struct Repair {
    pub path: PathBuf,
    pub reason: &'static str,
    policy: Arc<Policy>,
}
impl IndexCoordinator {
    #[must_use]
    pub fn repair(&self, path: PathBuf, reason: &'static str) -> Repair {
        Repair {
            path,
            reason,
            policy: self.policy.clone(),
        }
    }
}
impl Repair {
    pub(super) fn run_inline(self, c: &mut IndexCoordinator) -> io::Result<()> {
        let mut merge = Merge::default();
        background::walk(
            self.path,
            &self.policy,
            &ScanProgress::default(),
            |mut part| {
                loop {
                    let owners = merge.resolve_links(c, &part);
                    c.index.promote_hardlinks(owners);
                    if merge.step(c, &mut part)? {
                        break;
                    }
                }
                Ok(())
            },
        )
    }
    /// # Errors
    /// Reports failure to start the dedicated utility thread.
    pub fn start(self, wake: WakeCallback) -> io::Result<RepairStream> {
        let (tx, rx) = bounded(8);
        let progress = Arc::new(ScanProgress::default());
        let cancel = progress.clone();
        let job = thread::Builder::new()
            .name("Folira repair".into())
            .spawn(move || {
                let result = background::lower_priority().and_then(|()| {
                    background::walk(self.path, &self.policy, &progress, |part| {
                        tx.send(part).map_err(|_| io::ErrorKind::Interrupted)?;
                        wake();
                        Ok(())
                    })
                });
                drop(tx);
                wake();
                result
            })?;
        Ok(RepairStream {
            rx,
            cancel,
            job,
            merge: Merge::default(),
            boundary: None,
            part: None,
        })
    }
}
pub struct RepairStream {
    rx: Receiver<Part>,
    cancel: Arc<ScanProgress>,
    job: thread::JoinHandle<io::Result<()>>,
    merge: Merge,
    boundary: Option<Boundary>,
    part: Option<Part>,
}
#[derive(PartialEq, Eq, Debug)]
pub enum Ready {
    Waiting,
    Slice,
    Finished,
}
impl RepairStream {
    // Journal writes are newer than any buffered enumeration. Protect their names
    // from both replacement and pruning until the walk has passed this directory.
    pub fn accept_file(
        &mut self,
        c: &IndexCoordinator,
        path: &std::path::Path,
        flags: u32,
    ) -> bool {
        if flags & (0x20000 | 0x800 | 7) != 0
            || flags & 0x10000 == 0
            || self.merge.protected_count >= 8192
        {
            return false;
        }
        let Ok((parent, name)) = c.destination(path) else {
            return false;
        };
        if let Some(id) = c.lookup(path)
            && (c.index.is_dir(id) || self.merge.prune == Some(id))
        {
            return false;
        }
        if self
            .merge
            .protected
            .entry(parent)
            .or_default()
            .insert(std::ffi::OsStr::from_bytes(name).to_owned())
        {
            self.merge.protected_count += 1;
        }
        true
    }

    pub fn ready(&mut self) -> Ready {
        if self.part.is_some() {
            return Ready::Slice;
        }
        match self.rx.try_recv() {
            Ok(p) => {
                self.part = Some(p);
                Ready::Slice
            }
            Err(TryRecvError::Empty) => Ready::Waiting,
            Err(TryRecvError::Disconnected) => Ready::Finished,
        }
    }
    /// # Panics
    /// Call after ready returns a slice.
    pub fn resolve_links(&self, c: &IndexCoordinator) -> Vec<Id> {
        self.merge
            .resolve_links(c, self.part.as_ref().expect("ready slice"))
    }
    /// # Errors
    /// Reports invalidated roots and index failures.
    pub fn commit(&mut self, c: &mut IndexCoordinator) -> io::Result<bool> {
        let owners = self.resolve_links(c);
        self.commit_prepared(c, owners)
    }
    /// # Errors
    /// Reports invalidated roots and index failures.
    /// # Panics
    /// Call after ready returns a slice.
    pub fn commit_prepared(
        &mut self,
        c: &mut IndexCoordinator,
        owners: Vec<Id>,
    ) -> io::Result<bool> {
        let part = self.part.as_mut().expect("ready slice");
        let continuation = matches!(part, Part::Rows(_) | Part::End(_));
        if continuation
            && let Some(boundary) = &self.boundary
            && !boundary.current(c, self.merge.prune)
        {
            return Err(io::ErrorKind::Interrupted.into());
        }
        c.index.promote_hardlinks(owners);
        let done = self.merge.step(c, part)?;
        if let Part::Begin(path, _) = part
            && done
        {
            self.boundary = Some(Boundary::new(
                &c.index,
                self.merge.directory.expect("committed directory"),
                std::mem::take(path),
            ));
        } else if continuation && let Some(boundary) = &mut self.boundary {
            boundary.advance(&c.index, self.merge.prune);
        }
        Ok(done)
    }
    // Release page storage after unlocking the catalog.
    pub fn advance(&mut self) {
        self.part = None;
    }
    #[must_use]
    pub fn cancel(self) -> thread::JoinHandle<io::Result<()>> {
        self.cancel.cancelled.store(true, Ordering::Release);
        self.job
    }
    /// # Errors
    /// Reports scan or thread failure.
    pub fn finish(self) -> io::Result<()> {
        self.job
            .join()
            .map_err(|_| io::Error::other("repair thread panicked"))?
    }
}

// The catalog write lock is released between pages. A sibling journal edit
// may be harmless, but neither the parent nor a paused prune cursor may be
// followed into a recycled slot. The synchronous walk has no such boundary.
struct Boundary {
    path: PathBuf,
    directory: Id,
    identity: Metadata,
    revision: (u64, u64),
    trash: u64,
    reuse: u64,
    cursor_name: Vec<u8>,
    cursor_identity: Option<Metadata>,
}
impl Boundary {
    fn new(v: &VolumeIndex, directory: Id, path: PathBuf) -> Self {
        Self {
            path,
            directory,
            identity: v.metadata(directory),
            revision: v.revision(),
            trash: v.trash_epoch(),
            reuse: v.reuse_epoch(),
            cursor_name: Vec::new(),
            cursor_identity: None,
        }
    }
    fn advance(&mut self, v: &VolumeIndex, cursor: Option<Id>) {
        self.revision = v.revision();
        self.trash = v.trash_epoch();
        self.reuse = v.reuse_epoch();
        self.cursor_name.clear();
        self.cursor_identity = cursor.map(|id| {
            self.cursor_name.extend_from_slice(v.name(id));
            v.metadata(id)
        });
    }
    fn current(&self, c: &IndexCoordinator, cursor: Option<Id>) -> bool {
        let v = &c.index;
        if self.revision == v.revision() && self.trash == v.trash_epoch() {
            return true;
        }
        if self.revision.0 != v.revision().0 || c.lookup(&self.path) != Some(self.directory) {
            return false;
        }
        let unchanged = |id, old: Metadata| {
            let now = v.metadata(id);
            same_object(old, now)
                && old.created == now.created
                && !(old.flags ^ now.flags).contains(F::TRASHED)
        };
        unchanged(self.directory, self.identity)
            && v.reused_since(self.reuse)
                .is_some_and(|mut ids| !ids.any(|id| id == self.directory || cursor == Some(id)))
            && cursor.is_none_or(|id| {
                v.live(id)
                    && v.parent(id) == self.directory
                    && v.name(id) == self.cursor_name
                    && self.cursor_identity.is_some_and(|old| unchanged(id, old))
            })
    }
}

#[derive(Default)]
struct Merge {
    directory: Option<Id>,
    offset: usize,
    prune: Option<Id>,
    pruning: bool,
    // Sparse words scale with the widest directory, independent of volume slot IDs.
    seen: HashMap<u32, u64>,
    protected: HashMap<Id, HashSet<OsString>>,
    protected_count: usize,
}
impl Merge {
    fn resolve_links(&self, c: &IndexCoordinator, part: &Part) -> Vec<Id> {
        match part {
            Part::Rows(chunk) => c
                .index
                .find_untracked_hardlinks((self.offset..chunk.len()).map(|i| chunk.get(i).1)),
            Part::Begin(_, meta) => c.index.find_untracked_hardlinks(std::iter::once(*meta)),
            _ => Vec::new(),
        }
    }
    fn begin(
        &mut self,
        c: &mut IndexCoordinator,
        path: &std::path::Path,
        meta: Metadata,
        mut budget: usize,
    ) -> io::Result<bool> {
        let old = c.lookup(path);
        let same = old.filter(|id| same_object(c.index.metadata(*id), meta));
        if same.is_none() && path == c.index.volume.mount {
            return Err(c.invalidate("watched root replaced"));
        }
        let id = if let Some(id) = same {
            c.index.update(id, meta);
            id
        } else {
            if let Some(id) = old
                && !remove(&mut c.index, id, &mut budget)
            {
                return Ok(false);
            }
            let (parent, name) = c.destination(path)?;
            c.index.insert_known_links(parent, name, meta)?
        };
        self.directory = Some(id);
        self.seen.clear();
        Ok(true)
    }

    fn step(&mut self, c: &mut IndexCoordinator, part: &mut Part) -> io::Result<bool> {
        let mut budget = PAGE;
        match part {
            Part::Begin(path, meta) => {
                return self.begin(c, path, *meta, budget);
            }
            Part::Rows(chunk) => {
                let parent = self.directory.expect("directory precedes rows");
                return c.index.edit_batch(|index| {
                    while self.offset < chunk.len() && budget > 0 {
                        let (name, meta) = chunk.get(self.offset);
                        if self
                            .protected
                            .get(&parent)
                            .is_some_and(|names| names.contains(std::ffi::OsStr::from_bytes(name)))
                        {
                            self.offset += 1;
                            budget -= 1;
                            continue;
                        }
                        let Some(id) = upsert(index, parent, name, meta, &mut budget)? else {
                            return Ok(false);
                        };
                        *self.seen.entry(id.0 / 64).or_default() |= 1u64 << (id.0 % 64);
                        self.offset += 1;
                        budget -= 1;
                    }
                    if self.offset != chunk.len() {
                        return Ok(false);
                    }
                    self.offset = 0;
                    Ok(true)
                });
            }
            Part::End(path) => {
                if !self.pruning {
                    self.prune = c
                        .index
                        .children(self.directory.expect("opened directory"))
                        .next();
                    self.pruning = true;
                }
                c.index.edit_batch(|index| {
                    while let Some(id) = self.prune {
                        if budget == 0 {
                            break;
                        }
                        let next = index.next_sibling(id);
                        if self
                            .seen
                            .get(&(id.0 / 64))
                            .is_some_and(|bits| bits & (1u64 << (id.0 % 64)) != 0)
                            || index.flags(id).contains(F::TRASHED)
                            || self.protected.get(&index.parent(id)).is_some_and(|names| {
                                names.contains(std::ffi::OsStr::from_bytes(index.name(id)))
                            })
                        {
                            budget -= 1;
                        } else if !remove(index, id, &mut budget) {
                            break;
                        }
                        self.prune = next;
                    }
                });
                self.pruning = self.prune.is_some();
                if !self.pruning && !c.denials.is_empty() {
                    c.denials.enumerated(path);
                }
                return Ok(!self.pruning);
            }
            Part::Vanished(count) => c.vanished += *count,
            Part::Missing(path) => {
                if *path == c.index.volume.mount {
                    return Err(c.invalidate("watched root unavailable"));
                }
                if c.has_live_trashed_at(path) {
                    return Ok(true);
                }
                if let Some(id) = c.lookup(path) {
                    return Ok(remove(&mut c.index, id, &mut budget));
                }
            }
            Part::Failed(issue) => {
                let (path, error) = issue.take().expect("one commit per issue");
                c.record_issue(path, error, DenialSource::Repair);
            }
        }
        Ok(true)
    }
}
fn upsert(
    index: &mut VolumeIndex,
    parent: Id,
    name: &[u8],
    meta: Metadata,
    budget: &mut usize,
) -> io::Result<Option<Id>> {
    if let Some(id) = index.child(parent, name) {
        let old = index.metadata(id);
        if same_object(old, meta) {
            // Directory sizes are rollups. Darwin reports the directory record itself.
            let mut comparable = meta;
            if meta.flags.contains(F::IS_DIR) {
                comparable.logical = old.logical;
                comparable.allocated = old.allocated;
            }
            if old != comparable {
                index.update(id, meta);
            }
            return Ok(Some(id));
        }
        if !remove(index, id, budget) || *budget == 0 {
            return Ok(None);
        }
    }
    index.insert_known_links(parent, name, meta).map(Some)
}
fn remove(index: &mut VolumeIndex, root: Id, budget: &mut usize) -> bool {
    let mut id = root;
    while *budget > 0 {
        while let Some(child) = index.children(id).next() {
            id = child;
        }
        let parent = index.parent(id);
        index.remove(id);
        *budget -= 1;
        if id == root {
            return true;
        }
        id = parent;
    }
    false
}
