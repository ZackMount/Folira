mod nav;
mod ui;

use super::App;
use crate::{
    commands::Command,
    i18n::Strings,
    preferences::permissions::{FolderDecision, PermissionMode, StartupReason},
    shell::Action,
};
use crossbeam_channel::{Receiver, unbounded};
use egui::Context;
use fs_macos::permissions::{self, Access, FolderAccess, ProtectedFolder};
use std::{
    collections::{BTreeSet, VecDeque},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use ui_kit::{
    components as c,
    theme::{Space, look},
    viewport::{AuxiliarySpec, auxiliary_window},
};

pub(super) const FULL_DISK_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
pub(super) const FILES_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders";

const GUIDE_WIDTH: f32 = 528.;
const GUIDE_MIN_HEIGHT: f32 = 220.;
pub(super) const GUIDE_MAX_HEIGHT: f32 = 760.;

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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AuthTarget {
    Protected(ProtectedFolder, PathBuf),
    ExternalVolume(PathBuf),
    CustomProtected {
        path: PathBuf,
        protected: ProtectedFolder,
    },
}

impl AuthTarget {
    pub(super) fn path(&self) -> &Path {
        match self {
            Self::Protected(_, p)
            | Self::ExternalVolume(p)
            | Self::CustomProtected { path: p, .. } => p.as_path(),
        }
    }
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
        }
    }
}

impl PermissionGuideState {
    pub fn open_for(&mut self, reason: GuideReason, mode: PermissionMode, granted: bool) {
        self.open = true;
        self.reason = reason;
        self.tab =
            if granted || matches!(reason, GuideReason::UpdatedReauth | GuideReason::FdaRevoked) {
                PermissionTab::FullDisk
            } else if mode == PermissionMode::Scoped {
                PermissionTab::Scoped
            } else {
                PermissionTab::FullDisk
            };
        self.measured_body_height = 0.;
        self.nav.reset();
        self.refresh_external_volumes();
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
        self.active_probe.is_some()
    }

    fn desired_window_height(&self, ctx: &Context, granted: bool, home: &Path) -> f32 {
        let l = look(ctx);
        let chrome = 2. * l.margin + l.bar_height() + l.gap + 2. * Space::LG + 4.;
        if self.measured_body_height > 20. {
            return (chrome + self.measured_body_height)
                .ceil()
                .clamp(GUIDE_MIN_HEIGHT, GUIDE_MAX_HEIGHT);
        }
        // First-frame estimate before initial measurement so the window opens near its final height.
        let estimate = if granted {
            228.
        } else if self.tab == PermissionTab::FullDisk {
            if matches!(
                self.reason,
                GuideReason::UpdatedReauth | GuideReason::FdaRevoked
            ) {
                508.
            } else {
                432.
            }
        } else {
            let folder_count = ProtectedFolder::ALL
                .into_iter()
                .filter(|f| permissions::directory_exists_silent(&f.path(home)))
                .count();
            let ext_rows = if self.external_volumes.is_empty() {
                0.
            } else {
                40. + self.external_volumes.len() as f32 * 34.
            };
            chrome + 190. + folder_count as f32 * 34. + ext_rows
        };
        estimate.ceil().clamp(GUIDE_MIN_HEIGHT, GUIDE_MAX_HEIGHT)
    }
}

