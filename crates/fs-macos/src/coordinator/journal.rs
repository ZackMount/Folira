use super::{
    GAP, HISTORY, INVALIDATED, IndexCoordinator, Policy, Repair, State, apfs, kind, same_object,
    trash::{path_exists_same_object, trash_entry_live_on_disk},
};
use crate::{
    actions::{self, TrashedItem},
    denials::DenialSource,
};
use fs_events::{EventKind, RawFsEvent};
use fs_index::{EntryFlags as F, EntryId, Metadata};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs, io,
    os::{
        macos::fs::MetadataExt as MacMetadata,
        unix::{ffi::OsStringExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

pub struct Probe {
    event: RawFsEvent,
    target: PathBuf,
    policy: Arc<Policy>,
    peer_check: bool,
}
pub struct Observation {
    event: RawFsEvent,
    target: PathBuf,
    meta: io::Result<Option<Metadata>>,
    time: i64,
    peer_check: bool,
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
            peer_check: self.peer_check,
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
        let mut peer_seen = HashSet::new();
        let mut path_buf = Vec::new();
        let root = &self.index.volume.mount;
        for raw in batch {
            let mut event = raw.clone();
            event.path = self.policy.visible(&raw.path);
            let mut target = event.path.clone();
            let mut covered = false;
            if event.flags & (HISTORY | INVALIDATED) == 0 {
                let trash_watch = (event.flags & 0x800 != 0
                    && actions::is_trash_entry_path(&target))
                    || (!self.trashed_by_trash.is_empty()
                        && (self.trashed_by_trash.contains_key(&target)
                            || actions::is_trash_dir_path(&target)));
                covered = self.covers(&target);
                if !covered && !trash_watch {
                    continue;
                }
                if covered {
                    while target != *root {
                        let parent = target.parent().expect("descendant");
                        if self.lookup(parent).is_some_and(|id| self.index.is_dir(id)) {
                            break;
                        }
                        target.pop();
                    }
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
            let event_id = event.id;
            let event_flags = event.flags;
            let check_hardlink_peers = covered
                && target == event.path
                && event_flags & (HISTORY | INVALIDATED) == 0
                && event_flags & (0x200 | 0x10_0000 | 0x20_0000) != 0;
            let peer_target = check_hardlink_peers.then(|| target.clone());
            probes.push(Probe {
                event,
                target,
                policy: self.policy.clone(),
                peer_check: false,
            });
            // Darwin `fseventsd` can coalesce/drop unlink events for sibling hardlinks to the
            // same inode within one latency window. Probe indexed peers off-lock so dead sibling
            // hardlinks are reconciled immediately without spurious events for surviving links.
            if let Some(ref primary) = peer_target
                && let Some(id) = self.lookup(primary)
                && self.index.flags(id).contains(F::MULTILINK)
            {
                for peer in self.index.links(id) {
                    if peer == id {
                        continue;
                    }
                    path_buf.clear();
                    self.index.write_path(peer, false, &mut path_buf);
                    let peer_path =
                        PathBuf::from(OsString::from_vec(std::mem::take(&mut path_buf)));
                    if !positions.contains_key(&peer_path) && peer_seen.insert(peer_path.clone()) {
                        probes.push(Probe {
                            event: RawFsEvent {
                                id: event_id,
                                flags: 0x1_0200,
                                path: peer_path.clone(),
                            },
                            target: peer_path,
                            policy: self.policy.clone(),
                            peer_check: true,
                        });
                    }
                }
            }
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
            if obs.event.flags & INVALIDATED != 0 {
                return Err(self.invalidate("journal wrapped or watched root changed"));
            }
            if obs.event.flags & HISTORY != 0 {
                self.state = State::Live;
                continue;
            }
            if !obs.peer_check
                && let Some(next) = pending.peek()
                && !next.peer_check
                && self.paired_move(&obs, next, &mut repairs)?
            {
                pending.next();
                continue;
            }
            self.commit_observation(obs, &mut repairs)?;
        }
        Ok(repairs)
    }
    fn commit_observation(
        &mut self,
        obs: Observation,
        repairs: &mut Vec<Repair>,
    ) -> io::Result<()> {
        let event = &obs.event;
        let target = &obs.target;
        let meta = match obs.meta {
            Ok(m) => m,
            Err(e) => {
                self.record_issue(obs.target, e, DenialSource::Journal);
                return Ok(());
            }
        };
        if self.handle_trashed_observation(target, meta) || !self.covers(target) {
            return Ok(());
        }
        let old = self.lookup(target);
        let same = old
            .zip(meta)
            .is_some_and(|(id, m)| same_object(self.index.metadata(id), m));
        if obs.peer_check {
            if let Some(m) = meta {
                if same
                    && let Some(id) = old
                    && self.index.metadata(id) != m
                {
                    self.index.update(id, m);
                }
                return Ok(());
            }
            if old.is_none() {
                return Ok(());
            }
        }
        if target == &self.index.volume.mount && !same {
            return Err(self.invalidate("watched root removed or replaced"));
        }
        let previous = self.lookup(&event.path);
        let before = previous.map(|id| self.index.observed_logical(id));
        let ext = previous.map(|id| self.index.ext(id));
        let replacing_tree = !same && old.is_some_and(|id| self.index.is_dir(id));
        let directory =
            meta.is_some_and(|m| m.flags.contains(F::IS_DIR) && !m.flags.contains(F::IS_DATALESS));
        let collapsed_descendant = *target != event.path;
        let pending_before = repairs.len();
        // If `plan()` collapsed a descendant event up to an ancestor missing at plan time and
        // an earlier event in this same batch (e.g. a paired directory rename) placed that
        // ancestor into the index, repair the ancestor so moved/edited descendants never go stale.
        if replacing_tree || directory && (!same || event.flags & GAP != 0 || collapsed_descendant)
        {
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
            self.defer_observation(&obs, ext.unwrap_or(0), before);
            return Ok(());
        }
        let current = self.lookup(&event.path);
        let after = current.map(|id| self.index.logical(id));
        let ext = current
            .map(|id| self.index.ext(id))
            .or(ext)
            .unwrap_or(u32::MIN);
        self.publish(self.journal_event(
            obs.time,
            event,
            ext,
            before,
            after,
            kind(event.flags, before, after),
        ));
        Ok(())
    }
    fn handle_trashed_observation(&mut self, target: &Path, meta: Option<Metadata>) -> bool {
        if let Some(orig) = self.trashed_by_trash.get(target).cloned() {
            if meta.is_none() {
                let item = self.unregister_trashed_original(&orig);
                if let Some(id) = self.lookup(&orig) {
                    if item
                        .as_ref()
                        .is_some_and(|tracked| path_exists_same_object(&orig, tracked))
                    {
                        self.index.set_trashed_subtree(id, false);
                    } else if self.index.is_trashed(id) {
                        self.index.remove(id);
                    }
                }
            }
            // Never insert a duplicate copy under `.Trash` while represented in place at `orig`.
            return true;
        }
        if !self.trashed_by_trash.is_empty() && actions::is_trash_dir_path(target) {
            self.sweep_trashed_under(target);
            if !self.covers(target) {
                return true;
            }
        }
        if let Some((anc, item)) = self.find_trashed_ancestor(target) {
            if anc == target {
                if let Some(m) = meta {
                    let same = self
                        .lookup(target)
                        .is_some_and(|id| same_object(self.index.metadata(id), m));
                    self.unregister_trashed_original(&anc);
                    if same && let Some(id) = self.lookup(target) {
                        self.index.set_trashed_subtree(id, false);
                        if self.index.metadata(id) != m {
                            self.index.update(id, m);
                        }
                        return true;
                    }
                    // Replaced by a brand-new live object at the same path; let normal commit run.
                    return false;
                }
                if trash_entry_live_on_disk(&item) {
                    return true;
                }
                self.unregister_trashed_original(&anc);
                return false;
            }
            // Descendant of a tracked trashed folder.
            if meta.is_none() && trash_entry_live_on_disk(&item) {
                return true;
            }
            if let Some(m) = meta
                && let Some(id) = self.lookup(target)
                && same_object(self.index.metadata(id), m)
            {
                self.index.set_trashed_subtree(id, false);
                if self.index.metadata(id) != m {
                    self.index.update(id, m);
                }
                return true;
            }
        }
        false
    }
    fn defer_observation(&mut self, obs: &Observation, ext: u32, before: Option<u64>) {
        if self.deferred.len() == super::PENDING_EVENT_CAP {
            self.deferred.pop_front();
            self.lost_events += 1;
        }
        self.deferred.push_back(self.journal_event(
            obs.time,
            &obs.event,
            ext,
            before,
            None,
            EventKind::Rescan,
        ));
    }
    fn paired_move(
        &mut self,
        old: &Observation,
        new: &Observation,
        repairs: &mut Vec<Repair>,
    ) -> io::Result<bool> {
        let rename = |o: &Observation| {
            o.event.flags & (0x800 | INVALIDATED | HISTORY | GAP) == 0x800
                && o.target == o.event.path
        };
        if !rename(old) || !rename(new) {
            return Ok(false);
        }
        let Ok(Some(meta)) = new.meta else {
            return Ok(false);
        };
        // External/Finder Put Back: Trash -> original path clears `TRASHED` in place.
        if actions::is_trash_entry_path(&old.target)
            && !actions::is_trash_entry_path(&new.target)
            && self.trashed_by_trash.get(&old.target) == Some(&new.target)
            && let Some(id) = self.lookup(&new.target)
            && same_object(self.index.metadata(id), meta)
        {
            self.unregister_trashed_original(&new.target);
            self.index.set_trashed_subtree(id, false);
            if self.index.metadata(id) != meta {
                self.index.update(id, meta);
            }
            return Ok(true);
        }
        let Some(id) = self.lookup(&old.target) else {
            return Ok(false);
        };
        if !same_object(self.index.metadata(id), meta) || meta.flags.contains(F::MULTILINK) {
            return Ok(false);
        }
        // A fresh object may already occupy the old path, including after a
        // move to Trash. Apply both observations separately in that case.
        let Ok(previous) = old.meta else {
            return Ok(false);
        };
        if previous.is_some_and(|m| !same_object(m, meta) || m.created != meta.created) {
            return Ok(false);
        }
        // Moving into macOS Trash (from Folira or Finder): keep the entry frozen in its original
        // folder with `EntryFlags::TRASHED` so Treemap never jumps or re-layouts.
        if !actions::is_trash_entry_path(&old.target) && actions::is_trash_entry_path(&new.target) {
            if let Ok(fs_meta) = fs::symlink_metadata(&new.target) {
                self.mark_trashed(TrashedItem {
                    original_path: old.target.clone(),
                    trash_path: new.target.clone(),
                    inode: fs_meta.ino(),
                    device: fs_meta.dev(),
                    created: apfs::normalize_birthtime(fs_meta.st_birthtime()),
                });
                let before = self.index.observed_logical(id);
                let ext = self.index.ext(id);
                self.publish(self.journal_event(
                    old.time,
                    &old.event,
                    ext,
                    Some(before),
                    Some(before),
                    EventKind::Renamed,
                ));
                return Ok(true);
            }
            return Ok(false);
        }
        if !self.covers(&new.target) || self.lookup(&new.target).is_some() {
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
        // FSEvents may report coalesced writes under the vanished staging name.
        // Keep the moved IDs, then reconcile only the destination off-lock before
        // publishing its size or advancing the journal checkpoint.
        if meta.flags.contains(F::IS_DIR) && !meta.flags.contains(F::IS_DATALESS) {
            repairs.push(self.repair(new.target.clone(), "directory rename"));
            self.defer_observation(new, self.index.ext(id), None);
            return Ok(true);
        }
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
