use super::{
    Delta, IndexCoordinator, Instant, Relaxed, Result, State, Volume, VolumeId, Worker, json,
};
use fs_events::{LiveEvent, Origin};
use fs_macos::fsevents::OWN_EVENT;
use std::{collections::VecDeque, path::Path};

// The journal cursor alone can advance on unrelated filesystem activity.
// Leaving an older cursor on disk is safe: the next launch replays from
// that exact snapshot. Never advance the durable cursor independently.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::engine) struct Revision {
    edits: u64,
    trash: u64,
    denials: u64,
    errors: usize,
    local_errors: u64,
    coverage: bool,
}
impl Revision {
    pub(super) fn read(c: &IndexCoordinator) -> Self {
        Self {
            edits: c.index.edits(),
            trash: c.index.trash_epoch(),
            denials: c.denials.revision(),
            errors: c.scan_errors.len(),
            local_errors: c.local_errors,
            coverage: c.coverage_known,
        }
    }
}

impl Volume {
    pub(in crate::engine) fn record_checkpoint(&mut self, stamp: Revision) {
        self.persisted = Some(stamp);
        self.changes = 0;
    }

    pub(super) fn include_edits(&mut self, delta: &Delta) {
        if delta.checkpointed {
            return;
        }
        self.changes += delta.changed - delta.maintenance;
        if let Some(version) = &mut self.persisted {
            version.edits += delta.maintenance;
        }
    }
}

// This filter runs **after** the coordinator has applied every operation to
// the searchable index. Do not mask Trash, file actions or user documents.
// The OS can only mark live events; old snapshots replay their own rename.
fn maintenance(home: &Path, event: &LiveEvent, known_snapshot: &impl Fn(&Path) -> bool) -> bool {
    let Origin::Journal { flags, replay, .. } = event.origin else {
        return false;
    };
    let own = flags & OWN_EVENT != 0;
    if (!own && !replay) || event.kind == fs_events::EventKind::Rescan {
        return false;
    }
    let Ok(relative) = event.path.strip_prefix(home) else {
        return false;
    };
    let Some(name) = relative.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    match relative.parent().and_then(Path::to_str) {
        Some("Library/Caches/Folira/snapshots") => known_snapshot(&event.path),
        Some("Library/Application Support/Folira") if own => {
            matches!(
                name,
                "preferences.json"
                    | "search.json"
                    | "trash_state.json"
                    | "trash_state.json.tmp"
                    | "mcp.desktop.lock"
                    | "mcp.socket"
            ) || name.starts_with(crate::persistence::TEMP_PREFIX)
        }
        Some("Library/Caches/Folira") if own => {
            name == "updates-v1.json" || name.starts_with(crate::persistence::TEMP_PREFIX)
        }
        Some("Library/Logs/Folira") if own => matches!(
            name,
            "folira.log" | "folira.log.1" | "folira.log.2" | "folira-diag.jsonl"
        ),
        _ => false,
    }
}

impl Delta {
    pub(super) fn filter_maintenance(
        &mut self,
        home: &Path,
        events: &mut (VecDeque<LiveEvent>, u64),
        repair: bool,
        edits: u64,
        known_snapshot: impl Fn(&Path) -> bool,
    ) {
        let complete = events.1 == 0 && !events.0.is_empty();
        events.0.retain(|e| !maintenance(home, e, &known_snapshot));
        // A repair, lossy delivery or mixed batch may include additional
        // edits that have no one-to-one correspondence to visible events.
        if !repair && complete && events.0.is_empty() {
            self.maintenance += edits;
        }
    }
}