#[derive(Debug)]
pub(super) enum GuideAction {
    Run(Command),
    OpenFilesSettings,
    DragApp,
    RevealApp,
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
    pub(super) app_name: &'a str,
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
    pub(super) fn poll_permission_guide(&mut self, ctx: &Context) {
        let mut changed = false;
        if let Some(rx) = self.overlays.permission_guide.probe_rx.take() {
            let mut keep = true;
            while let Ok((target, result)) = rx.try_recv() {
                keep = false;
                self.overlays.permission_guide.active_probe = None;
                changed |= self.apply_probe_result(&target, result);
            }
            if keep {
                self.overlays.permission_guide.probe_rx = Some(rx);
            }
        }
        if let Some(rx) = self.overlays.permission_guide.picker_rx.take() {
            let mut keep = true;
            while let Ok(paths) = rx.try_recv() {
                keep = false;
                let mut to_probe = Vec::new();
                for raw in paths {
                    let path = raw.canonicalize().unwrap_or(raw);
                    if let Some(folder) = ProtectedFolder::containing(&path, &self.home)
                        && self.state.permissions.decision(folder) != FolderDecision::Granted
                    {
                        if path == folder.path(&self.home) {
                            to_probe.push(AuthTarget::Protected(folder, path));
                        } else {
                            to_probe.push(AuthTarget::CustomProtected {
                                path,
                                protected: folder,
                            });
                        }
                    } else if permissions::is_removable_volume_path(&path)
                        && !self.state.permissions.is_folder_enabled(&path)
                    {
                        to_probe.push(AuthTarget::ExternalVolume(path));
                    } else {
                        self.state.permissions.upsert_scoped_folder(path, true);
                        changed = true;
                    }
                }
                if !to_probe.is_empty() {
                    self.enqueue_folder_probes(ctx, to_probe);
                }
            }
            if keep {
                self.overlays.permission_guide.picker_rx = Some(rx);
            }
        }
        if self.overlays.permission_guide.active_probe.is_none()
            && let Some(next) = self.overlays.permission_guide.pending_probes.pop_front()
        {
            self.start_folder_probe(ctx, next);
        }
        if changed {
            if self.state.permissions.mode == PermissionMode::Scoped
                && let Err(e) = self.sync_index_target()
            {
                self.error(ctx, &e);
            }
            self.save_at = Some(Instant::now());
            ctx.request_repaint();
        }
    }

    fn apply_probe_result(&mut self, target: &AuthTarget, result: FolderAccess) -> bool {
        match target {
            AuthTarget::Protected(folder, path) => {
                let decision = match result {
                    FolderAccess::Granted => FolderDecision::Granted,
                    FolderAccess::Denied => FolderDecision::Denied,
                    FolderAccess::NotFound | FolderAccess::Error => FolderDecision::Skipped,
                };
                self.state.permissions.set_decision(*folder, decision);
                self.overlays
                    .permission_guide
                    .selected_for_batch
                    .remove(folder.key());
                if result == FolderAccess::Granted {
                    self.state
                        .permissions
                        .upsert_scoped_folder(path.clone(), true);
                } else {
                    self.state.permissions.remove_scoped_folder(path);
                }
                true
            }
            AuthTarget::ExternalVolume(path) => {
                if result == FolderAccess::Granted {
                    self.state
                        .permissions
                        .upsert_scoped_folder(path.clone(), true);
                    true
                } else {
                    false
                }
            }
            AuthTarget::CustomProtected { path, protected } => {
                let decision = match result {
                    FolderAccess::Granted => FolderDecision::Granted,
                    FolderAccess::Denied => FolderDecision::Denied,
                    FolderAccess::NotFound | FolderAccess::Error => FolderDecision::Skipped,
                };
                self.state.permissions.set_decision(*protected, decision);
                if result == FolderAccess::Granted {
                    self.state
                        .permissions
                        .upsert_scoped_folder(path.clone(), true);
                }
                true
            }
        }
    }

