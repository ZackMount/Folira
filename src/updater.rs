use anyhow::{Result, bail, ensure};
use crossbeam_channel::{Receiver, TryRecvError};
use serde::Deserialize;
use std::{cmp::Ordering, process::Command, thread};

pub const AUTHOR: &str = "ZackMount";
pub const REPO_DISPLAY: &str = "github.com/ZackMount/Folira";
pub const REPO_URL: &str = "https://github.com/ZackMount/Folira";
pub const RELEASES_API_URL: &str = "https://api.github.com/repos/ZackMount/Folira/releases/latest";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const BUILD_DATE: &str = env!("FOLIRA_BUILD_DATE");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub html_url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate(String),
    Available(ReleaseInfo),
    NotPublished,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateEvent {
    UpToDate(String),
    Available(ReleaseInfo),
    NotPublished,
    Failed(String),
}

#[derive(Default)]
pub struct Updater {
    status: UpdateStatus,
    rx: Option<Receiver<UpdateEvent>>,
}

impl Updater {
    pub fn status(&self) -> &UpdateStatus {
        &self.status
    }

    pub fn is_checking(&self) -> bool {
        matches!(self.status, UpdateStatus::Checking)
    }

    pub fn check(&mut self, ctx: &egui::Context) {
        if self.is_checking() {
            return;
        }
        self.status = UpdateStatus::Checking;
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.rx = Some(rx);
        let repaint = ctx.clone();
        thread::spawn(move || {
            let event = fetch_latest_release(RELEASES_API_URL, CURRENT_VERSION);
            let _ = tx.send(event);
            repaint.request_repaint();
        });
    }

    pub fn poll(&mut self) -> Option<UpdateEvent> {
        let rx = self.rx.as_ref()?;
        match rx.try_recv() {
            Ok(event) => {
                self.rx = None;
                self.status = match &event {
                    UpdateEvent::UpToDate(v) => UpdateStatus::UpToDate(v.clone()),
                    UpdateEvent::Available(info) => UpdateStatus::Available(info.clone()),
                    UpdateEvent::NotPublished => UpdateStatus::NotPublished,
                    UpdateEvent::Failed(reason) => UpdateStatus::Failed(reason.clone()),
                };
                Some(event)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                let event = UpdateEvent::Failed("worker disconnected".into());
                self.status = UpdateStatus::Failed("worker disconnected".into());
                Some(event)
            }
        }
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
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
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
        UpdateEvent::Available(ReleaseInfo {
            version: normalized,
            html_url,
        })
    } else {
        UpdateEvent::UpToDate(normalized)
    }
}

#[cfg(test)]
mod tests {
    use super::{REPO_URL, ReleaseInfo, SemVer, UpdateEvent, parse_release_response};

    #[test]
    fn semver_ordering_handles_v_prefix_and_prerelease() {
        let v010 = SemVer::parse("0.1.0").expect("v0.1.0");
        let v020_rc = SemVer::parse("v0.2.0-rc.1").expect("v0.2.0-rc.1");
        let v020 = SemVer::parse("v0.2.0").expect("v0.2.0");
        let v100 = SemVer::parse("V1.0.0").expect("v1.0.0");
        assert!(v010 < v020_rc);
        assert!(v020_rc < v020);
        assert!(v020 < v100);
        assert!(SemVer::parse("not-a-version").is_none());
    }

    #[test]
    fn parse_release_handles_available_current_404_and_errors() {
        assert_eq!(
            parse_release_response(404, r#"{"message":"Not Found"}"#, "0.1.0"),
            UpdateEvent::NotPublished
        );
        assert_eq!(
            parse_release_response(
                200,
                r#"{"tag_name":"v0.2.0","html_url":"https://github.com/ZackMount/Folira/releases/tag/v0.2.0"}"#,
                "0.1.0"
            ),
            UpdateEvent::Available(ReleaseInfo {
                version: "0.2.0".into(),
                html_url: "https://github.com/ZackMount/Folira/releases/tag/v0.2.0".into(),
            })
        );
        // Non-GitHub URLs fall back cleanly to the canonical repository releases page.
        assert_eq!(
            parse_release_response(
                200,
                r#"{"tag_name":"v0.3.0","html_url":"http://untrusted.example/x"}"#,
                "0.1.0"
            ),
            UpdateEvent::Available(ReleaseInfo {
                version: "0.3.0".into(),
                html_url: format!("{REPO_URL}/releases"),
            })
        );
        assert_eq!(
            parse_release_response(200, r#"{"tag_name":"v0.1.0"}"#, "0.1.0"),
            UpdateEvent::UpToDate("0.1.0".into())
        );
        assert!(matches!(
            parse_release_response(503, "", "0.1.0"),
            UpdateEvent::Failed(_)
        ));
    }
}
