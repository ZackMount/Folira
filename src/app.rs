mod actions;
pub(crate) mod denials;
mod dialogs;
pub(crate) mod events;
pub(crate) mod files;
mod frame;
mod lifecycle;
mod mcp;
pub(crate) mod navigation;
mod overlays;
mod owner;
mod permission_guide;
pub(crate) mod reopen;
pub(crate) mod search;
pub(crate) mod sharing;
use crate::{
    commands::{self, Command, Panel},
    i18n::Strings,
    native::Native,
    notifications::{Message, Notices},
    preferences::{Preferences, Settings},
    shell::Action,
};
use anyhow::{Context as _, Result};
use egui::{Context, ViewportCommand};
use fs_macos::permissions::{self, Access};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use ui_kit::{
    fonts, macos,
    theme::{self, Palette, ThemeMode},
};
const CUT_MARKER: &str = "com.folira.clipboard.cut";

// A busy writer leaves the last visible paint snapshot on screen until the next frame.
pub(crate) fn frame_read<'a, T>(
    ctx: &Context,
    lock: &'a std::sync::RwLock<T>,
) -> Option<std::sync::RwLockReadGuard<'a, T>> {
    match lock.try_read() {
        Ok(view) => Some(view),
        Err(std::sync::TryLockError::WouldBlock) => {
            if macos::presentation() == macos::Presentation::Active {
                ctx.request_repaint_after(crate::engine::BACKGROUND_REPAINT);
            }
            None
        }
        Err(std::sync::TryLockError::Poisoned(e)) => panic!("{e}"),
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum LaunchMode {
    Foreground,
    Background,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lifecycle {
    Running,
    Quitting,
}

pub struct App {
    state: Settings,
    path: PathBuf,
    home: PathBuf,
    cli_roots: Vec<PathBuf>,
    native: Native,
    prefs: Preferences,
    notices: Notices,
    overlays: overlays::Overlays,
    dialogs: dialogs::DialogQueue,
    owner: Option<owner::Pending>,
    updater: crate::updater::Updater,
    access: Access,
    sharing: sharing::Sharing,
    mcp: Option<crate::mcp::Host>,
    monitor: events::Monitor,
    files: files::Files,
    search: search::Window,
    advanced: search::Advanced,
    last_probe: Instant,
    probe_on_focus: bool,
    save_at: Option<Instant>,
    launch_at_login: bool,
    launch_mode: LaunchMode,
    lifecycle: Lifecycle,
    reopen: reopen::Reopen,
    alignment_error: bool,
    ime: navigation::ImeState,
    nav: navigation::PanelFocus,
    clear_rgba: [f32; 4],
    last_input_at: Instant,
}
fn resolve(mode: ThemeMode) -> Result<bool> {
    Ok(match mode {
        ThemeMode::System => macos::dark()?,
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
    })
}
pub(crate) fn resolve_data_home() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("FOLIRA_DATA_HOME") {
        let path = PathBuf::from(path).canonicalize()?;
        anyhow::ensure!(path.is_dir(), "FOLIRA_DATA_HOME must be a directory");
        Ok(path)
    } else {
        std::env::home_dir().context("macOS home directory")
    }
}

pub(super) fn apply_dock_policy(dock: crate::preferences::DockSettings) {
    macos::set_dock_policy(
        dock.show_in_dock,
        dock.hide_dock_on_close,
        crate::APP_ICON_PNG,
    );
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        start_hidden: bool,
        reopen: reopen::Reopen,
    ) -> Result<Self> {
        let ctx = &cc.egui_ctx;
        let home = resolve_data_home()?;
        let path = home.join("Library/Application Support/Folira/preferences.json");
        let (mut state, recovered_err) = Settings::load_or_recover(&path);
        let launch_mode = if start_hidden {
            macos::mark_hidden(true);
            LaunchMode::Background
        } else {
            LaunchMode::Foreground
        };
        apply_dock_policy(state.general.dock);
        let render_state = cc
            .wgpu_render_state
            .as_ref()
            .context("Metal device unavailable")?;
        ui_kit::layers::install_blur_renderer(ctx, render_state);
        let info = render_state.adapter.get_info();
        let renderer = format!("{:?} · {}", info.backend, info.name);
        crate::logging::info("boot", &format!("Folira · {renderer}"));
        fonts::request_input_glyphs(ctx, state.locale.resolve().native_name());
        ui_kit::install_scroll_input(ctx);
        fonts::install(ctx, state.look.system_font)?;
        let initial_palette =
            Palette::from_scheme(resolve(state.look.mode)?, state.look.accent, &state.colors);
        theme::apply(ctx, state.look, initial_palette);
        ui_kit::motion::apply_style_timing(ctx, state.look);
        macos::set_window_background(initial_palette.backdrop_bottom);
        let clear_rgba = egui::Rgba::from(initial_palette.backdrop_bottom).to_array();
        theme::sync_treemap_colors(ctx, initial_palette.treemap, &state.colors.treemap);
        let table = commands::table(
            state.locale.resolve(),
            &state.tiles,
            &state.shortcuts,
            false,
        );
        let mut native = Native::new(ctx, state.locale.strings(), &table)?;
        let mut notices = Notices::default();
        if let Some(reason) = recovered_err {
            crate::logging::record_error_detail("preferences", &reason);
            notices.push(
                ctx,
                Message::Error {
                    summary: state.locale.strings().settings_recovered.into(),
                    has_log: true,
                },
            );
        }
        if let Err(e) = native.bind(&state.hotkey, &table, state.locale.strings()) {
            crate::logging::record_error("hotkey", &e);
            notices.push(
                ctx,
                Message::Error {
                    summary: crate::logging::user_message("hotkey", &e, state.locale.strings()),
                    has_log: true,
                },
            );
        }
        let prefs = Preferences::default();
        let (cli_roots, access, files, overlays) =
            init_files_and_access(ctx, &home, &mut state, &mut notices, start_hidden)?;
        let save_at = Some(Instant::now());
        let mut updater = crate::updater::Updater::new(&home);
        if state.general.auto_check_updates {
            updater.check(ctx, crate::updater::Trigger::Automatic);
        }
        let launch_at_login = crate::autostart::is_enabled(&home);
        let mcp = Self::start_mcp(ctx, &home, &files, &mut state, &mut notices);
        Ok(Self {
            state,
            path,
            home,
            cli_roots,
            native,
            prefs,
            notices,
            overlays,
            dialogs: dialogs::DialogQueue::default(),
            owner: None,
            updater,
            access,
            sharing: sharing::Sharing::new(),
            mcp,
            monitor: events::Monitor::default(),
            files,
            search: search::Window::default(),
            advanced: search::Advanced::default(),
            last_probe: Instant::now(),
            probe_on_focus: false,
            save_at,
            launch_at_login,
            launch_mode,
            lifecycle: Lifecycle::Running,
            reopen,
            alignment_error: false,
            ime: navigation::ImeState::Idle,
            nav: navigation::PanelFocus::default(),
            clear_rgba,
            last_input_at: Instant::now(),
        })
    }
    pub(super) fn focus_panel(&mut self, panel: Panel) {
        if self.state.tiles.is_detached(panel) {
            let title = ui_kit::viewport::detached_title(
                panel.describe(self.state.locale.strings()).0,
                crate::NAME,
            );
            macos::focus_named(&title);
            return;
        }
        if !self.state.tiles.is_open(panel)
            && let Some(idx) = self.state.tiles.space_containing(panel)
        {
            self.state.tiles.switch(idx);
        }
        self.state.tiles.open(panel);
    }
    fn open_preferences(&mut self, about: bool) {
        self.launch_at_login = crate::autostart::is_enabled(&self.home);
        let already_open = self.prefs.open;
        if about {
            self.prefs.open_about();
        } else {
            self.prefs.open = true;
        }
        if already_open {
            let title = format!("{} — {}", self.state.locale.strings().prefs, crate::NAME);
            macos::focus_named(&title);
        }
    }
    fn open_fda_guide(&mut self) {
        if self.overlays.permission_guide.open {
            let title = permission_guide::window_title(self.state.locale.strings());
            macos::focus_named(&title);
        } else {
            let reason = self.overlays.permission_guide.reason;
            self.overlays.permission_guide.open_for(
                reason,
                self.state.permissions.mode,
                self.access == Access::LikelyGranted,
            );
        }
    }
    pub(super) fn open_denials_window(&mut self, volume: fs_index::VolumeId) {
        let already_open = self.overlays.denials.open;
        self.overlays.denials.open_for(volume);
        if already_open {
            let title = format!(
                "{} — {}",
                self.state.locale.strings().denied_events,
                crate::NAME
            );
            macos::focus_named(&title);
        }
    }
    pub(super) fn sync_index_target(&mut self) -> Result<()> {
        let target = self
            .state
            .permissions
            .effective_target(&self.cli_roots, self.access);
        let scope = if self.cli_roots.is_empty() {
            self.state.permissions.access_scope(&self.home)
        } else {
            fs_macos::apfs::AccessScope {
                approved: self.cli_roots.clone(),
                include_media_libraries: false,
            }
        };
        self.files.apply_target(target, scope)
    }
    fn access_state(&self) -> crate::panels::AccessState {
        if !self.cli_roots.is_empty() || self.access == Access::LikelyGranted {
            return crate::panels::AccessState::FullDisk;
        }
        if matches!(
            self.files.engine.target(),
            crate::engine::IndexTarget::Paused
        ) {
            if self.overlays.permission_guide.reason == permission_guide::GuideReason::UpdatedReauth
            {
                crate::panels::AccessState::PausedUpdateReauth
            } else {
                crate::panels::AccessState::PausedNeedsSetup
            }
        } else {
            crate::panels::AccessState::ScopedActive(
                self.state.permissions.active_scoped_roots().len(),
            )
        }
    }
    fn refresh_access(&mut self, ctx: &Context, interactive: bool) -> Result<()> {
        let was_granted = self.access == Access::LikelyGranted;
        self.last_probe = Instant::now();
        self.access = permissions::probe(&self.home).inspect_err(|_| self.access_check_failed())?;
        self.access_checked(interactive);
        if self.access == Access::LikelyGranted {
            self.state.permissions.mode = crate::preferences::permissions::PermissionMode::FullDisk;
            self.state.permissions.pending_update_reauth = false;
            if (!was_granted || interactive) && !self.overlays.permission_guide.open {
                self.notices.push(ctx, Message::AccessGranted);
            }
            self.sync_index_target()?;
            if !was_granted && !self.files.model.cards.is_empty() {
                let _ = self
                    .files
                    .command(ctx, Command::Rescan, self.state.locale.strings())?;
            }
        } else {
            if was_granted
                && self.state.permissions.mode
                    == crate::preferences::permissions::PermissionMode::FullDisk
            {
                self.overlays.permission_guide.open_for(
                    permission_guide::GuideReason::FdaRevoked,
                    self.state.permissions.mode,
                    false,
                );
                self.sync_index_target()?;
            }
            if interactive && !self.overlays.permission_guide.open {
                self.notices.push(ctx, Message::AccessDenied);
                self.open_fda_guide();
            }
        }
        Ok(())
    }
    fn status(&self, s: &Strings) -> &'static str {
        match self.access {
            Access::Unknown => s.unknown,
            Access::LikelyGranted => s.granted,
            Access::Denied => s.denied,
        }
    }
    fn error(&mut self, ctx: &Context, e: &anyhow::Error) {
        self.error_with(ctx, "app", e);
    }
    pub(super) fn error_with(&mut self, ctx: &Context, scope: &str, e: &anyhow::Error) {
        let has_log = crate::logging::record_error(scope, e).is_some();
        let summary = crate::logging::user_message(scope, e, self.state.locale.strings());
        self.notices.push(ctx, Message::Error { summary, has_log });
    }
    pub(super) fn reveal_error_log() {
        if let Err(e) = crate::logging::reveal_log() {
            crate::logging::warn("logging", &format!("reveal log failed: {e}"));
        }
    }
    fn focus_search_if_open(&mut self) {
        if self.state.tiles.is_open(Panel::Search) && self.overlays.host.active().is_none() {
            self.files.model.input_focus = crate::browser::InputFocus::Focus;
        }
    }
    fn toggle_summon(&mut self) {
        if macos::summon(crate::NAME) {
            self.focus_search_if_open();
        }
    }
    pub(super) fn apply_exclusions(&mut self, ctx: &Context) {
        let next = self.state.exclusions.resolve(&self.home);
        if next == self.files.engine.exclusions() {
            return;
        }
        match self.files.apply_exclusions(&next) {
            Ok(()) => {
                self.notices.push(ctx, Message::Saved);
                ctx.request_repaint();
            }
            Err(e) => self.error(ctx, &e),
        }
    }
    fn persist(&mut self, ctx: &Context, changed: bool) {
        if let Some(host) = &self.mcp {
            host.publish(&self.files, &self.state.mcp);
        }
        let delay = Duration::from_millis(300);
        if changed {
            self.save_at = Some(Instant::now() + delay);
            ctx.request_repaint();
        }
        if let Some(deadline) = self.save_at {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.save_at = None;
                if let Err(e) = self.state.save(&self.path) {
                    self.error(ctx, &e);
                }
            } else {
                ctx.request_repaint_after(remaining);
            }
        }
    }
    fn appearance(&mut self, ctx: &Context) {
        let dark = match resolve(self.state.look.mode) {
            Ok(dark) => dark,
            Err(e) => {
                self.error(ctx, &e);
                self.state.look.mode = if theme::palette(ctx).dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                };
                theme::palette(ctx).dark
            }
        };
        let l = self.state.look;
        let old = theme::look(ctx);
        let p = Palette::from_scheme(dark, l.accent, &self.state.colors);
        fonts::request_input_glyphs(ctx, self.state.locale.resolve().native_name());
        if (l.system_font != old.system_font || fonts::input_fonts_pending(ctx))
            && let Err(e) = fonts::install(ctx, l.system_font)
        {
            self.state.look.system_font = old.system_font;
            self.error(ctx, &e.into());
        }
        if old != self.state.look || p != theme::palette(ctx) {
            theme::apply(ctx, self.state.look, p);
            ui_kit::motion::apply_style_timing(ctx, self.state.look);
            macos::set_window_background(p.backdrop_bottom);
            self.clear_rgba = egui::Rgba::from(p.backdrop_bottom).to_array();
        }
        theme::sync_treemap_colors(ctx, p.treemap, &self.state.colors.treemap);
    }
}