    pub(super) fn show_permission_guide_window(&mut self, ctx: &Context) {
        if ui_kit::macos::is_hidden()
            || (!self.overlays.permission_guide.open
                && !ui_kit::viewport::is_auxiliary_closing(ctx, "permission-guide"))
        {
            return;
        }
        if self
            .overlays
            .permission_guide
            .last_volumes_refresh
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
        {
            self.overlays.permission_guide.refresh_external_volumes();
        }
        let s = self.state.locale.strings();
        let granted = self.access == Access::LikelyGranted;
        let window_title = format!("{} — {}", s.fda_guide_title, crate::NAME);
        let bundle = ui_kit::macos::drag::current_app_bundle();
        let app_name = bundle.as_deref().and_then(|p| p.file_name()).map_or_else(
            || format!("{}.app", crate::NAME),
            |n| n.to_string_lossy().into_owned(),
        );
        let target_h = self
            .overlays
            .permission_guide
            .desired_window_height(ctx, granted, &self.home);

        let mut open = self.overlays.permission_guide.open;
        let mut actions = Vec::new();
        let mut measured_h = self.overlays.permission_guide.measured_body_height;
        let home = self.home.clone();
        let perms = &mut self.state.permissions;
        let guide = &mut self.overlays.permission_guide;

        auxiliary_window(
            ctx,
            AuxiliarySpec {
                id_salt: "permission-guide",
                title: s.fda_guide_title,
                window_title: &window_title,
                icon: c::Icon::Shield,
                default_size: [GUIDE_WIDTH, target_h],
                min_size: [GUIDE_WIDTH, GUIDE_MIN_HEIGHT],
                target_height: Some(target_h),
                resizable: false,
                floating: true,
                capture_keys: true,
            },
            &mut open,
            |ui, keep_open| {
                let gctx = GuideContext {
                    s,
                    granted,
                    home: &home,
                    bundle: bundle.as_deref(),
                    app_name: &app_name,
                };
                let (emitted, natural_h) = ui::body(ui, &gctx, perms, guide);
                actions = emitted;
                measured_h = natural_h;
                if actions.iter().any(|a| matches!(a, GuideAction::Close)) {
                    *keep_open = false;
                }
            },
        );
        self.overlays.permission_guide.measured_body_height = measured_h;
        let next_h = self
            .overlays
            .permission_guide
            .desired_window_height(ctx, granted, &self.home);
        if open && (next_h - target_h).abs() > 1.0 {
            ctx.request_repaint();
        }
        self.overlays.permission_guide.open = open;
        if !open {
            self.overlays.permission_guide.pending_probes.clear();
            if !ui_kit::viewport::is_auxiliary_closing(ctx, "permission-guide") {
                ui_kit::macos::sync_after_auxiliary_close();
            }
        }
        self.handle_guide_actions(ctx, &window_title, bundle.as_deref(), actions);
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
                GuideAction::Run(cmd) => self.dispatch(ctx, Action::Run(cmd)),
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

    fn enqueue_folder_probes(&mut self, ctx: &Context, targets: Vec<AuthTarget>) {
        for target in targets {
            let already = self.overlays.permission_guide.active_probe.as_ref() == Some(&target)
                || self
                    .overlays
                    .permission_guide
                    .pending_probes
                    .contains(&target);
            if !already {
                self.overlays
                    .permission_guide
                    .pending_probes
                    .push_back(target);
            }
        }
        if self.overlays.permission_guide.active_probe.is_none()
            && let Some(next) = self.overlays.permission_guide.pending_probes.pop_front()
        {
            self.start_folder_probe(ctx, next);
        }
    }

    fn pick_custom_folders(&mut self, ctx: &Context) {
        if self.overlays.permission_guide.picker_rx.is_some() {
            return;
        }
        let (tx, rx) = unbounded();
        let repaint = ctx.clone();
        let title = self.state.locale.strings().perm_add_folder.to_owned();
        if ui_kit::macos::panel::pick_directories(&title, move |paths| {
            let _ = tx.send(paths);
            repaint.request_repaint();
        }) {
            self.overlays.permission_guide.picker_rx = Some(rx);
        }
    }

    fn start_folder_probe(&mut self, ctx: &Context, target: AuthTarget) {
        if self.overlays.permission_guide.probe_rx.is_some() {
            return;
        }
        let path = target.path().to_path_buf();
        self.overlays.permission_guide.active_probe = Some(target.clone());
        let (tx, rx) = unbounded();
        let repaint = ctx.clone();
        self.overlays.permission_guide.probe_rx = Some(rx);
        thread::spawn(move || {
            let access = permissions::request_folder_access(&path);
            let _ = tx.send((target, access));
            repaint.request_repaint();
        });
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
mod tests {
    use super::{GuideAction, GuideContext, GuideReason, PermissionGuideState, PermissionTab, ui};
    use crate::{
        commands::Command,
        i18n::Locale,
        preferences::permissions::{PermissionMode, PermissionSettings},
    };
    use egui::{Pos2, RawInput, Rect, vec2};

    #[test]
    fn permission_guide_tabs_measure_distinct_adaptive_heights_and_shrink_back() {
        let ctx = egui::Context::default();
        let look = ui_kit::theme::Look::default();
        ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(false, look.accent));
        let tmp = tempfile::tempdir().expect("tempdir");
        for name in [
            "Desktop",
            "Documents",
            "Downloads",
            "Pictures",
            "Music",
            "Movies",
            "Library/Mobile Documents",
            "Library/CloudStorage",
        ] {
            std::fs::create_dir_all(tmp.path().join(name)).expect("dir");
        }
        let s = Locale::by_code("zh-CN").expect("zh-CN").strings();
        let mut perms = PermissionSettings::default();
        let mut guide = PermissionGuideState {
            open: true,
            tab: PermissionTab::FullDisk,
            external_volumes: vec!["/Volumes/Backup".into(), "/Volumes/Media".into()],
            ..Default::default()
        };

        let mut render = |t: f64, tab: PermissionTab, win_h: f32| -> f32 {
            guide.tab = tab;
            let mut natural_h = 0.0_f32;
            let _ = ctx.run(
                RawInput {
                    time: Some(t),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(528., win_h))),
                    ..RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let gctx = GuideContext {
                            s,
                            granted: false,
                            home: tmp.path(),
                            bundle: None,
                            app_name: "Folira.app",
                        };
                        natural_h = ui::body(ui, &gctx, &mut perms, &mut guide).1;
                    });
                },
            );
            guide.measured_body_height = natural_h;
            guide.desired_window_height(&ctx, false, tmp.path())
        };

        // Start compact on FullDisk (~411 pt).
        let fda_initial = render(1.0, PermissionTab::FullDisk, 412.);
        // Switching to Scoped while the window is still compact (412 pt) must immediately
        // report the full unclipped Scoped height (~600+ pt) so the window expands smoothly.
        let scoped_h = render(1.05, PermissionTab::Scoped, fda_initial);
        // Switching back to FullDisk while the window is tall must immediately report compact
        // height (~411 pt) so the window shrinks smoothly with zero bottom void.
        let fda_back = render(1.10, PermissionTab::FullDisk, scoped_h);
        assert!(
            scoped_h > fda_initial + 120.,
            "expected Scoped tab much taller than FullDisk: scoped={scoped_h}, fda={fda_initial}"
        );
        assert!(
            (fda_back - fda_initial).abs() < 2.0 && fda_back < 450.,
            "expected FullDisk to shrink cleanly back without bottom void: initial={fda_initial}, back={fda_back}"
        );
    }

    #[test]
    fn permission_guide_scoped_select_all_and_objective_revoked_copy() {
        let ctx = egui::Context::default();
        let look = ui_kit::theme::Look::default();
        ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(false, look.accent));
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(tmp.path().join("Desktop")).expect("desktop");
        std::fs::create_dir_all(tmp.path().join("Documents")).expect("docs");

        for locale in Locale::ALL {
            let s = locale.strings();
            assert!(!s.perm_revoked_body.contains("避免突然弹出"));
            assert!(!s.perm_revoked_body.contains("unexpected"));
        }

        let zh = Locale::by_code("zh-CN").expect("zh-CN").strings();
        let mut perms = PermissionSettings::default();
        let mut guide = PermissionGuideState {
            open: true,
            tab: PermissionTab::Scoped,
            ..Default::default()
        };
        ui_kit::text::begin_capture(&ctx);
        let _ = ctx.run(
            RawInput {
                time: Some(1.0),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(528., 640.))),
                ..RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let gctx = GuideContext {
                        s: zh,
                        granted: false,
                        home: tmp.path(),
                        bundle: None,
                        app_name: "Folira.app",
                    };
                    let _ = ui::body(ui, &gctx, &mut perms, &mut guide);
                });
            },
        );
        let captured = ui_kit::text::take_captured(&ctx).join(" ");
        assert!(
            captured.contains(zh.select_all),
            "expected select-all header above protected folders: {captured}"
        );
    }

    struct GuideTestRig {
        ctx: egui::Context,
        tmp: tempfile::TempDir,
        perms: PermissionSettings,
        guide: PermissionGuideState,
        time: f64,
    }

    impl GuideTestRig {
        fn new() -> Self {
            let ctx = egui::Context::default();
            let look = ui_kit::theme::Look::default();
            ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(false, look.accent));
            let tmp = tempfile::tempdir().expect("tempdir");
            std::fs::create_dir_all(tmp.path().join("Desktop")).expect("desktop");
            std::fs::create_dir_all(tmp.path().join("Documents")).expect("docs");
            let mut guide = PermissionGuideState::default();
            guide.open_for(GuideReason::Normal, PermissionMode::FullDisk, false);
            Self {
                ctx,
                tmp,
                perms: PermissionSettings::default(),
                guide,
                time: 1.0,
            }
        }

        fn step(
            &mut self,
            granted: bool,
            key: Option<(egui::Key, egui::Modifiers)>,
        ) -> Vec<GuideAction> {
            self.time += 0.05;
            let events = key.map_or_default(|(k, modifiers)| {
                vec![egui::Event::Key {
                    key: k,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }]
            });
            let mut out = Vec::new();
            let s = Locale::EN.strings();
            let _ = self.ctx.run(
                RawInput {
                    time: Some(self.time),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(528., 640.))),
                    events,
                    ..RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let gctx = GuideContext {
                            s,
                            granted,
                            home: self.tmp.path(),
                            bundle: None,
                            app_name: "Folira.app",
                        };
                        out = ui::body(ui, &gctx, &mut self.perms, &mut self.guide).0;
                    });
                },
            );
            out
        }
    }

    #[test]
    fn permission_guide_keyboard_navigation_covers_fda_controls_and_shortcuts() {
        let mut rig = GuideTestRig::new();
        let none = egui::Modifiers::NONE;
        let cmd = egui::Modifiers::COMMAND;

        // Initial FullDisk frame collects segmented control + Settings + Drag card + Recheck.
        let _ = rig.step(false, None);
        assert_eq!(rig.guide.nav.slot_count(), 4);
        assert_eq!(rig.guide.nav.focused_visual_index(), 0);

        // ArrowRight/ArrowLeft on segmented control switches FullDisk <-> Scoped.
        let _ = rig.step(false, Some((egui::Key::ArrowRight, none)));
        assert_eq!(rig.guide.tab, PermissionTab::Scoped);
        let _ = rig.step(false, None);
        assert!(rig.guide.nav.slot_count() >= 5);
        let _ = rig.step(false, Some((egui::Key::ArrowLeft, none)));
        assert_eq!(rig.guide.tab, PermissionTab::FullDisk);
        let _ = rig.step(false, None);

        // Tab through FullDisk controls and activate each via Enter / Space.
        let _ = rig.step(false, Some((egui::Key::Tab, none)));
        assert_eq!(rig.guide.nav.focused_visual_index(), 1);
        let acts = rig.step(false, Some((egui::Key::Enter, none)));
        assert!(
            acts.iter()
                .any(|a| matches!(a, GuideAction::Run(Command::Privacy)))
        );

        let _ = rig.step(false, Some((egui::Key::Tab, none)));
        assert_eq!(rig.guide.nav.focused_visual_index(), 2);
        let acts = rig.step(false, Some((egui::Key::Enter, none)));
        assert!(acts.iter().any(|a| matches!(a, GuideAction::RevealApp)));

        let _ = rig.step(false, Some((egui::Key::Tab, none)));
        assert_eq!(rig.guide.nav.focused_visual_index(), 3);
        let acts = rig.step(false, Some((egui::Key::Space, none)));
        assert!(
            acts.iter()
                .any(|a| matches!(a, GuideAction::Run(Command::Probe)))
        );

        // Cmd+R probes; Esc and Cmd+W close.
        let acts = rig.step(false, Some((egui::Key::R, cmd)));
        assert!(
            acts.iter()
                .any(|a| matches!(a, GuideAction::Run(Command::Probe)))
        );
        let acts = rig.step(false, Some((egui::Key::Escape, none)));
        assert!(acts.iter().any(|a| matches!(a, GuideAction::Close)));
        let acts = rig.step(false, Some((egui::Key::W, cmd)));
        assert!(acts.iter().any(|a| matches!(a, GuideAction::Close)));
    }

    #[test]
    fn permission_guide_keyboard_navigation_covers_scoped_and_granted_views() {
        let mut rig = GuideTestRig::new();
        let none = egui::Modifiers::NONE;
        let cmd = egui::Modifiers::COMMAND;

        let _ = rig.step(false, None);
        // Cmd+2 jumps to Scoped tab, Tab focuses Select All tristate, Space toggles batch selection.
        let _ = rig.step(false, Some((egui::Key::Num2, cmd)));
        assert_eq!(rig.guide.tab, PermissionTab::Scoped);
        let _ = rig.step(false, None);
        let _ = rig.step(false, Some((egui::Key::Tab, none)));
        let before = rig.guide.selected_for_batch.len();
        let _ = rig.step(false, Some((egui::Key::Space, none)));
        assert_ne!(
            rig.guide.selected_for_batch.len(),
            before,
            "Space on select-all checkbox must toggle batch selection"
        );
        let _ = rig.step(false, Some((egui::Key::Num1, cmd)));
        assert_eq!(rig.guide.tab, PermissionTab::FullDisk);

        // Granted view: Tab + Enter activates Done -> Close.
        rig.guide.nav.reset();
        let _ = rig.step(true, None);
        assert_eq!(rig.guide.nav.slot_count(), 2);
        let _ = rig.step(true, Some((egui::Key::Tab, none)));
        let acts = rig.step(true, Some((egui::Key::Enter, none)));
        assert!(
            acts.iter().any(|a| matches!(a, GuideAction::Close)),
            "expected Close from Done button in granted view: {acts:?}"
        );
    }
}
