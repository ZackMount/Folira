use fs_macos::coordinator::Repair;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(super) struct Pending {
    pub repair: Repair,
    pub merged: u64,
    due: Instant,
}
#[derive(Default)]
pub(super) struct Schedule {
    waiting: BTreeMap<PathBuf, Pending>,
    recent: BTreeMap<PathBuf, (Instant, usize)>,
}
impl Schedule {
    pub fn rebind(&mut self, c: &fs_macos::coordinator::IndexCoordinator) {
        self.waiting.retain(|path, pending| {
            if !c.covers(path) {
                return false;
            }
            pending.repair = c.repair(path.clone(), pending.repair.reason);
            true
        });
    }
    pub fn full(&self) -> bool {
        self.waiting.len() >= 4096
    }
    pub fn empty(&self) -> bool {
        self.waiting.is_empty()
    }
    pub fn covers(&self, path: &Path) -> bool {
        path.ancestors().any(|p| self.waiting.contains_key(p))
    }
    pub fn delay(&self, now: Instant) -> Option<Duration> {
        self.waiting
            .values()
            .map(|p| p.due.saturating_duration_since(now))
            .min()
    }
    pub fn enqueue(&mut self, repair: Repair, now: Instant) {
        for ancestor in repair.path.ancestors() {
            if let Some(old) = self.waiting.get_mut(ancestor) {
                old.merged += 1;
                return;
            }
        }
        let mut merged = 0;
        let covered: Vec<_> = self
            .waiting
            .range(repair.path.clone()..)
            .take_while(|(path, _)| path.starts_with(&repair.path))
            .map(|(path, _)| path.clone())
            .collect();
        for child in covered {
            merged += self.waiting.remove(&child).expect("covered").merged + 1;
        }
        let mut due = now
            + if repair.reason == "gap" {
                Duration::from_millis(250)
            } else {
                Duration::ZERO
            };
        for ancestor in repair.path.ancestors() {
            if let Some(&(last, level)) = self.recent.get(ancestor)
                && now.duration_since(last) < Duration::from_secs(60)
            {
                due = due.max(last + Duration::from_secs([2, 5, 15, 30][level]));
            }
        }
        self.waiting.insert(
            repair.path.clone(),
            Pending {
                repair,
                merged,
                due,
            },
        );
    }
    pub fn take(&mut self, now: Instant) -> Option<Pending> {
        let path = self
            .waiting
            .iter()
            .min_by_key(|(_, p)| p.due)
            .filter(|(_, p)| p.due <= now)?
            .0
            .clone();
        self.waiting.remove(&path)
    }
    pub fn completed(&mut self, path: &Path, now: Instant) {
        let last = self
            .recent
            .get(path)
            .filter(|(t, _)| now.duration_since(*t) < Duration::from_secs(60));
        let level = last.map_or(0, |(_, level)| (level + 1).min(3));
        let next = now + Duration::from_secs([2, 5, 15, 30][level]);
        for (child, pending) in &mut self.waiting {
            if child.starts_with(path) {
                pending.due = pending.due.max(next);
            }
        }
        if self.recent.len() >= 4096 {
            self.recent
                .retain(|_, (last, _)| now.duration_since(*last) < Duration::from_secs(60));
            if self.recent.len() >= 4096 {
                let oldest = self
                    .recent
                    .iter()
                    .min_by_key(|(_, (last, _))| last)
                    .expect("full")
                    .0
                    .clone();
                self.recent.remove(&oldest);
            }
        }
        self.recent.insert(path.to_owned(), (now, level));
    }
}

#[test]
fn nested_gaps_debounce_and_back_off() -> anyhow::Result<()> {
    use fs_macos::{apfs, coordinator::IndexCoordinator, scanner::ScanProgress};
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let c = IndexCoordinator::rescan_volume(
        apfs::volume(fs_index::VolumeId(1), &root)?,
        &ScanProgress::default(),
    )?;
    let mut queue = Schedule::default();
    let mut now = Instant::now();
    for sub in ["a/b", "a", "", "a/b", ""] {
        queue.enqueue(c.repair(root.join(sub), "gap"), now);
    }
    assert!(queue.take(now + Duration::from_millis(249)).is_none());
    now += Duration::from_millis(250);
    let pending = queue.take(now).unwrap();
    assert_eq!(pending.repair.path, root);
    assert_eq!(pending.merged, 4);
    assert!(queue.empty());
    for seconds in [2, 5, 15, 30, 30] {
        queue.enqueue(c.repair(root.clone(), "gap"), now);
        queue.completed(&root, now);
        now += Duration::from_secs(seconds);
        assert!(
            queue
                .take(now.checked_sub(Duration::from_millis(1)).unwrap())
                .is_none()
        );
        assert!(queue.take(now).is_some());
    }
    Ok(())
}
