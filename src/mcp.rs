//! The stdio launcher connects to the desktop. Only the desktop owns the catalog.
mod activity;
mod analysis;
mod content;
mod desktop;
mod index;
mod launch;
pub(crate) use launch::claim_desktop;
mod protocol;
mod query;
mod reference;
mod schema;
mod selection;
mod session;
mod stats;
mod tools;

use crate::{
    engine::{Catalog, Engine},
    unified::{Library, Location, SearchState},
};
use anyhow::{Result, ensure};
use crossbeam_channel::Sender;
pub(crate) use desktop::{
    Assignment, Configuration, Connection, Host, MAX_CLIENTS, Operation, Prepared, Settings,
};
use fs_index::VolumeId;
use fs_macos::scanner::ScanProgress;
use fs_query::executor::Generation;
pub(crate) use index::authorize_folder;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::{Semaphore, watch};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Permissions {
    pub folder: Option<Location>,
    pub content: bool,
    pub events: bool,
    pub desktop: DesktopAccess,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DesktopAccess {
    pub library: bool,
    pub show: bool,
    pub save: bool,
}

#[derive(Clone)]
struct Root {
    id: VolumeId,
    mount: fs_macos::volumes::Mount,
    progress: Option<Arc<ScanProgress>>,
    failure: Option<String>,
}

#[derive(Clone, Default)]
struct View {
    roots: Vec<Root>,
    paused: bool,
    library: Arc<Library>,
    current: Option<SearchState>,
    revision: u64,
}

pub(crate) use selection::Selected;

pub(crate) enum Action {
    CheckAccess,
    Selection,
    Show(SearchState),
    Bookmark(String, SearchState),
}

pub(crate) enum Reply {
    Applied,
    Bookmark {
        id: u64,
        name: String,
        created: bool,
    },
    Selection(Box<Selected>),
}

pub(crate) struct Pending {
    grant: blake3::Hash,
    pub action: Action,
    pub cancel: Arc<Generation>,
    pub reply: Sender<Result<Reply>>,
    pub policy: u64,
    pub revision: u64,
}

struct Desktop {
    queue: Sender<Pending>,
    ctx: egui::Context,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IndexPhase {
    Discovering,
    Scanning,
    Paused,
    Ready,
}

struct Backend {
    epoch: u64,
    catalog: Arc<RwLock<Catalog>>,
    policy: Arc<AtomicU64>,
    events: Arc<RwLock<fs_events::EventStore>>,
    journal: crate::timeline::Feed,
    view: RwLock<View>,
    phase: watch::Sender<IndexPhase>,
    desktop: Desktop,
    // Share at most one extra sorted result across clients, never an index copy.
    cache: Mutex<Option<query::Cached>>,
    cache_changed: tokio::sync::Notify,
    search: Arc<Semaphore>,
    files: Arc<Semaphore>,
}

impl Backend {
    fn new(engine: &Engine, view: View, desktop: Desktop) -> Arc<Self> {
        let (phase, _) = watch::channel(IndexPhase::Ready);
        Arc::new(Self {
            epoch: rand::random(),
            catalog: engine.catalog.clone(),
            policy: engine.jobs.policy_revision(),
            events: engine.timeline.store.clone(),
            journal: engine.timeline.journal.clone(),
            view: RwLock::new(view),
            phase,
            desktop,
            cache: Mutex::default(),
            cache_changed: tokio::sync::Notify::new(),
            search: Arc::new(Semaphore::new(1)),
            files: Arc::new(Semaphore::new(2)),
        })
    }
    fn phase(&self) -> IndexPhase {
        *self.phase.borrow()
    }
    fn policy(&self) -> u64 {
        self.policy.load(Ordering::Acquire)
    }

    fn validate(&self, policy: u64, revision: u64) -> Result<()> {
        ensure!(
            self.policy() == policy && self.view.read().expect("MCP view").revision == revision,
            "Index permissions changed. Retry with the current roots."
        );
        Ok(())
    }
}

#[derive(Clone)]
struct Client {
    backend: Arc<Backend>,
    access: Permissions,
    grant: blake3::Hash,
}

pub(crate) fn run(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    if let Some(arg) = args.next() {
        ensure!(
            (arg == "--help" || arg == "-h") && args.next().is_none(),
            "MCP uses the desktop index. Remove scan arguments and copy a scoped configuration from Folira Settings > MCP."
        );
        eprintln!(
            "Folira {VERSION} MCP (stdio)\nfolira --mcp  Connect to Folira or start it in the background. Copy a configuration from Settings > MCP."
        );
        return Ok(());
    }
    desktop::connect(&crate::app::resolve_data_home()?)
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(8)
        .thread_name("Folira MCP")
        .build()?)
}

#[cfg(test)]
mod tests;
