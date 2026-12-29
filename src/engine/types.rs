use crate::disk::Projection;
use fs_index::{GlobalEntryId as Key, VolumeId, VolumeIndex as Index};
use fs_macos::{
    coordinator::IndexCoordinator,
    volumes::{Mount, VolumeErrorKind},
};
use fs_query::{
    parser::{self, ParseError},
    volumes::MergedRows as Rows,
};
use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

pub struct Loaded {
    pub(super) cold: bool,
    pub coordinator: IndexCoordinator,
    pub cache: PathBuf,
    pub device: u64,
    pub data_device: u64,
}

impl Loaded {
    pub fn index(&self) -> &Index {
        &self.coordinator.index
    }

    /// Resolve the actual on-disk path for `id` (maps in-place `TRASHED` entries to their live
    /// location inside macOS Trash so Quick Look, Reveal, Open, Copy, and Permanent Delete work).
    #[must_use]
    pub fn disk_path(&self, id: fs_index::EntryId) -> PathBuf {
        let indexed = crate::browser::path(self.index(), id);
        self.coordinator.resolve_disk_path(&indexed)
    }

    #[cfg(test)]
    #[must_use]
    pub fn for_test(coordinator: IndexCoordinator, cache: PathBuf) -> Self {
        Self {
            cold: false,
            coordinator,
            cache,
            device: 1,
            data_device: 1,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub state: crate::unified::SearchState,
    pub enabled: HashSet<VolumeId>,
}

#[derive(Default)]
pub struct Catalog {
    pub(crate) policy: u64,
    pub published: Filter,
    pub resolution: crate::unified::Resolution,
    pub publication: u64,
    pub result_dirty: bool,
    pub error_input: Option<parser::Input>,
    pub volumes: BTreeMap<VolumeId, Loaded>,
    pub rows: Rows,
    pub highlights: parser::Highlights,
    pub query_error: Option<ParseError>,
    pub elapsed: Duration,
    pub ticket: u64,
    pub disk: Arc<Projection>,
    pub rows_pending: bool,
    pub epoch: u64,
}

impl Catalog {
    /// Retire deleted identities in the same write as the index mutation.
    /// A cached slot can be live again before the next search, even in this batch.
    pub(super) fn reconcile_rows(&mut self, id: VolumeId) -> bool {
        let loaded = self.volumes.get_mut(&id).expect("installed volume");
        let ids = loaded.coordinator.index.take_removals();
        let rekeyed = loaded.coordinator.index.take_rekeys();
        let index = loaded.index();
        if ids.is_empty() && rekeyed.is_empty() && index.changes().entries != index.revision().1 {
            return false;
        }
        let removed = fs_query::volumes::Removed::new(&ids);
        let search = !ids.is_empty() && !self.rows_pending && self.rows.remove(id, &removed);
        if search {
            self.publication += 1;
            self.result_dirty = true;
        }
        let disk = Projection::retire(&mut self.disk, index, &removed, &rekeyed);
        search || disk
    }

    pub fn page(&self, range: std::ops::Range<usize>) -> impl Iterator<Item = Key> + '_ {
        self.rows.page(range, |id| self.volumes[&id].index())
    }

    pub fn at(&self, i: usize) -> Key {
        self.page(i..i + 1).next().expect("visible row")
    }

    pub fn index(&self, id: VolumeId) -> Option<&Index> {
        self.volumes.get(&id).map(Loaded::index)
    }

    pub fn live(&self, key: Key) -> bool {
        self.index(key.volume)
            .is_some_and(|v| (key.entry.0 as usize) < v.slots() && v.live(key.entry))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeFailure {
    pub kind: VolumeErrorKind,
    pub detail: String,
}

impl VolumeFailure {
    #[must_use]
    pub fn from_error(err: &anyhow::Error) -> Self {
        let detail = format!("{err:#}");
        let kind = err
            .chain()
            .find_map(|cause| cause.downcast_ref::<std::io::Error>())
            .map_or(
                VolumeErrorKind::ScanFailed,
                fs_macos::volumes::classify_error,
            );
        Self { kind, detail }
    }

    #[must_use]
    pub const fn title(&self, s: &crate::i18n::Strings) -> &'static str {
        match self.kind {
            VolumeErrorKind::UnsupportedFilesystem => s.vol_err_unsupported,
            VolumeErrorKind::PermissionDenied => s.vol_err_permission,
            VolumeErrorKind::Unavailable => s.vol_err_unavailable,
            VolumeErrorKind::IoError => s.vol_err_io,
            VolumeErrorKind::ExcludedRoot => s.vol_err_excluded,
            VolumeErrorKind::ScanFailed => s.vol_err_generic,
        }
    }

    #[must_use]
    pub const fn description(&self, s: &crate::i18n::Strings) -> &'static str {
        match self.kind {
            VolumeErrorKind::UnsupportedFilesystem => s.vol_err_unsupported_desc,
            VolumeErrorKind::PermissionDenied => s.vol_err_permission_desc,
            VolumeErrorKind::Unavailable => s.vol_err_unavailable_desc,
            VolumeErrorKind::IoError => s.vol_err_io_desc,
            VolumeErrorKind::ExcludedRoot => s.vol_err_excluded_desc,
            VolumeErrorKind::ScanFailed => s.vol_err_generic_desc,
        }
    }
}

pub enum Notice {
    Mounts(std::io::Result<Vec<Mount>>),
    Loaded(VolumeId, Option<String>),
    Failed(VolumeId, VolumeFailure),
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IndexTarget {
    /// Waiting for disk access configuration; do not enumerate mounts or scan.
    Paused,
    /// Full Disk Access granted: discover `/` and mounted external volumes.
    FullDisk,
    /// Strict allowlist of user-authorized (or CLI `--root`) directories.
    Scoped(Vec<PathBuf>),
}
