#![forbid(unsafe_code)]
mod export;
mod packed;
mod store;
pub use export::{Format, export, write};
use serde::Serialize;
use std::path::PathBuf;
pub use store::{DEFAULT_MAX_BYTES, EventStore, Filter, Source};
#[derive(Debug, Clone)]
pub struct RawFsEvent {
    pub id: u64,
    pub flags: u32,
    pub path: PathBuf,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Created,
    Modified,
    Renamed,
    Removed,
    Metadata,
    Cloned,
    DirCreated,
    DirRemoved,
    IoRead,
    IoWrite,
    IoOpen,
    IoClose,
    IoStat,
    IoFsync,
    IoRename,
    IoUnlink,
    Rescan,
}
impl EventKind {
    pub const ALL: [Self; 17] = [
        Self::Created,
        Self::Modified,
        Self::Renamed,
        Self::Removed,
        Self::Metadata,
        Self::Cloned,
        Self::DirCreated,
        Self::DirRemoved,
        Self::IoRead,
        Self::IoWrite,
        Self::IoOpen,
        Self::IoClose,
        Self::IoStat,
        Self::IoFsync,
        Self::IoRename,
        Self::IoUnlink,
        Self::Rescan,
    ];
    #[must_use]
    pub const fn bit(self) -> u32 {
        1 << self as u32
    }
}
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(PartialEq))]
pub struct ProcessInfo {
    pub name: String,
    pub thread_id: u64,
    pub pid: Option<u32>,
    pub syscall: String,
    pub descriptor: Option<i32>,
    pub io_bytes: Option<u64>,
    pub elapsed_us: u64,
    pub errno: Option<i32>,
    pub waited: bool,
}
#[derive(Debug, Clone)]
#[cfg_attr(test, derive(PartialEq))]
pub enum Origin {
    Journal {
        volume: u16,
        id: u64,
        flags: u32,
        replay: bool,
        ext_id: u16,
        before: Option<u64>,
        after: Option<u64>,
    },
    Deep(ProcessInfo),
}
#[derive(Debug, Clone)]
#[cfg_attr(test, derive(PartialEq))]
pub struct LiveEvent {
    pub timestamp_us: i64,
    pub kind: EventKind,
    pub path: PathBuf,
    pub origin: Origin,
}
impl LiveEvent {
    #[must_use]
    pub fn size_delta(&self) -> Option<i128> {
        match self.origin {
            Origin::Journal {
                before: None,
                after: None,
                ..
            }
            | Origin::Deep(_) => None,
            Origin::Journal { before, after, .. } => {
                Some(after.map_or(0, i128::from) - before.map_or(0, i128::from))
            }
        }
    }
    #[must_use]
    pub fn process(&self) -> Option<&ProcessInfo> {
        match &self.origin {
            Origin::Deep(p) => Some(p),
            Origin::Journal { .. } => None,
        }
    }
}