fn init_files_and_access(
    ctx: &Context,
    home: &std::path::Path,
    state: &mut Settings,
    notices: &mut Notices,
    start_hidden: bool,
) -> Result<(Vec<PathBuf>, Access, files::Files, overlays::Overlays)> {
    let cli_roots = files::Files::parse_cli_roots()?;
    let access = match permissions::probe(home) {
        Ok(a) => a,
        Err(e) => {
            let err = anyhow::Error::from(e);
            crate::logging::record_error("permission", &err);
            notices.push(
                ctx,
                Message::Error {
                    summary: state.locale.strings().err_permission_probe.into(),
                    has_log: true,
                },
            );
            Access::Unknown
        }
    };
    let startup_reason = if cli_roots.is_empty() {
        state
            .permissions
            .resolve_startup(access, crate::updater::CURRENT_VERSION)
    } else {
        crate::preferences::permissions::StartupReason::Ready
    };
    let initial_target = state.permissions.effective_target(&cli_roots, access);
    let initial_scope = if cli_roots.is_empty() {
        state.permissions.access_scope(home)
    } else {
        fs_macos::apfs::AccessScope {
            approved: cli_roots.clone(),
            include_media_libraries: false,
        }
    };
    let mut files = files::Files::new(
        ctx,
        home,
        initial_target,
        initial_scope,
        state.general.search,
    )?;
    files
        .engine
        .timeline
        .set_max_bytes(state.general.event_log_max_bytes())?;
    let resolved_exclusions = state.exclusions.resolve(home);
    files.engine.set_exclusions(&resolved_exclusions);
    macos::observe_system(
        ctx,
        crate::NAME,
        files.engine.presentation_notifier(),
        files.engine.mount_notifier(),
        files.engine.time_change_notifier(),
    );
    let mut overlays = overlays::Overlays::default();
    if cli_roots.is_empty() {
        overlays.permission_guide =
            permission_guide::PermissionGuideState::from_startup(startup_reason);
        let resume = state
            .permissions
            .take_setup_resume(chrono::Utc::now().timestamp());
        if resume
            || std::env::args_os()
                .nth(1)
                .is_some_and(|v| v == reopen::AFTER_ACCESS)
        {
            let granted = access == Access::LikelyGranted;
            overlays.permission_guide.open_for(
                if granted {
                    permission_guide::GuideReason::Normal
                } else {
                    permission_guide::GuideReason::AfterRestart
                },
                state.permissions.mode,
                granted,
            );
        }
        if start_hidden {
            overlays.permission_guide.open = false;
        }
    }
    Ok((cli_roots, access, files, overlays))
}
