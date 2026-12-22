mod check;
mod http;
pub mod install;
mod release;
pub mod ui;

use anyhow::{Result, bail, ensure};
pub(crate) use check::Trigger;
use crossbeam_channel::{Receiver, Sender, TryRecvError};
use std::{
    borrow::Cow,
    path::Path,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering as Atomic},
    },
    thread,
};

pub const AUTHOR: &str = "ZackMount";
pub const REPO_DISPLAY: &str = "github.com/ZackMount/Folira";
pub const REPO_URL: &str = "https://github.com/ZackMount/Folira";
pub const LATEST_PAGE: &str = "https://github.com/ZackMount/Folira/releases/latest";
pub const DOWNLOAD_PREFIX: &str = "https://github.com/ZackMount/Folira/releases/download/";
pub const RELEASES_API_URL: &str = "https://api.github.com/repos/ZackMount/Folira/releases/latest";
const ARCH: &str = if cfg!(target_arch = "aarch64") {
    "arm64"
} else {
    "x86_64"
};
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const BUILD_DATE: &str = env!("FOLIRA_BUILD_DATE");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallFiles {
    pub dmg: ReleaseAsset,
    pub checksums: ReleaseAsset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub html_url: String,
    pub notes: Vec<ui_kit::components::MarkdownBlock>,
    pub files: Option<Arc<InstallFiles>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallStage {
    Downloading,
    Verifying,
    Installing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateFailureKind {
    Check,
    Limited(i64),
    Http(u16),
    Invalid,
    Install,
    NoAsset,
    MoveToApps,
}

impl UpdateFailureKind {
    #[must_use]
    pub fn message(self, s: &crate::i18n::Strings) -> Cow<'static, str> {
        match self {
            Self::Check => s.update_check_failed.into(),
            Self::Limited(until) => {
                let reset = chrono::DateTime::from_timestamp(until, 0)
                    .expect("bounded retry time")
                    .with_timezone(&chrono::Local);
                let pattern = if reset.date_naive() == chrono::Local::now().date_naive() {
                    "%H:%M:%S"
                } else {
                    "%Y-%m-%d %H:%M:%S"
                };
                s.update_limited
                    .replace("{time}", &reset.format(pattern).to_string())
                    .into()
            }
            Self::Http(code) => s
                .update_http_failed
                .replace("{code}", &code.to_string())
                .into(),
            Self::Invalid => s.update_invalid.into(),
            Self::Install => s.update_install_failed.into(),
            Self::NoAsset => s.update_no_asset.into(),
            Self::MoveToApps => s.update_move_to_apps.into(),
        }
    }

    #[must_use]
    pub const fn has_log(self) -> bool {
        matches!(
            self,
            Self::Check | Self::Http(_) | Self::Invalid | Self::Install
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate(String),
    Available(ReleaseInfo),
    Updating {
        info: ReleaseInfo,
        stage: InstallStage,
        downloaded: u64,
        total: u64,
    },
    NotPublished,
    Failed {
        kind: UpdateFailureKind,
        available: Option<ReleaseInfo>,
    },
}

impl UpdateStatus {
    #[must_use]
    pub fn release(&self) -> Option<&ReleaseInfo> {
        match self {
            Self::Available(info) | Self::Updating { info, .. } => Some(info),
            Self::Failed { available, .. } => available.as_ref(),
            Self::Idle | Self::Checking | Self::UpToDate(_) | Self::NotPublished => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateEvent {
    UpToDate(String),
    Available(ReleaseInfo),
    NotPublished,
    Failed(UpdateFailureKind),
    Progress {
        stage: InstallStage,
        downloaded: u64,
        total: u64,
    },
    ReadyToRelaunch,
    InstallCancelled,
    InstallFailed(String),
}

pub struct Updater {
    session: Arc<Mutex<check::Session>>,
    status: UpdateStatus,
    rx: Option<Receiver<UpdateEvent>>,
    cancel: Option<Arc<AtomicBool>>,
}

impl Updater {
    pub fn new(home: &Path) -> Self {
        Self {
            session: Arc::new(Mutex::new(check::Session::new(home))),
            status: UpdateStatus::Idle,
            rx: None,
            cancel: None,
        }
    }

    pub fn status(&self) -> &UpdateStatus {
        &self.status
    }

    pub fn is_checking(&self) -> bool {
        matches!(self.status, UpdateStatus::Checking)
    }

    pub fn is_updating(&self) -> bool {
        matches!(self.status, UpdateStatus::Updating { .. })
    }

    pub fn check(&mut self, ctx: &egui::Context, trigger: Trigger) {
        if self.is_checking() || self.is_updating() {
            return;
        }
        self.status = UpdateStatus::Checking;
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.rx = Some(rx);
        self.cancel = None;
        let repaint = ctx.clone();
        let session = Arc::clone(&self.session);
        thread::spawn(move || {
            let event = session.lock().expect("update session").check(trigger);
            if tx.send(event).is_ok() {
                repaint.request_repaint();
            }
        });
        ctx.request_repaint();
    }

    pub fn start_install(&mut self, ctx: &egui::Context) {
        if self.is_updating() {
            return;
        }
        let Some(info) = self.status.release().cloned() else {
            return;
        };
        let Some(files) = info.files.clone() else {
            self.status = UpdateStatus::Failed {
                kind: UpdateFailureKind::NoAsset,
                available: Some(info),
            };
            ctx.request_repaint();
            return;
        };
        let Ok(target_app) = install::current_writable_bundle() else {
            self.status = UpdateStatus::Failed {
                kind: UpdateFailureKind::MoveToApps,
                available: Some(info),
            };
            ctx.request_repaint();
            return;
        };

        let version = info.version.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = crossbeam_channel::bounded(32);
        self.status = UpdateStatus::Updating {
            info,
            stage: InstallStage::Downloading,
            downloaded: 0,
            total: files.dmg.size,
        };
        self.rx = Some(rx);
        self.cancel = Some(Arc::clone(&cancel));

        let repaint = ctx.clone();
        thread::spawn(move || {
            run_install_worker(&tx, &repaint, &files, &version, &target_app, &cancel);
        });
        ctx.request_repaint();
    }

    pub fn cancel_install(&self) {
        if let Some(flag) = &self.cancel {
            flag.store(true, Atomic::Release);
        }
    }

    pub fn poll(&mut self) -> Option<UpdateEvent> {
        let rx = self.rx.take()?;
        let mut latest = None;
        let mut keep_rx = true;
        loop {
            match rx.try_recv() {
                Ok(event) => {
                    let terminal = self.apply_event(&event);
                    latest = Some(event);
                    if terminal {
                        self.cancel = None;
                        keep_rx = false;
                        break;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.cancel = None;
                    keep_rx = false;
                    if self.is_checking() || self.is_updating() {
                        let kind = if self.is_updating() {
                            UpdateFailureKind::Install
                        } else {
                            UpdateFailureKind::Check
                        };
                        let available = self.status.release().cloned();
                        let reason = "update worker disconnected unexpectedly".to_owned();
                        crate::logging::record_error_detail("updater", &reason);
                        self.status = UpdateStatus::Failed { kind, available };
                        latest = Some(UpdateEvent::Failed(kind));
                    }
                    break;
                }
            }
        }
        if keep_rx {
            self.rx = Some(rx);
        }
        latest
    }

    fn apply_event(&mut self, event: &UpdateEvent) -> bool {
        match event {
            UpdateEvent::UpToDate(v) => {
                self.status = UpdateStatus::UpToDate(v.clone());
                true
            }
            UpdateEvent::Available(info) => {
                self.status = UpdateStatus::Available(info.clone());
                true
            }
            UpdateEvent::NotPublished => {
                self.status = UpdateStatus::NotPublished;
                true
            }
            UpdateEvent::Failed(kind) => {
                self.status = UpdateStatus::Failed {
                    kind: *kind,
                    available: None,
                };
                true
            }
            UpdateEvent::Progress {
                stage,
                downloaded,
                total,
            } => {
                if let UpdateStatus::Updating {
                    stage: cur_stage,
                    downloaded: cur_dl,
                    total: cur_total,
                    ..
                } = &mut self.status
                {
                    *cur_stage = *stage;
                    *cur_dl = *downloaded;
                    if *total > 0 {
                        *cur_total = *total;
                    }
                }
                false
            }
            UpdateEvent::ReadyToRelaunch => true,
            UpdateEvent::InstallCancelled => {
                if let Some(info) = self.status.release().cloned() {
                    self.status = UpdateStatus::Available(info);
                } else {
                    self.status = UpdateStatus::Idle;
                }
                true
            }
            UpdateEvent::InstallFailed(reason) => {
                crate::logging::record_error_detail("updater", reason);
                let available = self.status.release().cloned();
                self.status = UpdateStatus::Failed {
                    kind: UpdateFailureKind::Install,
                    available,
                };
                true
            }
        }
    }
}

fn run_install_worker(
    tx: &Sender<UpdateEvent>,
    ctx: &egui::Context,
    files: &InstallFiles,
    version: &str,
    target_app: &std::path::Path,
    cancel: &AtomicBool,
) {
    let outcome = install::download_verify_and_stage(
        files,
        version,
        target_app,
        cancel,
        |stage, downloaded, total| {
            if tx
                .try_send(UpdateEvent::Progress {
                    stage,
                    downloaded,
                    total,
                })
                .is_ok()
            {
                ctx.request_repaint();
            }
        },
    );
    let final_event = match outcome {
        Ok(()) => UpdateEvent::ReadyToRelaunch,
        Err(install::InstallError::Cancelled) => UpdateEvent::InstallCancelled,
        Err(install::InstallError::Failed(msg)) => UpdateEvent::InstallFailed(msg),
    };
    if tx.send(final_event).is_ok() {
        ctx.request_repaint();
    }
}

pub fn open_url(url: &str) -> Result<()> {
    ensure!(
        url.starts_with("https://"),
        "Refusing to open non-HTTPS URL: {url}"
    );
    let status = Command::new("/usr/bin/open").arg(url).status()?;
    if !status.success() {
        bail!("open exited with status {status}");
    }
    Ok(())
}

#[must_use]
pub fn parse_release_notes(raw: &str) -> Vec<ui_kit::components::MarkdownBlock> {
    ui_kit::components::parse_markdown(raw)
}

#[must_use]
pub fn parse_sha256sums(raw: &str, filename: &str) -> Option<String> {
    let mut matching = raw.lines().filter_map(|line| {
        let mut parts = line.split_whitespace();
        let digest = parts.next()?;
        let name = parts.next()?;
        let name = name.strip_prefix('*').unwrap_or(name);
        (name == filename).then_some((digest, parts.next()))
    });
    let (digest, extra) = matching.next()?;
    (matching.next().is_none() && extra.is_none() && release::is_sha256(digest))
        .then(|| digest.to_ascii_lowercase())
}

#[cfg(test)]
mod tests;
