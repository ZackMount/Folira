pub mod install;
pub mod ui;

use anyhow::{Result, bail, ensure};
use crossbeam_channel::{Receiver, Sender, TryRecvError};
use serde::Deserialize;
use std::{
    cmp::Ordering,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering as Atomic},
    },
    thread,
};

pub const AUTHOR: &str = "ZackMount";
pub const REPO_DISPLAY: &str = "github.com/ZackMount/Folira";
pub const REPO_URL: &str = "https://github.com/ZackMount/Folira";
pub const DOWNLOAD_PREFIX: &str = "https://github.com/ZackMount/Folira/releases/download/";
pub const RELEASES_API_URL: &str = "https://api.github.com/repos/ZackMount/Folira/releases/latest";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const BUILD_DATE: &str = env!("FOLIRA_BUILD_DATE");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub html_url: String,
    pub notes: Vec<ui_kit::components::MarkdownBlock>,
    pub dmg: Option<ReleaseAsset>,
    pub checksums_url: Option<String>,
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
    Install,
    NoAsset,
    MoveToApps,
}

impl UpdateFailureKind {
    #[must_use]
    pub const fn message(self, s: &crate::i18n::Strings) -> &'static str {
        match self {
            Self::Check => s.update_check_failed,
            Self::Install => s.update_install_failed,
            Self::NoAsset => s.update_no_asset,
            Self::MoveToApps => s.update_move_to_apps,
        }
    }

    #[must_use]
    pub const fn has_log(self) -> bool {
        matches!(self, Self::Check | Self::Install)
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
    Failed(String),
    Progress {
        stage: InstallStage,
        downloaded: u64,
        total: u64,
    },
    ReadyToRelaunch,
    InstallCancelled,
    InstallFailed(String),
}

#[derive(Default)]
pub struct Updater {
    status: UpdateStatus,
    rx: Option<Receiver<UpdateEvent>>,
    cancel: Option<Arc<AtomicBool>>,
}

impl Updater {
    pub fn status(&self) -> &UpdateStatus {
        &self.status
    }

    pub fn is_checking(&self) -> bool {
        matches!(self.status, UpdateStatus::Checking)
    }

    pub fn is_updating(&self) -> bool {
        matches!(self.status, UpdateStatus::Updating { .. })
    }

    pub fn check(&mut self, ctx: &egui::Context) {
        if self.is_checking() || self.is_updating() {
            return;
        }
        self.status = UpdateStatus::Checking;
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.rx = Some(rx);
        self.cancel = None;
        let repaint = ctx.clone();
        thread::spawn(move || {
            let event = fetch_latest_release(RELEASES_API_URL, CURRENT_VERSION);
            let _ = tx.send(event);
            repaint.request_repaint();
        });
    }

