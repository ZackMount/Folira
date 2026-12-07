use super::{App, Command, Panel};
use crate::i18n::Strings;
use anyhow::{Context, Result, ensure};
use fs_http::{AuthMode, Config, Server, SharedRoot, TransferLog, generate_pin};
use std::time::Duration;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Pin,
    Basic,
    None,
}
pub enum Action {
    Address(String),
    Detect,
    Port(u16),
    Mode(Mode),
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
    Copy,
    Clear,
}
pub struct Sharing {
    pub server: Option<Server>,
    pub log: TransferLog,
    pub address: String,
    pub port: u16,
    pub mode: Mode,
    pub pin: String,
    pub user: String,
    pub password: String,
    pub upload: bool,
    pub cap: u32,
    pub roots: Vec<SharedRoot>,
    pub pending: Option<(SharedRoot, bool)>,
    next: u32,
}
impl Sharing {
    pub fn new() -> Self {
        Self {
            server: None,
            log: TransferLog::default(),
            address: fs_http::lan_address().map_or_else(
                |e| {
                    eprintln!("LAN: {e}");
                    String::new()
                },
                |ip| ip.to_string(),
            ),
            port: 8080,
            mode: Mode::Pin,
            pin: generate_pin(),
            user: String::new(),
            password: String::new(),
            upload: false,
            cap: 1024,
            roots: vec![],
            pending: None,
            next: 1,
        }
    }
    pub fn stop(&mut self) -> Result<()> {
        if let Some(mut server) = self.server.take() {
            server.stop()?;
        }
        Ok(())
    }
    pub fn poll(&mut self, ctx: &egui::Context, visible: bool) -> Result<()> {
        if let Some(server) = &self.server {
            if server.finished() {
                return self.stop();
            }
            if visible {
                let (active, _) = self.log.active();
                let delay = if active.is_empty() {
                    Duration::from_secs(1)
                } else {
                    Duration::from_millis(250)
                };
                ctx.request_repaint_after(delay);
            }
        }
        Ok(())
    }
    fn propose(&mut self, path: &std::path::Path) -> Result<()> {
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
            Action::Copy => {
                ctx.copy_text(format!(
                    "http://{}/",
                    self.server.as_ref().context(s.offline)?.address
                ));
                return Ok(());
            }
            Action::Clear => {
                self.log.clear();
                return Ok(());
            }
            _ => (),
        }
        ensure!(self.server.is_none(), s.stop_first);
        match a {
            Action::Address(v) => self.address = v,
            Action::Detect => self.address = fs_http::lan_address()?.to_string(),
            Action::Port(v) => self.port = v,
            Action::Mode(v) => self.mode = v,
            Action::Rotate => self.pin = generate_pin(),
            Action::User(v) => self.user = v,
            Action::Password(v) => self.password = v,
            Action::Upload(v) => self.upload = v,
            Action::Cap(v) => self.cap = v,
            Action::Pick => {
                if let Some(path) = rfd::FileDialog::new().pick_folder() {
                    self.propose(&path)?;
                }
            }
            Action::Confirm => {
                let (root, _volume) = self.pending.take().expect("confirmed folder");
                self.roots.push(root);
                self.next += 1;
            }
            Action::Cancel => self.pending = None,
            Action::Remove(i) => {
                self.roots.remove(i);
            }
            Action::Write(i, v) => self.roots[i].allow_upload = v,
            Action::Alias(i, v) => self.roots[i].alias = v,
            Action::Clear | Action::Copy => unreachable!(),
        }
        Ok(())
    }
}
impl App {
    pub(super) fn share_command(&mut self, cmd: Command) -> Result<()> {
        let s = self.state.locale.strings();
        let share = &mut self.sharing;
        if cmd == Command::ToggleHttpServer && share.server.is_some() {
            return share.stop();
        }
        self.focus_panel(Panel::Server);
        let share = &mut self.sharing;
        let catalog = self.files.engine.catalog.clone();
        if cmd == Command::ShareFolder {
            ensure!(share.server.is_none(), s.stop_first);
            let selected = &self.files.model.selected;
            let key = selected.primary.context(s.selection)?;
            let path = {
                let c = catalog.read().expect("catalog");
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
        ensure!(!share.roots.is_empty(), s.need_folder);
        ensure!(share.pending.is_none(), s.confirm_share);
        let auth = match share.mode {
            Mode::Pin => AuthMode::Pin(share.pin.clone()),
            Mode::Basic => AuthMode::Basic {
                username: share.user.clone(),
                password: share.password.clone(),
            },
            Mode::None => AuthMode::None,
        };
        let config = Config {
            bind: (share.address.parse::<std::net::Ipv4Addr>()?, share.port).into(),
            auth,
            roots: share.roots.clone(),
            upload_enabled: share.upload,
            max_upload_bytes: u64::from(share.cap) * 1024 * 1024,
        };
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
        share.log = server.log.clone();
        share.server = Some(server);
        Ok(())
    }
}
