use super::super::{Loaded, schedule::Schedule};
use anyhow::Result;
use fs_events::RawFsEvent;
use fs_index::VolumeId;
use fs_macos::{coordinator::RepairStream, fsevents::Inbox};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    path::PathBuf,
    sync::atomic::AtomicU64,
    thread::JoinHandle,
    time::{Duration, Instant},
};

const MAX_SCANS: usize = 2;
pub(super) const CHECKPOINT: Duration = Duration::from_secs(600);
pub(super) const MIN_CHANGES: u64 = 500;
pub(super) const REPLAY_LIMIT: usize = 8192;

#[derive(Default)]
pub(in crate::engine) struct Metrics {
    pub searches: AtomicU64,
    pub projects: AtomicU64,
    pub finished: AtomicU64,
    pub repairs: AtomicU64,
    pub max_write_us: AtomicU64,
    pub max_slice_us: AtomicU64,
    pub checkpoints: AtomicU64,
}

pub(super) struct Active {
    pub path: PathBuf,
    pub stream: RepairStream,
    pub start: Instant,
}

pub(super) struct Volume {
    pub inbox: Inbox,
    pub queue: Schedule,
    pub active: Option<Active>,
    pub inspection: Option<(PathBuf, crossbeam_channel::Sender<()>)>,
    pub replay: VecDeque<RawFsEvent>,
    pub cursor: u64,
    pub changes: u64,
    pub saved: Instant,
    pub persisted: Option<super::checkpoint::Revision>,
    pub overflows: u64,
    pub failed: bool,
}

impl Volume {
    pub(super) fn finish_inspection(&mut self) -> bool {
        let Some((path, _)) = &self.inspection else {
            return false;
        };
        // A wider journal repair can absorb the selected directory. Never wait
        // for unrelated writes or other pending directories on the volume.
        if self
            .active
            .as_ref()
            .is_some_and(|job| path.starts_with(&job.path))
            || self.queue.covers(path)
        {
            return false;
        }
        let (_, done) = self.inspection.take().expect("pending inspection");
        done.send(()).is_ok()
    }

    pub(super) fn settled(&self) -> bool {
        self.active.is_none()
            && self.queue.empty()
            && self.replay.is_empty()
            && !self.failed
            && !self.inbox.pending()
    }
}

#[derive(Default)]
pub(in crate::engine) struct Activity {
    pub(super) volumes: BTreeMap<VolumeId, Volume>,
    pub(super) last_started: Option<VolumeId>,
    pub(super) retiring: Vec<(VolumeId, JoinHandle<io::Result<()>>)>,
}

impl Activity {
    pub(in crate::engine) fn install(&mut self, id: VolumeId, loaded: &Loaded) {
        self.remove(id);
        self.volumes.insert(
            id,
            Volume {
                inbox: loaded.coordinator.inbox(),
                queue: Schedule::default(),
                active: None,
                inspection: None,
                replay: VecDeque::new(),
                cursor: loaded.index().last_fsevent_id,
                changes: 0,
                saved: Instant::now(),
                persisted: (!loaded.cold)
                    .then(|| super::checkpoint::Revision::read(&loaded.coordinator)),
                overflows: 0,
                failed: false,
            },
        );
    }

    pub(in crate::engine) fn remove(&mut self, id: VolumeId) {
        if let Some(mut volume) = self.volumes.remove(&id) {
            self.cancel(id, &mut volume);
        }
    }

    pub(super) fn cancel(&mut self, id: VolumeId, v: &mut Volume) {
        if let Some(active) = v.active.take() {
            self.retiring.push((id, active.stream.cancel()));
        }
    }

    pub(super) fn available(&self, id: VolumeId) -> bool {
        self.retiring.len() + self.volumes.values().filter(|v| v.active.is_some()).count()
            < MAX_SCANS
            && !self.retiring.iter().any(|(old, _)| *old == id)
    }

    pub(in crate::engine) fn delay(&self, now: Instant) -> Option<Duration> {
        let mut delay = (!self.retiring.is_empty()).then_some(Duration::from_millis(100));
        for (&id, v) in &self.volumes {
            let next = if v.active.is_none() && self.available(id) && !v.queue.empty() {
                v.queue.delay(now)
            } else if v.settled() && v.changes >= MIN_CHANGES {
                Some(CHECKPOINT.saturating_sub(now.duration_since(v.saved)))
            } else {
                None
            };
            delay = delay.into_iter().chain(next).min();
        }
        delay
    }
}

pub(super) fn joined(job: JoinHandle<io::Result<()>>) -> Result<()> {
    match job
        .join()
        .map_err(|_| anyhow::anyhow!("repair thread panicked"))?
    {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(()),
        Err(e) => Err(e.into()),
    }
}

#[derive(Default)]
pub(super) struct Delta {
    flags: u8,
    pub changed: u64,
    pub maintenance: u64,
    pub checkpointed: bool,
}

impl Delta {
    pub const SEARCH: u8 = 1;
    pub const DISK: u8 = 2;
    pub const VOLUMES: u8 = 4;
    pub const TRASH: u8 = 8;

    pub fn mark(&mut self, flag: u8, on: bool) {
        if on {
            self.flags |= flag;
        }
    }

    pub const fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }
}

#[cfg(test)]
impl Activity {
    pub(in crate::engine) fn checkpoint_due(&mut self, id: VolumeId) {
        let v = self.volumes.get_mut(&id).unwrap();
        v.saved = Instant::now().checked_sub(CHECKPOINT).unwrap();
        v.changes = MIN_CHANGES;
    }
}
