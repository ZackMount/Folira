use super::{
    GAP, HISTORY, INVALIDATED, IndexCoordinator, Policy, Repair, State, apfs, kind, same_object,
};
use fs_events::{EventKind, RawFsEvent};
use fs_index::{EntryFlags as F, EntryId, Metadata};
use std::{
    collections::HashMap,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

pub struct Probe {
    event: RawFsEvent,
    target: PathBuf,
    policy: Arc<Policy>,
}
pub struct Observation {
    event: RawFsEvent,
    target: PathBuf,
    meta: io::Result<Option<Metadata>>,
    time: i64,
}
impl Probe {
    /// # Errors
    /// Reports a system clock outside the journal timestamp range.
    pub fn inspect(self) -> io::Result<Observation> {
        let time = i64::try_from(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_micros(),
        )
        .map_err(io::Error::other)?;
        let meta = if self.event.flags & (INVALIDATED | HISTORY) != 0 {
            Ok(None)
        } else {
            match fs::symlink_metadata(&self.target) {
                Ok(m) => Ok(self
                    .policy
                    .accepts(m.dev())
                    .then(|| apfs::metadata(&m, &self.policy))),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    Ok(None)
                }
                Err(e) => Err(e),
            }
        };
        Ok(Observation {
            event: self.event,
            target: self.target,
            meta,
            time,
        })
    }
}
impl IndexCoordinator {
    #[must_use]
    pub fn visible_path(&self, path: &Path) -> PathBuf {
        self.policy.visible(path)
    }
    #[must_use]
    pub fn covers(&self, path: &Path) -> bool {
        path.starts_with(&self.index.volume.mount) && !self.policy.excluded(path)
    }
    /// # Panics
    /// A path below the watched mount must have a parent.
    #[must_use]
    pub fn plan(&self, batch: &[RawFsEvent]) -> Vec<Probe> {
        let mut probes: Vec<Probe> = vec![];
        let mut positions = HashMap::new();
        let root = &self.index.volume.mount;
        for raw in batch {
            let mut event = raw.clone();
            event.path = self.policy.visible(&raw.path);
            let mut target = event.path.clone();
            if event.flags & (HISTORY | INVALIDATED) == 0 {
                if !self.covers(&target) {
                    continue;
                }
                while target != *root {
                    let parent = target.parent().expect("descendant");
                    if self.lookup(parent).is_some_and(|id| self.index.is_dir(id)) {
                        break;
                    }
                    target.pop();
                }
                // A missing ancestor is reconciled as a directory, never by following a symlink.
                if event.flags & 0x800 == 0 {
                    if let Some(&i) = positions.get(&event.path) {
                        let prior: &mut Probe = &mut probes[i];
                        prior.event.flags |= event.flags;
                        prior.event.id = prior.event.id.max(event.id);
                        continue;
                    }
                    positions.insert(event.path.clone(), probes.len());
                } else {
                    positions.clear();
                }
            } else {
                positions.clear();
            }
            probes.push(Probe {
                event,
                target,
                policy: self.policy.clone(),
            });
        }
        probes
    }
    pub fn resolve_hardlinks(&self, observations: &[Observation]) -> Vec<EntryId> {
        self.index
            .find_untracked_hardlinks(observations.iter().filter_map(|obs| match obs.meta {
                Ok(Some(metadata)) => Some(metadata),
                Ok(None) | Err(_) => None,
            }))
    }
    /// # Errors
    /// Reports journal invalidation and index capacity failures.
    pub fn commit(&mut self, observations: Vec<Observation>) -> io::Result<Vec<Repair>> {
        let owners = self.resolve_hardlinks(&observations);
        self.commit_prepared(observations, owners)
    }
    /// The single owner prepares hard-link promotions under a shared lock.
    /// # Errors
    /// Reports journal invalidation and index capacity failures.
    pub fn commit_prepared(
        &mut self,
        observations: Vec<Observation>,
        owners: Vec<EntryId>,
    ) -> io::Result<Vec<Repair>> {
        if self.state == State::NeedsRescan {
            return Err(io::Error::other("invalidated index"));
        }
        self.index.promote_hardlinks(owners);
        self.index.begin_batch();
        let result = self.commit_batch(observations);
        self.index.finish_batch();
        result
    }
    fn commit_batch(&mut self, observations: Vec<Observation>) -> io::Result<Vec<Repair>> {
        let mut repairs = vec![];
        let mut pending = observations.into_iter().peekable();
        while let Some(obs) = pending.next() {
            let event = &obs.event;
            if event.flags & INVALIDATED != 0 {
                return Err(self.invalidate("journal wrapped or watched root changed"));
            }
            if event.flags & HISTORY != 0 {
                self.state = State::Live;
                continue;
            }
            if let Some(next) = pending.peek()
                && self.paired_move(&obs, next)?
            {
                pending.next();
                continue;
            }
            let target = &obs.target;
            let meta = match obs.meta {
                Ok(m) => m,
                Err(e) => {
                    self.issue(obs.target, e);
                    continue;
                }
            };
            let old = self.lookup(target);
            let same = old
                .zip(meta)
                .is_some_and(|(id, m)| same_object(self.index.metadata(id), m));
            if target == &self.index.volume.mount && !same {
                return Err(self.invalidate("watched root removed or replaced"));
            }
            let previous = self.lookup(&event.path);
            let before = previous.map(|id| self.index.observed_logical(id));
            let ext = previous.map(|id| self.index.ext(id));
            let replacing_tree = !same && old.is_some_and(|id| self.index.is_dir(id));
            let directory = meta
                .is_some_and(|m| m.flags.contains(F::IS_DIR) && !m.flags.contains(F::IS_DATALESS));
            let pending_before = repairs.len();
            if replacing_tree || directory && (!same || event.flags & GAP != 0) {
                repairs.push(self.repair(
                    target.clone(),
                    if event.flags & GAP != 0 {
                        "gap"
                    } else {
                        "directory"
                    },
                ));
            } else if let Some(m) = meta {
                if same {
                    self.index.update(old.expect("matched entry"), m);
                } else if let Ok((parent, name)) = self.destination(target) {
                    if let Some(id) = old {
                        self.index.remove(id);
                    }
                    self.index.insert_known_links(parent, name, m)?;
                } else {
                    repairs.push(self.repair(self.index.volume.mount.clone(), "parent changed"));
                }
            } else if let Some(id) = old {
                self.index.remove(id);
            }
            if repairs.len() != pending_before {
                if self.deferred.len() == fs_events::CAPACITY {
                    self.deferred.pop_front();
                    self.lost_events += 1;
                }
                self.deferred.push_back(self.journal_event(
                    obs.time,
                    event,
                    ext.unwrap_or(0),
                    before,
                    None,
                    EventKind::Rescan,
                ));
                continue;
            }
            let current = self.lookup(&event.path);
            let after = current.map(|id| self.index.logical(id));
            let ext = current
                .map(|id| self.index.ext(id))
                .or(ext)
                .unwrap_or(u16::MIN);
            self.publish(self.journal_event(
                obs.time,
                event,
                ext,
                before,
                after,
                kind(event.flags, before, after),
            ));
        }
        Ok(repairs)
    }
    fn paired_move(&mut self, old: &Observation, new: &Observation) -> io::Result<bool> {
        let rename = |o: &Observation| {
            o.event.flags & (0x800 | INVALIDATED | HISTORY | GAP) == 0x800
                && o.target == o.event.path
        };
        if !rename(old) || !rename(new) {
            return Ok(false);
        }
        let Some(id) = self.lookup(&old.target) else {
            return Ok(false);
        };
        let Ok(Some(meta)) = new.meta else {
            return Ok(false);
        };
        if self.lookup(&new.target).is_some()
            || !same_object(self.index.metadata(id), meta)
            || meta.flags.contains(F::MULTILINK)
        {
            return Ok(false);
        }
        let (parent, name) = self.destination(&new.target)?;
        let before = self.index.observed_logical(id);
        let ext = self.index.ext(id);
        self.index.move_entry(id, parent, name)?;
        self.index.update(id, meta);
        self.publish(self.journal_event(
            old.time,
            &old.event,
            ext,
            Some(before),
            None,
            EventKind::Renamed,
        ));
        self.publish(self.journal_event(
            new.time,
            &new.event,
            self.index.ext(id),
            None,
            Some(self.index.logical(id)),
            EventKind::Renamed,
        ));
        Ok(true)
    }
}
