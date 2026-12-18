mod flow;
mod legacy;
mod nav;
mod scope;
use flow::{DiskGuide, Stage};
mod companion;
mod steps;
mod ui;

use super::App;
use crate::{
    commands::Command,
    i18n::Strings,
    preferences::permissions::{PermissionMode, StartupReason},
    shell::Action,
};
use crossbeam_channel::Receiver;
use egui::Context;
use fs_macos::permissions::{Access, FolderAccess, ProtectedFolder};
use std::{
    collections::{BTreeSet, VecDeque},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use ui_kit::{
    components as c,
    viewport::{AuxiliarySpec, auxiliary_window, setup_window},
};

pub(super) const FILES_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders";

const GUIDE_WIDTH: f32 = 600.;
const GUIDE_MIN_HEIGHT: f32 = 360.;
pub(super) const GUIDE_MAX_HEIGHT: f32 = 760.;

pub(super) fn window_title(s: &Strings) -> String {
    format!("{} — {}", s.fda_guide_title, crate::NAME)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PermissionTab {
    #[default]
    FullDisk,
    Scoped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GuideReason {
    #[default]
    Normal,
    FirstLaunch,
    UpdatedReauth,
    FdaRevoked,
    AfterRestart,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AuthTarget {
    Protected(ProtectedFolder, PathBuf),
    Selected(PathBuf),
}

pub struct PermissionGuideState {
    pub open: bool,
    pub tab: PermissionTab,
    pub reason: GuideReason,
    pub(super) selected_for_batch: BTreeSet<String>,
    pub(super) active_probe: Option<AuthTarget>,
    pending_probes: VecDeque<AuthTarget>,
    probe_rx: Option<Receiver<(AuthTarget, FolderAccess)>>,
    picker_rx: Option<Receiver<Vec<PathBuf>>>,
    pub(super) external_volumes: Vec<PathBuf>,
    last_volumes_refresh: Option<Instant>,
    pub(super) measured_body_height: f32,
    nav: nav::GuideNav,
    disk: DiskGuide,
    view: Option<(PermissionTab, Stage, bool, bool)>,
}

impl Default for PermissionGuideState {
    fn default() -> Self {
        Self {
            open: false,
            tab: PermissionTab::FullDisk,
            reason: GuideReason::Normal,
            selected_for_batch: BTreeSet::new(),
            active_probe: None,
            pending_probes: VecDeque::new(),
            probe_rx: None,
            picker_rx: None,
            external_volumes: Vec::new(),
            last_volumes_refresh: None,
            measured_body_height: 0.,
            nav: nav::GuideNav::default(),
            disk: DiskGuide::default(),
            view: None,
        }
    }
}

impl PermissionGuideState {
    pub fn open_for(&mut self, reason: GuideReason, mode: PermissionMode, granted: bool) {
        self.open = true;
        self.disk.leave();
        self.view = None;
        self.reason = reason;
        self.tab = if granted
            || matches!(
                reason,
                GuideReason::UpdatedReauth | GuideReason::FdaRevoked | GuideReason::AfterRestart
            ) {
            PermissionTab::FullDisk
        } else if mode == PermissionMode::Scoped {
            PermissionTab::Scoped
        } else {
            PermissionTab::FullDisk
        };
        self.measured_body_height = 0.;
        self.nav.reset();
        self.last_volumes_refresh = None;
    }

    pub fn from_startup(reason: StartupReason) -> Self {
        let mut state = Self::default();
        match reason {
            StartupReason::FirstLaunch => {
                state.open_for(GuideReason::FirstLaunch, PermissionMode::Undecided, false);
            }
            StartupReason::UpdatedReauth => {
                state.open_for(GuideReason::UpdatedReauth, PermissionMode::FullDisk, false);
            }
            StartupReason::FdaRevoked => {
                state.open_for(GuideReason::FdaRevoked, PermissionMode::FullDisk, false);
            }
            StartupReason::ScopedEmpty => {
                state.open_for(GuideReason::Normal, PermissionMode::Scoped, false);
            }
            StartupReason::Ready => {}
        }
        state
    }

    fn refresh_external_volumes(&mut self) {
        self.last_volumes_refresh = Some(Instant::now());
        if let Ok(paths) = fs_macos::volumes::mounted_external_paths_silent() {
            self.external_volumes = paths;
        }
    }

    pub(super) fn is_probing_path(&self, path: &Path) -> bool {
        self.active_probe.as_ref().is_some_and(|t| t.path() == path)
    }

    pub(super) fn is_busy(&self) -> bool {
        self.active_probe.is_some() || self.picker_rx.is_some()
    }

    fn modern(&self) -> bool {
        self.disk.pane == flow::SettingsPane::Privacy
    }

    fn desired_window_height(&self, ctx: &Context, s: &Strings, granted: bool, home: &Path) -> f32 {
        if !self.modern() {
            return legacy::height(self, ctx, granted, home);
        }
        if self.tab == PermissionTab::Scoped && !granted {
            return self
                .measured_body_height
                .ceil()
                .clamp(GUIDE_WIDTH, GUIDE_MAX_HEIGHT);
        }
        if self.disk.stage == Stage::Restart && !granted {
            return ui::restart_height(ctx, s, self).max(GUIDE_MIN_HEIGHT);
        }
        // Never seed an entrance or a return with the previous page's height.
        // The first correction would otherwise arrive after the opening fade.
        let showing_home = matches!(
            self.view,
            Some((PermissionTab::FullDisk,Stage::Overview | Stage::Settings,previous,_)) if previous == granted
        );
        let height = if showing_home {
            self.measured_body_height
        } else {
            ui::initial_height(ctx, s, self, granted)
        };
        height.ceil().max(GUIDE_WIDTH)
    }
}

#[derive(Debug)]
enum GuideAction {
    Run(Command),
    DragApp,
    RevealApp,
    OpenFilesSettings,
    GoTo(Stage),
    ChooseScope,
    Restart,
    Return,
    Resume,
    PickFolders,
    ApplyScoped,
    SyncScope,
    QueueProbes(Vec<AuthTarget>),
    Close,
}

pub(super) struct GuideContext<'a> {
    pub(super) s: &'static Strings,
    pub(super) granted: bool,
    pub(super) home: &'a Path,
    pub(super) bundle: Option<&'a Path>,
}

pub(super) fn protected_label(folder: ProtectedFolder, s: &Strings) -> &'static str {
    match folder {
        ProtectedFolder::Desktop => s.perm_folder_desktop,
        ProtectedFolder::Documents => s.perm_folder_documents,
        ProtectedFolder::Downloads => s.perm_folder_downloads,
        ProtectedFolder::Pictures => s.perm_folder_pictures,
        ProtectedFolder::Music => s.perm_folder_music,
        ProtectedFolder::Movies => s.perm_folder_movies,
        ProtectedFolder::ICloudDrive => s.perm_folder_icloud,
        ProtectedFolder::CloudStorage => s.perm_folder_cloud_storage,
    }
}

pub(super) fn short_path(path: &Path, home: &Path) -> String {
    path.strip_prefix(home).map_or_else(
        |_| path.display().to_string(),
        |rel| {
            if rel.as_os_str().is_empty() {
                "~".to_owned()
            } else {
                format!("~/{}", rel.display())
            }
        },
    )
}

impl App {
    pub(super) fn show_permission_guide_window(&mut self, ctx: &Context, frame: &eframe::Frame) {
        let hidden = ui_kit::macos::is_hidden();
        let guide = &mut self.overlays.permission_guide;
        if (hidden || !guide.open) && guide.disk.stage == Stage::Settings {
            guide.disk.leave();
            self.state.permissions.setup_started_at = None;
        }
        if hidden
            || (!guide.open && !ui_kit::viewport::is_auxiliary_closing(ctx, "permission-guide"))
        {
            return;
        }
        if self.overlays.permission_guide.tab == PermissionTab::Scoped
            && self
                .overlays
                .permission_guide
                .last_volumes_refresh
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
        {
            self.overlays.permission_guide.refresh_external_volumes();
        }
        let s = self.state.locale.strings();
        let granted = self.access == Access::LikelyGranted;
        self.overlays.permission_guide.disk.restart_busy =
            self.overlays.permission_guide.disk.stage == Stage::Restart && self.restart_busy();

        let window_title = window_title(s);
        self.overlays
            .permission_guide
            .disk
            .prepare_companion(ctx, &window_title, s);
        let bundle = ui_kit::macos::drag::current_app_bundle();
        let guide = &mut self.overlays.permission_guide;
        let target_h = guide.desired_window_height(ctx, s, granted, &self.home);

        let mut open = self.overlays.permission_guide.open;
        let mut actions = Vec::new();
        let mut measured_h = self.overlays.permission_guide.measured_body_height;
        let home = self.home.clone();
        let perms = &mut self.state.permissions;
        let guide = &mut self.overlays.permission_guide;

        let modern = guide.modern();
        let (width, min_height) = if modern {
            (GUIDE_WIDTH, GUIDE_MIN_HEIGHT)
        } else {
            (legacy::WIDTH, legacy::MIN_HEIGHT)
        };
        let spec = AuxiliarySpec {
            id_salt: "permission-guide",
            title: s.fda_guide_title,
            window_title: &window_title,
            icon: c::Icon::Shield,
            default_size: [width, target_h],
            min_size: [width, min_height],
            target_height: Some(target_h),
            resizable: false,
            floating: !modern,
            capture_keys: true,
        };
        let body = |ui: &mut egui::Ui, keep_open: &mut bool| {
            let gctx = GuideContext {
                s,
                granted,
                home: &home,
                bundle: bundle.as_deref(),
            };
            (actions, measured_h) = ui::body(ui, &gctx, perms, guide);
            if actions.iter().any(|a| matches!(a, GuideAction::Close)) {
                *keep_open = false;
            }
        };
        if modern {
            setup_window(ctx, spec, &mut open, body);
        } else {
            auxiliary_window(ctx, spec, &mut open, body);
        }
        self.overlays.permission_guide.measured_body_height = measured_h;
        let next_h = self
            .overlays
            .permission_guide
            .desired_window_height(ctx, s, granted, &self.home);
        if open && (next_h - target_h).abs() > 1.0 {
            ctx.request_repaint();
        }
        self.overlays.permission_guide.open = open;

        if !open {
            self.state.permissions.setup_started_at = None;
            self.overlays.permission_guide.disk.leave();
            self.overlays.permission_guide.cancel_folder_requests();
            if !ui_kit::viewport::is_auxiliary_closing(ctx, "permission-guide") {
                ui_kit::macos::sync_after_auxiliary_close();
            }
        }
        if open {
            self.handle_guide_actions(ctx, &window_title, bundle.as_deref(), actions);
            self.open_pending_settings(ctx);
            self.show_access_companion(ctx, bundle.as_deref(), frame);
            if self.overlays.permission_guide.disk.stage != Stage::Settings {
                self.state.permissions.setup_started_at = None;
            }
        }
    }

    fn handle_guide_actions(
        &mut self,
        ctx: &Context,
        window_title: &str,
        bundle: Option<&Path>,
        actions: Vec<GuideAction>,
    ) {
        for action in actions {
            match action {
                GuideAction::Close => {}
                GuideAction::ChooseScope => {
                    let guide = &mut self.overlays.permission_guide;
                    guide.page(Stage::Overview);
                    guide.tab = PermissionTab::Scoped;
                    ctx.request_repaint();
                }
                GuideAction::GoTo(stage) => {
                    self.overlays.permission_guide.page(stage);
                    ctx.request_repaint();
                }
                GuideAction::Restart => self.restart_for_access(ctx),
                GuideAction::Run(cmd) => self.dispatch(ctx, Action::Run(cmd)),
                GuideAction::Return => {
                    self.overlays.permission_guide.disk.finish(false);
                    ctx.request_repaint();
                }
                GuideAction::Resume => {
                    self.overlays.permission_guide.tab = PermissionTab::FullDisk;
                    self.overlays.permission_guide.page(Stage::Overview);
                    ctx.request_repaint();
                }
                GuideAction::DragApp | GuideAction::RevealApp => {
                    if let Some(path) = bundle
                        && (matches!(action, GuideAction::RevealApp)
                            || !ui_kit::macos::drag::begin_file_drag(window_title, path))
                        && let Err(error) = ui_kit::macos::workspace::reveal_in_finder(&[path])
                    {
                        self.error(ctx, &error.into());
                    }
                }
                GuideAction::OpenFilesSettings => {
                    if let Err(e) = ui_kit::macos::workspace::open_url(FILES_SETTINGS) {
                        self.error(ctx, &e.into());
                    } else {
                        self.probe_on_focus = true;
                    }
                }
                GuideAction::PickFolders => self.pick_custom_folders(ctx),
                GuideAction::QueueProbes(targets) => self.enqueue_folder_probes(ctx, targets),
                GuideAction::ApplyScoped => {
                    self.state.permissions.mode = PermissionMode::Scoped;
                    self.overlays.permission_guide.reason = GuideReason::Normal;
                    self.overlays.permission_guide.open = false;
                    self.save_and_sync_scoped(ctx);
                    ui_kit::macos::sync_after_auxiliary_close();
                }
                GuideAction::SyncScope => self.save_and_sync_scoped(ctx),
            }
        }
    }

    fn save_and_sync_scoped(&mut self, ctx: &Context) {
        self.save_at = Some(Instant::now());
        if self.state.permissions.mode == PermissionMode::Scoped
            && let Err(e) = self.sync_index_target()
        {
            self.error(ctx, &e);
        }
    }
}

#[cfg(test)]
mod tests;
