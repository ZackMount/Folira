use super::{App, Command, Panel, owner};
use crate::i18n::Strings;
use anyhow::{Context, Result, ensure};
use fs_http::{AuthMode, Config, Server, SharedRoot, TransferLog, generate_pin};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Pin,
    Basic,
    None,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShareLimit {
    Minutes10,
    Minutes30,
    Minutes60,
    Custom,
    Unlimited,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CopyTarget {
    Url,
    Pin,
    Bundle,
}

pub enum Action {
    Address(String),
    Detect,
    Port(u16),
    Mode(Mode),
    Limit(ShareLimit),
    CustomMinutes(u32),
    Rotate,
    User(String),
    Password(String),
    Upload(bool),
    Cap(u32),
    Pick,
    Confirm,
    Cancel,
    Remove(usize),
    Write(usize, bool),
    Alias(usize, String),
    Copy(CopyTarget),
    Clear,
}

pub struct Sharing {
    pub server: Option<Server>,
    pub starting: bool,
    pub log: TransferLog,
    pub address: String,
    pub port: u16,
    pub mode: Mode,
    pub limit: ShareLimit,
    pub custom_minutes: u32,
    pub expires_at: Option<Instant>,
    pub pin: String,
    pub user: String,
    pub password: String,
    pub upload: bool,
    pub cap: u32,
    pub roots: Vec<SharedRoot>,
    pub pending: Option<(SharedRoot, bool)>,
    copied: Option<(CopyTarget, ui_kit::motion::Feedback)>,
    next: u32,
}

impl Sharing {
    pub fn new() -> Self {
        Self {
            server: None,
            starting: false,
            log: TransferLog::default(),
            address: fs_http::lan_address().map_or_else(
                |e| {
                    crate::logging::warn("share", &format!("LAN address detect failed: {e}"));
                    String::new()
                },
                |ip| ip.to_string(),
            ),
            port: 8080,
            mode: Mode::Pin,
            limit: ShareLimit::Minutes10,
            custom_minutes: 15,
            expires_at: None,
            pin: generate_pin(),
            user: String::new(),
            password: String::new(),
            upload: false,
            cap: 1024,
            roots: vec![],
            pending: None,
            copied: None,
            next: 1,
        }
    }

    #[must_use]
    pub fn effective_minutes(&self) -> Option<u32> {
        match self.limit {
            ShareLimit::Minutes10 => Some(10),
            ShareLimit::Minutes30 => Some(30),
            ShareLimit::Minutes60 => Some(60),
            ShareLimit::Custom => Some(self.custom_minutes.clamp(1, 1440)),
            ShareLimit::Unlimited => None,
        }
    }

    #[must_use]
    pub fn remaining(&self) -> Option<Duration> {
        self.expires_at
            .map(|dl| dl.saturating_duration_since(Instant::now()))
    }

    #[must_use]
    pub fn bundle_text(&self) -> Option<String> {
        let addr = self.server.as_ref()?.address;
        let url = format!("http://{addr}/");
        Some(if self.mode == Mode::Pin {
            format!("{url}\nPIN: {}", self.pin)
        } else {
            url
        })
    }

    pub fn copied(&self, ctx: &egui::Context, target: CopyTarget) -> bool {
        self.copied
            .is_some_and(|(part, feedback)| part == target && feedback.active(ctx))
    }

    pub fn stop(&mut self) -> Result<()> {
        self.copied = None;
        self.starting = false;
        self.expires_at = None;
        if let Some(mut server) = self.server.take() {
            server.stop()?;
        }
        Ok(())
    }

    /// Returns `Ok(true)` when an active sharing session hit its timer and stopped automatically.
    pub fn poll(&mut self, ctx: &egui::Context, visible: bool) -> Result<bool> {
        if let Some(server) = &self.server {
            if server.finished() {
                self.stop()?;
                return Ok(false);
            }
            if let Some(deadline) = self.expires_at {
                let now = Instant::now();
                if now >= deadline {
                    self.stop()?;
                    ctx.request_repaint();
                    return Ok(true);
                }
                let rem = deadline.saturating_duration_since(now);
                if !visible {
                    ctx.request_repaint_after(rem.min(Duration::from_secs(30)));
                }
            }
            if visible {
                let (active, _) = self.log.active();
                let mut delay = if active.is_empty() {
                    Duration::from_secs(1)
                } else {
                    Duration::from_millis(250)
                };
                if let Some(deadline) = self.expires_at {
                    let rem = deadline.saturating_duration_since(Instant::now());
                    delay = delay.min(rem.max(Duration::from_millis(50)));
                }
                ctx.request_repaint_after(delay);
            }
        }
        Ok(false)
    }

    pub(super) fn propose(&mut self, path: &std::path::Path) -> Result<()> {
        self.starting = false;
        let path = path.canonicalize()?;
        let volume = SharedRoot::volume_root(&path)?;
        let alias = path.file_name().map_or_else(
            || format!("Volume-{}", self.next),
            |n| n.to_string_lossy().into_owned(),
        );
        let root = SharedRoot::new(self.next, alias, &path, false, volume)?;
        self.pending = Some((root, volume));
        Ok(())
    }

    pub fn apply(&mut self, ctx: &egui::Context, a: Action, s: &Strings) -> Result<()> {
        match a {
            Action::Copy(part) => {
                let text = match part {
                    CopyTarget::Url => format!(
                        "http://{}/",
                        self.server.as_ref().context(s.offline)?.address
                    ),
                    CopyTarget::Pin => self.pin.clone(),
                    CopyTarget::Bundle => self.bundle_text().context(s.offline)?,
                };
                ctx.copy_text(text);
                self.copied = Some((part, ui_kit::motion::Feedback::start(ctx)));
                return Ok(());
            }
            Action::Clear => {
                self.log.clear();
                return Ok(());
            }
            _ => (),
        }
        ensure!(self.server.is_none(), s.stop_first);
        // Editing the proposed share withdraws the pending start request.
        self.starting = false;
        match a {
            Action::Address(v) => self.address = v,
            Action::Detect => self.address = fs_http::lan_address()?.to_string(),
            Action::Port(v) => self.port = v,
            Action::Mode(v) => {
                self.mode = v;
                self.copied = None;
            }
            Action::Limit(v) => self.limit = v,
            Action::CustomMinutes(v) => self.custom_minutes = v.clamp(1, 1440),
            Action::Rotate => {
                self.pin = generate_pin();
                self.copied = None;
            }
            Action::User(v) => self.user = v,
            Action::Password(v) => self.password = v,
            Action::Upload(v) => self.upload = v,
            Action::Cap(v) => self.cap = v,
            Action::Confirm => {
                if let Some((root, _volume)) = self.pending.take() {
                    self.roots.push(root);
                    self.next += 1;
                }
            }
            Action::Cancel => self.pending = None,
            Action::Remove(i) => {
                self.roots.remove(i);
            }
            Action::Write(i, v) => self.roots[i].allow_upload = v,
            Action::Alias(i, v) => self.roots[i].alias = v,
            Action::Clear | Action::Copy(_) | Action::Pick => {
                unreachable!()
            }
        }
        Ok(())
    }

    fn config(&self, s: &Strings) -> Result<Config> {
        ensure!(!self.roots.is_empty(), s.need_folder);
        ensure!(self.pending.is_none(), s.confirm_share);
        let auth = match self.mode {
            Mode::Pin => AuthMode::Pin(self.pin.clone()),
            Mode::Basic => AuthMode::Basic {
                username: self.user.clone(),
                password: self.password.clone(),
            },
            Mode::None => AuthMode::None,
        };
        let config = Config {
            bind: (self.address.parse::<std::net::Ipv4Addr>()?, self.port).into(),
            auth,
            roots: self.roots.clone(),
            upload_enabled: self.upload,
            max_upload_bytes: u64::from(self.cap) * 1024 * 1024,
        };
        config.validate()?;
        Ok(config)
    }
}

impl App {
    pub(super) fn share_command(&mut self, ctx: &egui::Context, cmd: Command) -> Result<()> {
        let s = self.state.locale.strings();
        let share = &mut self.sharing;
        if cmd == Command::ToggleHttpServer && share.server.is_some() {
            return share.stop();
        }
        self.focus_panel(Panel::Server);
        let share = &mut self.sharing;
        if cmd == Command::ShareFolder {
            ensure!(share.server.is_none(), s.stop_first);
            let selected = &self.files.model.selected;
            let key = selected.primary.context(s.selection)?;
            let path = {
                let c = self.files.engine.catalog.read().expect("catalog");
                ensure!(selected.primary_current(&c).is_some(), s.changed);
                let v = c.index(key.volume).context(s.changed)?;
                crate::browser::path(
                    v,
                    if v.is_dir(key.entry) {
                        key.entry
                    } else {
                        v.parent(key.entry)
                    },
                )
            };
            return share.propose(&path);
        }
        if self.owner.is_some() {
            return Ok(());
        }
        let config = share.config(s)?;
        let minutes = share.effective_minutes();
        share.starting = true;
        self.request_owner(
            ctx,
            s.auth_share_start,
            owner::Action::Share { config, minutes },
        );
        Ok(())
    }

    pub(super) fn start_share(&mut self, config: Config, minutes: Option<u32>) -> Result<()> {
        let catalog = self.files.engine.catalog.clone();
        let server = Server::start(config, move |root, q| {
            fs_http::finish_search(root, q, |offset| {
                let c = catalog.read().expect("catalog");
                let index = c
                    .volumes
                    .values()
                    .map(crate::engine::Loaded::index)
                    .filter(|v| root.path().starts_with(&v.volume.mount))
                    .max_by_key(|v| v.volume.mount.components().count())
                    .ok_or(fs_http::BUSY)?;
                fs_http::search_candidates(index, root, q, offset)
            })
        })?;
        let share = &mut self.sharing;
        share.log = server.log.clone();
        share.expires_at =
            minutes.map(|mins| Instant::now() + Duration::from_secs(u64::from(mins) * 60));
        share.server = Some(server);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr};

    #[test]
    fn sharing_checks_inputs_before_authentication_and_rechecks_folders_before_listening()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("selected");
        std::fs::create_dir(&root)?;
        let mut share = Sharing::new();
        share.address = Ipv4Addr::LOCALHOST.to_string();
        share.port = 0;
        let s = crate::i18n::Locale::EN.strings();
        assert!(share.config(s).is_err());
        share.propose(&root)?;
        assert!(share.config(s).is_err());
        share.apply(&egui::Context::default(), Action::Confirm, s)?;
        share.mode = Mode::Basic;
        assert!(share.config(s).is_err());
        share.mode = Mode::Pin;
        let config = share.config(s)?;
        assert!(share.server.is_none() && share.expires_at.is_none());
        std::fs::rename(&root, temp.path().join("old"))?;
        std::fs::create_dir(&root)?;
        assert!(Server::start(config, |_, _| Err(fs_http::BUSY)).is_err());
        assert!(share.config(s).is_err());
        Ok(())
    }

    #[test]
    fn changing_share_options_cancels_the_pending_start() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut share = Sharing::new();
        let ctx = egui::Context::default();
        let s = crate::i18n::Locale::EN.strings();
        share.propose(tmp.path())?;
        share.apply(&ctx, Action::Confirm, s)?;
        for change in [
            Action::Address("127.0.0.1".into()),
            Action::Port(8081),
            Action::Limit(ShareLimit::Unlimited),
            Action::Mode(Mode::None),
            Action::Rotate,
            Action::Upload(true),
            Action::Write(0, true),
            Action::Remove(0),
        ] {
            share.starting = true;
            share.apply(&ctx, change, s)?;
            assert!(!share.starting && share.server.is_none() && share.expires_at.is_none());
        }
        share.starting = true;
        share.propose(tmp.path())?;
        assert!(!share.starting);
        Ok(())
    }

    #[test]
    fn share_duration_defaults_to_ten_minutes_and_clamps_custom() {
        let mut s = Sharing::new();
        assert_eq!(s.limit, ShareLimit::Minutes10);
        assert_eq!(s.effective_minutes(), Some(10));
        s.limit = ShareLimit::Minutes30;
        assert_eq!(s.effective_minutes(), Some(30));
        s.limit = ShareLimit::Minutes60;
        assert_eq!(s.effective_minutes(), Some(60));
        s.limit = ShareLimit::Custom;
        s.custom_minutes = 0;
        assert_eq!(s.effective_minutes(), Some(1));
        s.custom_minutes = 9999;
        assert_eq!(s.effective_minutes(), Some(1440));
        s.limit = ShareLimit::Unlimited;
        assert_eq!(s.effective_minutes(), None);
    }

    #[test]
    fn share_timer_expiry_stops_server_and_bundle_includes_pin() {
        let tmp = tempfile::tempdir().unwrap();
        let root_path = tmp.path().canonicalize().unwrap();
        let root = SharedRoot::new(1, "share".into(), &root_path, false, false).unwrap();
        let config = Config {
            bind: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            auth: AuthMode::Pin("123456".into()),
            roots: vec![root],
            upload_enabled: false,
            max_upload_bytes: 1024 * 1024,
        };
        let server = Server::start(config, |_, _| Err(fs_http::BUSY)).unwrap();
        let ctx = egui::Context::default();
        let mut s = Sharing::new();
        s.mode = Mode::Pin;
        s.pin = "123456".into();
        s.server = Some(server);
        s.expires_at = Some(Instant::now() + Duration::from_secs(60));
        let bundle = s.bundle_text().expect("running bundle");
        assert!(bundle.starts_with("http://127.0.0.1:"));
        assert!(bundle.ends_with("\nPIN: 123456"));
        s.apply(&ctx, Action::Copy(super::CopyTarget::Pin), &crate::i18n::EN)
            .unwrap();
        s.apply(
            &ctx,
            Action::Copy(super::CopyTarget::Bundle),
            &crate::i18n::EN,
        )
        .unwrap();
        assert!(s.copied(&ctx, super::CopyTarget::Bundle));
        assert!(!s.copied(&ctx, super::CopyTarget::Pin));
        assert!(!s.poll(&ctx, false).unwrap());
        assert!(s.server.is_some());

        // Simulate timer expiration and verify automatic shutdown.
        s.expires_at = Instant::now().checked_sub(Duration::from_secs(1));
        assert!(s.poll(&ctx, false).unwrap());
        assert!(s.server.is_none());
        assert!(s.expires_at.is_none());
        assert!(!s.copied(&ctx, super::CopyTarget::Bundle));
        assert!(
            s.apply(&ctx, Action::Copy(super::CopyTarget::Url), &crate::i18n::EN)
                .is_err()
        );
        assert!(!s.copied(&ctx, super::CopyTarget::Url));
    }
}