    pub fn start_install(&mut self, ctx: &egui::Context) {
        if self.is_updating() {
            return;
        }
        let Some(info) = self.status.release().cloned() else {
            return;
        };
        let Some(dmg) = info.dmg.clone() else {
            self.status = UpdateStatus::Failed {
                kind: UpdateFailureKind::NoAsset,
                available: Some(info),
            };
            ctx.request_repaint();
            return;
        };
        let Some(checksums_url) = info.checksums_url.clone() else {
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

        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = crossbeam_channel::bounded(32);
        self.status = UpdateStatus::Updating {
            info,
            stage: InstallStage::Downloading,
            downloaded: 0,
            total: dmg.size,
        };
        self.rx = Some(rx);
        self.cancel = Some(Arc::clone(&cancel));

        let repaint = ctx.clone();
        thread::spawn(move || {
            run_install_worker(&tx, &repaint, &dmg, &checksums_url, &target_app, &cancel);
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
                        latest = Some(UpdateEvent::Failed(reason));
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
            UpdateEvent::Failed(reason) => {
                crate::logging::record_error_detail("updater", reason);
                self.status = UpdateStatus::Failed {
                    kind: UpdateFailureKind::Check,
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
    dmg: &ReleaseAsset,
    checksums_url: &str,
    target_app: &std::path::Path,
    cancel: &AtomicBool,
) {
    let outcome = install::download_verify_and_stage(
        dmg,
        checksums_url,
        target_app,
        cancel,
        |stage, downloaded, total| {
            let _ = tx.try_send(UpdateEvent::Progress {
                stage,
                downloaded,
                total,
            });
            ctx.request_repaint();
        },
    );
    let final_event = match outcome {
        Ok(()) => UpdateEvent::ReadyToRelaunch,
        Err(install::InstallError::Cancelled) => UpdateEvent::InstallCancelled,
        Err(install::InstallError::Failed(msg)) => UpdateEvent::InstallFailed(msg),
    };
    let _ = tx.send(final_event);
    ctx.request_repaint();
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

#[derive(Debug, PartialEq, Eq)]
struct SemVer<'a> {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Option<&'a str>,
}

impl<'a> SemVer<'a> {
    fn parse(raw: &'a str) -> Option<Self> {
        let trimmed = raw.trim();
        let body = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
        let (core, pre) = match body.split_once('-') {
            Some((c, p)) if !p.is_empty() => (c, Some(p)),
            Some(_) => return None,
            None => (body, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next().map_or(Some(0), |s| s.parse().ok())?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

impl Ord for SemVer<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre, other.pre) {
                (None, None) => Ordering::Equal,
                // Stable release ranks newer than a pre-release of the same major.minor.patch.
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for SemVer<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[must_use]
pub fn current_arch_suffix() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "-arm64.dmg"
    } else {
        "-x86_64.dmg"
    }
}

#[must_use]
pub fn parse_release_notes(raw: &str) -> Vec<ui_kit::components::MarkdownBlock> {
    ui_kit::components::parse_markdown(raw)
}

#[must_use]
pub fn parse_sha256sums(raw: &str, filename: &str) -> Option<String> {
    for line in raw.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        let clean_name = name.strip_prefix('*').unwrap_or(name);
        if clean_name == filename && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn fetch_latest_release(api_url: &str, current: &str) -> UpdateEvent {
    let user_agent = format!("{}/{current}", crate::NAME);
    let output = match Command::new("/usr/bin/curl")
        .args([
            "--silent",
            "--show-error",
            "--location",
            "--max-time",
            "12",
            "--proto",
            "=https",
            "--tlsv1.2",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            &format!("User-Agent: {user_agent}"),
            "-w",
            "\n%{http_code}",
            api_url,
        ])
        .output()
    {
        Ok(out) => out,
        Err(e) => return UpdateEvent::Failed(e.to_string()),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let reason = if stderr.is_empty() {
            format!("curl exit {}", output.status)
        } else {
            stderr
        };
        return UpdateEvent::Failed(reason);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let Some((body, code_str)) = text.rsplit_once('\n') else {
        return UpdateEvent::Failed("malformed HTTP response".into());
    };
    let Ok(code) = code_str.trim().parse::<u16>() else {
        return UpdateEvent::Failed("invalid HTTP status".into());
    };
    parse_release_response(code, body, current)
}

pub fn parse_release_response(status_code: u16, body: &str, current: &str) -> UpdateEvent {
    parse_release_response_for_arch(status_code, body, current, current_arch_suffix())
}

fn parse_release_response_for_arch(
    status_code: u16,
    body: &str,
    current: &str,
    arch_suffix: &str,
) -> UpdateEvent {
    if status_code == 404 {
        return UpdateEvent::NotPublished;
    }
    if status_code != 200 {
        return UpdateEvent::Failed(format!("HTTP {status_code}"));
    }
    let release: GitHubRelease = match serde_json::from_str(body) {
        Ok(r) => r,
        Err(e) => return UpdateEvent::Failed(format!("invalid release JSON: {e}")),
    };
    let Some(latest_ver) = SemVer::parse(&release.tag_name) else {
        return UpdateEvent::Failed(format!("invalid release tag `{}`", release.tag_name));
    };
    let Some(current_ver) = SemVer::parse(current) else {
        return UpdateEvent::Failed(format!("invalid local version `{current}`"));
    };
    let normalized = release
        .tag_name
        .trim()
        .strip_prefix(['v', 'V'])
        .unwrap_or(release.tag_name.trim())
        .to_owned();
    if latest_ver > current_ver {
        let html_url = if release.html_url.starts_with("https://github.com/") {
            release.html_url
        } else {
            format!("{REPO_URL}/releases")
        };
        let notes = release.body.as_deref().map_or_default(parse_release_notes);
        let dmg = release
            .assets
            .iter()
            .find(|a| {
                a.name.ends_with(arch_suffix)
                    && !a.name.contains(['/', '\\'])
                    && a.browser_download_url.starts_with(DOWNLOAD_PREFIX)
            })
            .map(|a| ReleaseAsset {
                name: a.name.clone(),
                download_url: a.browser_download_url.clone(),
                size: a.size,
            });
        let checksums_url = release
            .assets
            .iter()
            .find(|a| {
                a.name == "SHA256SUMS.txt" && a.browser_download_url.starts_with(DOWNLOAD_PREFIX)
            })
            .map(|a| a.browser_download_url.clone());
        UpdateEvent::Available(ReleaseInfo {
            version: normalized,
            html_url,
            notes,
            dmg,
            checksums_url,
        })
    } else {
        UpdateEvent::UpToDate(normalized)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        REPO_URL, ReleaseAsset, ReleaseInfo, SemVer, UpdateEvent, parse_release_notes,
        parse_release_response, parse_release_response_for_arch, parse_sha256sums,
    };

    #[test]
    fn semver_ordering_handles_v_prefix_and_prerelease() {
        let v010 = SemVer::parse("0.1.0").expect("v0.1.0");
        let v020_rc = SemVer::parse("v0.2.0-rc.1").expect("v0.2.0-rc.1");
        let v020 = SemVer::parse("v0.2.0").expect("v0.2.0");
        let v100 = SemVer::parse("V1.0.0").expect("V1.0.0");
        assert!(v010 < v020_rc);
        assert!(v020_rc < v020);
        assert!(v020 < v100);
        assert!(SemVer::parse("not-a-version").is_none());
    }

    #[test]
    fn parse_release_notes_cleans_bullets_and_strips_changelog_link() {
        let notes = parse_release_notes(
            "\n- Fix context menu overlap\n* Reduce idle CPU\n• Improve layout\n\nFull Changelog: https://github.com/ZackMount/Folira/commits/v0.1.1\n",
        );
        assert_eq!(
            notes,
            vec![
                ui_kit::components::MarkdownBlock::Bullet(vec![
                    ui_kit::components::MarkdownSpan::Text("Fix context menu overlap".into())
                ]),
                ui_kit::components::MarkdownBlock::Bullet(vec![
                    ui_kit::components::MarkdownSpan::Text("Reduce idle CPU".into())
                ]),
                ui_kit::components::MarkdownBlock::Bullet(vec![
                    ui_kit::components::MarkdownSpan::Text("Improve layout".into())
                ]),
            ]
        );
    }

    #[test]
    fn parse_sha256sums_validates_hex_and_matches_exact_asset() {
        let valid_hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let sums =
            format!("{valid_hash}  Folira-0.2.0-arm64.dmg\nnot-a-hash  Folira-0.2.0-x86_64.dmg\n");
        assert_eq!(
            parse_sha256sums(&sums, "Folira-0.2.0-arm64.dmg").as_deref(),
            Some(valid_hash)
        );
        assert_eq!(parse_sha256sums(&sums, "Folira-0.2.0-x86_64.dmg"), None);
        assert_eq!(parse_sha256sums(&sums, "missing.dmg"), None);
    }

    #[test]
    fn parse_release_handles_notes_assets_untrusted_urls_and_errors() {
        assert_eq!(
            parse_release_response(404, r#"{"message":"Not Found"}"#, "0.1.0"),
            UpdateEvent::NotPublished
        );
        let payload = r#"{
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/ZackMount/Folira/releases/tag/v0.2.0",
            "body": "- One-click update\n- Show release notes",
            "assets": [
                {
                    "name": "Folira-0.2.0-arm64.dmg",
                    "browser_download_url": "https://github.com/ZackMount/Folira/releases/download/v0.2.0/Folira-0.2.0-arm64.dmg",
                    "size": 10048576
                },
                {
                    "name": "Folira-0.2.0-x86_64.dmg",
                    "browser_download_url": "https://evil.example/Folira-0.2.0-x86_64.dmg",
                    "size": 10048576
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/ZackMount/Folira/releases/download/v0.2.0/SHA256SUMS.txt",
                    "size": 180
                }
            ]
        }"#;
        assert_eq!(
            parse_release_response_for_arch(200, payload, "0.1.1", "-arm64.dmg"),
            UpdateEvent::Available(ReleaseInfo {
                version: "0.2.0".into(),
                html_url: "https://github.com/ZackMount/Folira/releases/tag/v0.2.0".into(),
                notes: parse_release_notes("- One-click update\n- Show release notes"),
                dmg: Some(ReleaseAsset {
                    name: "Folira-0.2.0-arm64.dmg".into(),
                    download_url: "https://github.com/ZackMount/Folira/releases/download/v0.2.0/Folira-0.2.0-arm64.dmg".into(),
                    size: 10_048_576,
                }),
                checksums_url: Some("https://github.com/ZackMount/Folira/releases/download/v0.2.0/SHA256SUMS.txt".into()),
            })
        );
        // Untrusted asset URLs are rejected cleanly.
        let untrusted_arch = parse_release_response_for_arch(200, payload, "0.1.1", "-x86_64.dmg");
        assert!(matches!(
            untrusted_arch,
            UpdateEvent::Available(ReleaseInfo { dmg: None, .. })
        ));
        // Non-GitHub release URLs fall back cleanly to the canonical repository releases page.
        assert_eq!(
            parse_release_response(
                200,
                r#"{"tag_name":"v0.3.0","html_url":"http://untrusted.example/x"}"#,
                "0.1.0"
            ),
            UpdateEvent::Available(ReleaseInfo {
                version: "0.3.0".into(),
                html_url: format!("{REPO_URL}/releases"),
                notes: vec![],
                dmg: None,
                checksums_url: None,
            })
        );
        assert_eq!(
            parse_release_response(200, r#"{"tag_name":"v0.1.1"}"#, "0.1.1"),
            UpdateEvent::UpToDate("0.1.1".into())
        );
        assert!(matches!(
            parse_release_response(503, "", "0.1.1"),
            UpdateEvent::Failed(_)
        ));
    }
}
