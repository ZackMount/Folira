use super::{Catalog, Error, Jobs, Outcome, Revision, Snapshot, VolumeId, Work};
use fs_index::{IndexView, ReadSnapshot};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering::Acquire;

/// Captured while the same catalog read guard covers both the row order and
/// every volume. Dropping the worker releases the saved versions, even if the
/// UI still holds the completion handle.
pub(in crate::unified) struct Pinned {
    indices: BTreeMap<VolumeId, ReadSnapshot>,
}

impl Pinned {
    pub(in crate::unified) fn capture(c: &Catalog, snapshot: &Snapshot) -> Self {
        let indices = snapshot
            .revisions
            .iter()
            .map(|r| (r.volume, c.volumes[&r.volume].index().pin()))
            .collect();
        Self { indices }
    }

    // Encoded rows and immutable extension reports need only access checks.
    pub(in crate::unified) fn owned() -> Self {
        Self {
            indices: BTreeMap::new(),
        }
    }

    pub(super) fn validate(jobs: &Jobs, c: &Catalog, snapshot: &Snapshot) -> Outcome<()> {
        if snapshot.policy != c.policy || snapshot.policy != jobs.policy.load(Acquire) {
            return Err(Error::Stale);
        }
        for stamp in &snapshot.revisions {
            let loaded = c.volumes.get(&stamp.volume).ok_or(Error::Stale)?;
            let now = Revision::new(loaded);
            // Edits and Trash transitions are represented by the snapshot. A
            // remount, rescan or changed coverage still invalidates the export.
            if now.index.0 != stamp.index.0
                || now.state != stamp.state
                || now.denials != stamp.denials
                || now.incomplete != stamp.incomplete
            {
                return Err(Error::Stale);
            }
        }
        Ok(())
    }
}

impl Work {
    pub(in crate::unified) fn view<'a>(
        &'a self,
        c: &'a Catalog,
        volume: VolumeId,
    ) -> IndexView<'a> {
        let index = c.volumes[&volume].index();
        match &self.pinned {
            Some(frozen) => frozen.indices[&volume]
                .view(index)
                .expect("validated snapshot instance"),
            None => index.view(),
        }
    }
}