impl Worker {
    pub(super) fn owns_snapshot(&self, path: &Path) -> bool {
        self.catalog
            .read()
            .expect("catalog")
            .volumes
            .values()
            .any(|v| fs_index::snapshot::SnapshotFile::matches_path(&v.cache, path))
    }
    pub(super) fn save_if_changed(&self, id: VolumeId, volume: &Volume) -> Result<()> {
        let clean = {
            let catalog = self.catalog.read().expect("catalog");
            let loaded = &catalog.volumes[&id];
            (volume.changes == 0 && volume.persisted == Some(Revision::read(&loaded.coordinator)))
                .then(|| loaded.cache.clone())
        };
        if let Some(path) = clean
            && path.try_exists()?
        {
            return Ok(());
        }
        self.checkpoint(id, "shutdown").map(|_| ())
    }
    pub(in crate::engine) fn initial_checkpoint(&mut self, id: VolumeId) {
        match self.checkpoint(id, "initial") {
            Ok(Some(saved)) => self
                .activity
                .volumes
                .get_mut(&id)
                .expect("installed volume")
                .record_checkpoint(saved),
            Ok(None) => (),
            Err(e) => self.failure(id, &e),
        }
    }
    pub(super) fn checkpoint(&self, id: VolumeId, reason: &str) -> Result<Option<Revision>> {
        let start = Instant::now();
        let cache = {
            let catalog = self.catalog.read().expect("catalog");
            let loaded = &catalog.volumes[&id];
            if loaded.coordinator.state == State::NeedsRescan || loaded.index().last_fsevent_id == 0
            {
                return Ok(None);
            }
            loaded.cache.clone()
        };
        std::fs::create_dir_all(cache.parent().expect("snapshot directory"))?;
        let snapshot = fs_index::snapshot::SnapshotFile::create(&cache)?;
        let (cursor, revision) = {
            let catalog = self.catalog.read().expect("catalog");
            let coordinator = &catalog.volumes[&id].coordinator;
            coordinator.encode_snapshot(&snapshot)?;
            (
                coordinator.index.last_fsevent_id,
                Revision::read(coordinator),
            )
        };
        let result = snapshot.commit();
        self.log.info(||json!({"event":"checkpoint","reason":reason,"volume":id.0,"cursor":cursor,"elapsed_ms":start.elapsed().as_millis(),"error":result.as_ref().err().map(ToString::to_string)}));
        result?;
        self.metrics.checkpoints.fetch_add(1, Relaxed);
        Ok(Some(revision))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs_events::EventKind;
    use fs_index::snapshot::SnapshotFile;
    const HOME: &str = "/Users/example";

    fn journal(path: &str, flags: u32, replay: bool) -> LiveEvent {
        LiveEvent {
            timestamp_us: 0,
            path: Path::new(HOME).join(path),
            kind: EventKind::Modified,
            origin: Origin::Journal {
                volume: 1,
                id: 7,
                flags,
                replay,
                ext_id: 0,
                before: None,
                after: None,
            },
        }
    }

    fn snapshot(path: &Path) -> bool {
        SnapshotFile::matches_path(
            &fs_index::snapshot::cache_path(Path::new(HOME), "test-volume"),
            path,
        )
    }

    #[test]
    fn only_private_files_and_known_snapshot_replays_are_maintenance() {
        let hidden = |event| maintenance(Path::new(HOME), &event, &snapshot);
        for name in [
            "Library/Application Support/Folira/preferences.json",
            "Library/Application Support/Folira/search.json",
            "Library/Application Support/Folira/.folira-write-123abc",
            "Library/Logs/Folira/folira.log.1",
            "Library/Caches/Folira/updates-v1.json",
        ] {
            assert!(hidden(journal(name, OWN_EVENT, false)));
            assert!(!hidden(journal(name, 0, false)));
            assert!(!hidden(journal(name, 0, true)));
        }
        for name in ["test-volume.idx", "test-volume.idx.12.998.tmp"] {
            let path = format!("Library/Caches/Folira/snapshots/{name}");
            assert!(hidden(journal(&path, 0, true)));
            assert!(hidden(journal(&path, OWN_EVENT, false)));
            assert!(!hidden(journal(&path, 0, false)));
            let mut e = journal(&path, OWN_EVENT, false);
            e.kind = EventKind::Rescan;
            assert!(!hidden(e));
        }
        for path in [
            "Downloads/preferences.json",
            ".Trash/search.json",
            "Library/Application Support/Folira/user.json",
            "Library/Caches/Folira/snapshots/test-volume.idx.12.3.tmp.bak",
            "Library/Caches/Folira/snapshots/test-volume.idx.tmp",
            "Library/Caches/Folira/snapshots/other.idx",
            "Library/Caches/Folira/snapshots/data/test-volume.idx",
            "/Users/somebody/Library/Logs/Folira/folira.log",
        ] {
            assert!(!hidden(journal(path, OWN_EVENT, false)));
            assert!(!hidden(journal(path, 0, true)));
        }
    }

    #[test]
    fn mixed_lossy_and_repair_batches_still_require_a_checkpoint() {
        for (repair, lost, external) in [
            (false, 0, false),
            (true, 0, false),
            (false, 4, false),
            (false, 0, true),
        ] {
            let mut delta = Delta::default();
            let mut events = (
                VecDeque::from([journal("Library/Logs/Folira/folira.log", OWN_EVENT, false)]),
                lost,
            );
            if external {
                events
                    .0
                    .push_back(journal("Downloads/file", OWN_EVENT, false));
            }
            delta.filter_maintenance(Path::new(HOME), &mut events, repair, 3, snapshot);
            assert_eq!(events.0.len(), usize::from(external));
            assert_eq!(events.1, lost);
            assert_eq!(
                delta.maintenance,
                if repair || lost != 0 || external {
                    0
                } else {
                    3
                }
            );
        }
    }
}
