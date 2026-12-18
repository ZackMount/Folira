use super::IndexCoordinator;
use crate::denials::{DenialLedger, DenialSource, DeniedEntry};
use fs_index::{
    Volume, VolumeIndex,
    snapshot::{SnapshotError, SnapshotFile},
};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    ffi::OsString,
    io,
    path::{Component, Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
enum Failure {
    System(i32),
    PermissionDenied,
    Other(String),
}

impl Failure {
    fn capture(error: &io::Error) -> Self {
        match error.raw_os_error() {
            Some(code) => Self::System(code),
            None if error.kind() == io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            None => Self::Other(error.to_string()),
        }
    }

    fn restore(self) -> io::Error {
        match self {
            Self::System(code) => io::Error::from_raw_os_error(code),
            Self::PermissionDenied => io::ErrorKind::PermissionDenied.into(),
            Self::Other(message) => io::Error::other(message),
        }
    }
}

#[derive(Serialize, Deserialize)]
enum Saved<'a> {
    V1 {
        known: bool,
        errors: Vec<(OsString, Failure)>,
        denied: Cow<'a, [DeniedEntry]>,
    },
}

#[derive(Default)]
pub(super) struct Coverage {
    pub known: bool,
    pub errors: Vec<(PathBuf, io::Error)>,
    pub denials: DenialLedger,
}

impl Coverage {
    pub(super) fn scanned(errors: Vec<(PathBuf, io::Error)>, full_disk: bool) -> Self {
        let mut denials = DenialLedger::default();
        for (path, error) in &errors {
            if error.kind() == io::ErrorKind::PermissionDenied {
                denials.record(path.clone(), error, DenialSource::Scan, full_disk);
            }
        }
        Self {
            known: true,
            errors,
            denials,
        }
    }

    pub(super) fn load(volume: Volume, path: &Path) -> Result<(VolumeIndex, Self), SnapshotError> {
        let (index, bytes) = VolumeIndex::load_with_context(volume, path)?;
        // Earlier versions saved partial scans without the denied paths. The
        // absence of that record cannot establish complete coverage.
        if bytes.is_empty() {
            return Ok((index, Self::default()));
        }
        let Saved::V1 {
            known,
            errors,
            denied,
        } = serde_json::from_slice(&bytes).map_err(|_| SnapshotError::Corrupted)?;
        let valid = |p: &Path| {
            p.starts_with(&index.volume.mount)
                && !p.components().any(|c| c == Component::ParentDir)
                && !p.as_os_str().as_encoded_bytes().contains(&0)
        };
        let mut denials = DenialLedger::default();
        for entry in denied.into_owned() {
            if !valid(&entry.path)
                || entry.occurrences == 0
                || denials
                    .total_events()
                    .checked_add(entry.occurrences)
                    .is_none()
            {
                return Err(SnapshotError::Corrupted);
            }
            denials.record_entry(entry);
        }
        let errors = errors
            .into_iter()
            .map(|(path, error)| {
                let path = PathBuf::from(path);
                if !valid(&path) {
                    return Err(SnapshotError::Corrupted);
                }
                Ok((path, error.restore()))
            })
            .collect::<Result<_, _>>()?;
        Ok((
            index,
            Self {
                known,
                errors,
                denials,
            },
        ))
    }
}

impl IndexCoordinator {
    /// Encode the index and its coverage record together before the atomic commit.
    /// # Errors
    /// Reports serialization and snapshot I/O failures.
    pub fn encode_snapshot(&self, output: &SnapshotFile) -> io::Result<()> {
        let saved = Saved::V1 {
            known: self.coverage_known,
            errors: self
                .scan_errors
                .iter()
                .map(|(path, error)| (path.as_os_str().to_owned(), Failure::capture(error)))
                .collect(),
            denied: Cow::Borrowed(self.denials.entries()),
        };
        let context = serde_json::to_vec(&saved)?;
        self.index
            .encode_snapshot_with_context(output, &context)
            .map_err(io::Error::other)
    }
}
