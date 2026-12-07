mod actions;
pub(crate) mod events;
mod files;
mod lifecycle;
pub(crate) mod navigation;
mod overlays;
pub(crate) mod sharing;
use crate::{
    commands::{self, Command, Panel},
    i18n::Strings,
    native::Native,
    notifications::{Message, Notices},
    preferences::{Preferences, Settings},
    shell::{self, Action},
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
// A busy writer leaves the last visible paint snapshot on screen until the next frame.
pub(crate) fn frame_read<'a, T>(
    ctx: &Context,
    lock: &'a std::sync::RwLock<T>,
) -> Option<std::sync::RwLockReadGuard<'a, T>> {
    match lock.try_read() {
        Ok(view) => Some(view),
        Err(std::sync::TryLockError::WouldBlock) => {
            if macos::presentation() != macos::Presentation::Occluded {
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
    native: Native,
    prefs: Preferences,
    notices: Notices,
    overlays: overlays::Overlays,
    updater: crate::updater::Updater,
    access: Access,
    sharing: sharing::Sharing,
    monitor: events::Monitor,
    files: files::Files,
    last_probe: Instant,
    probe_on_focus: bool,
    save_at: Option<Instant>,
    launch_at_login: bool,
    launch_mode: LaunchMode,
    lifecycle: Lifecycle,
    alignment_error: bool,
    ime: navigation::ImeState,
    nav: navigation::PanelFocus,
}
fn resolve(mode: ThemeMode) -> Result<bool> {
    Ok(match mode {
        ThemeMode::System => macos::dark()?,
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
    })
}
fn resolve_data_home() -> Result<PathBuf> {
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
    pub fn new(cc: &eframe::CreationContext<'_>, start_hidden: bool) -> Result<Self> {
        let ctx = &cc.egui_ctx;
        let home = resolve_data_home()?;
        let path = home.join("Library/Application Support/Folira/preferences.json");
        let (mut state, recovered_err) = Settings::load_or_recover(&path);
        state
            .exclusions
            .migrate_legacy(&mut state.excluded_paths, &home);
        let launch_mode = if start_hidden {
            macos::mark_hidden(true);
            LaunchMode::Background
        } else {
            LaunchMode::Foreground
        };
        apply_dock_policy(state.general.dock);
        let info = cc
            .wgpu_render_state
            .as_ref()
            .context("Metal device unavailable")?
            .adapter
            .get_info();
        let renderer = format!("{:?} · {}", info.backend, info.name);
        eprintln!("Folira · {renderer}");
        fonts::install(ctx, state.look.system_font)?;
        theme::apply(
            ctx,
            state.look,
            Palette::from_scheme(resolve(state.look.mode)?, state.look.accent, &state.colors),
        );
        let table = commands::table(
            state.locale.resolve(),
            &state.tiles,
            &state.shortcuts,
            false,
        );
        let mut native = Native::new(ctx, state.locale.strings(), &table)?;
        let mut notices = Notices::default();
        if let Some(reason) = recovered_err {
            eprintln!("Preferences recovery: {reason}");
            notices.push(
                ctx,
                Message::Error(state.locale.strings().settings_recovered.into()),
            );
        }
        if let Err(e) = native.bind(&state.hotkey, &table, state.locale.strings()) {
            notices.push(ctx, Message::Error(format!("{e:#}")));
        }
        let prefs = Preferences::default();
        let mut files = files::Files::new(ctx, &home)?;
        let resolved_exclusions = state.exclusions.resolve(&home);
        files.engine.set_exclusions(&resolved_exclusions);
        macos::observe_system(
            ctx,
            crate::NAME,
            files.engine.presentation_notifier(),
            files.engine.mount_notifier(),
        );
        let access = match permissions::probe(&home) {
            Ok(a) => a,
            Err(e) => {
                notices.push(ctx, Message::Error(e.to_string()));
                Access::Unknown
            }
        };
        let mut overlays = overlays::Overlays::default();
        let mut save_at = None;
        if !start_hidden && access != Access::LikelyGranted && !state.fda_guide_shown {
            overlays.fda_guide_open = true;
            state.fda_guide_shown = true;
            save_at = Some(Instant::now());
        }
        let mut updater = crate::updater::Updater::default();
        if state.general.auto_check_updates {
            updater.check(ctx);
        }
        let launch_at_login = crate::autostart::is_enabled(&home);
        Ok(Self {
            state,
            path,
            home,
            native,
            prefs,
            notices,
            overlays,
            updater,
            access,
            sharing: sharing::Sharing::new(),
            monitor: events::Monitor::default(),
            files,
            last_probe: Instant::now(),
            probe_on_focus: false,
            save_at,
            launch_at_login,
            launch_mode,
            lifecycle: Lifecycle::Running,
            alignment_error: false,
            ime: navigation::ImeState::Idle,
            nav: navigation::PanelFocus::default(),
        })
    }
    pub(super) fn focus_panel(&mut self, panel: Panel) {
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
        if self.overlays.fda_guide_open {
            let title = format!(
                "{} — {}",
                self.state.locale.strings().fda_guide_title,
                crate::NAME
            );
            macos::focus_named(&title);
        } else {
            self.overlays.fda_guide_open = true;
        }
    }
    fn refresh_access(&mut self, ctx: &Context, interactive: bool) -> Result<()> {
        let was_granted = self.access == Access::LikelyGranted;
        self.access = permissions::probe(&self.home)?;
        if self.access == Access::LikelyGranted {
            if !was_granted || interactive {
                self.notices.push(ctx, Message::AccessGranted);
            }
            if !was_granted && !self.files.model.cards.is_empty() {
                self.files
                    .command(ctx, Command::Rescan, self.state.locale.strings())?;
            }
        } else if interactive {
            self.notices.push(ctx, Message::AccessDenied);
            self.open_fda_guide();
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
        eprintln!("{e:#}");
        self.notices.push(ctx, Message::Error(format!("{e:#}")));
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
        if l.system_font != old.system_font
            && let Err(e) = fonts::install(ctx, l.system_font)
        {
            self.state.look.system_font = old.system_font;
            self.error(ctx, &e.into());
        }
        if old != self.state.look || p != theme::palette(ctx) {
            theme::apply(ctx, self.state.look, p);
        }
    }
}
impl App {
    fn event(&mut self, ctx: &Context, action: events::Action) -> Result<()> {
        if let events::Action::Run(cmd) = action {
            return self.run(ctx, cmd);
        }
        if let Some(path) =
            self.monitor
                .apply(ctx, &self.home, &self.files.engine.timeline, action)?
        {
            let text = path.to_str().context("Search requires a UTF-8 path")?;
            self.files.model.filter.text = format!("path:\"{}\"", text.replace('"', "\\\""));
            self.files.model.filter.options = fs_query::parser::Options::default();
            self.files.query()?;
            self.run(ctx, Command::FocusSearch)?;
        }
        Ok(())
    }
    fn background(&mut self, ctx: &Context) {
        let hidden = macos::presentation() == macos::Presentation::Occluded;
        let windows = macos::presented_windows();
        let root = windows.iter().any(|name| name == crate::NAME);
        let presented = |panel: Panel| {
            if !self.state.tiles.is_presented(panel) {
                return false;
            }
            if self.state.tiles.is_detached(panel) {
                let (title, _) = panel.describe(self.state.locale.strings());
                windows.contains(&ui_kit::viewport::detached_title(title, crate::NAME))
            } else {
                root
            }
        };
        let disk = presented(Panel::Tree) || presented(Panel::Map) || presented(Panel::Extensions);
        let events = presented(Panel::Events);
        if let Err(e) =
            self.files
                .engine
                .panels(presented(Panel::Search), disk, presented(Panel::Volumes))
        {
            self.error(ctx, &e);
        }
        self.files
            .engine
            .timeline
            .set_ui_listening(!hidden && events);
        match self.updater.poll() {
            Some(crate::updater::UpdateEvent::Available(info)) => {
                self.notices.push(
                    ctx,
                    Message::UpdateAvailable {
                        version: info.version,
                    },
                );
            }
            Some(crate::updater::UpdateEvent::ReadyToRelaunch) => {
                if let Err(e) = self.state.save(&self.path) {
                    eprintln!("{e:#}");
                }
                self.save_at = None;
                self.lifecycle = Lifecycle::Quitting;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            _ => {}
        }
        let share_visible = !hidden
            && (self.state.tiles.is_open(Panel::Server)
                || self.state.tiles.is_open(Panel::Transfers));
        if let Err(e) = self.sharing.poll(ctx, share_visible) {
            self.error(ctx, &e);
        }
        match self.monitor.tick(ctx, &mut self.files.engine.timeline) {
            Ok(Some(n)) => self.notices.push(ctx, Message::Exported(n)),
            Ok(None) => (),
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::Interrupted) =>
            {
                self.notices.push(ctx, Message::Cancelled);
            }
            Err(e) => self.error(ctx, &e),
        }
        match self
            .files
            .tick(ctx, self.state.general.auto_select_first_result)
        {
            Ok(errors) => {
                for error in errors {
                    self.notices.push(ctx, Message::Error(error));
                }
            }
            Err(e) => self.error(ctx, &e),
        }
        let scan = self.scan_activity();
        if self.notices.track_scan(scan.as_ref())
            && let Ok(catalog) = self.files.engine.catalog.try_read()
        {
            let total: usize = catalog.volumes.values().map(|v| v.index().count()).sum();
            if total > 0 {
                self.notices.push(ctx, Message::Indexed(total));
            }
        }
        if !hidden
            && ((self.probe_on_focus && ctx.input(|i| i.focused))
                || (self.access != Access::LikelyGranted
                    && self.last_probe.elapsed() >= Duration::from_secs(30)))
        {
            self.last_probe = Instant::now();
            self.probe_on_focus = false;
            if let Err(e) = self.refresh_access(ctx, false) {
                self.error(ctx, &e);
            }
        }
    }
}
impl App {
    fn scan_activity(&self) -> Option<crate::notifications::ScanActivity> {
        let mut active = None;
        let mut total = 0usize;
        for card in self.files.model.cards.values() {
            if let Some(progress) = &card.progress {
                if active.is_none() {
                    let path = card.mount.path.display().to_string();
                    active = Some(
                        card.mount
                            .path
                            .file_name()
                            .map_or(path, |n| n.to_string_lossy().into_owned()),
                    );
                }
                total += progress
                    .files_scanned
                    .load(std::sync::atomic::Ordering::Relaxed) as usize;
            }
        }
        active.map(|volume| crate::notifications::ScanActivity {
            volume,
            scanned: total,
        })
    }
    fn workspace(&mut self, ctx: &Context, frame: &eframe::Frame, table: &[commands::Spec]) {
        let l = self.state.look;
        let inset = match macos::align(frame, l.margin + theme::BAR / 2., l.margin + theme::PAD) {
            Ok(n) => {
                self.alignment_error = false;
                n
            }
            Err(e) => {
                if !self.alignment_error {
                    self.error(ctx, &e.into());
                    self.alignment_error = true;
                }
                theme::MIN_TILE
            }
        };
        let s = self.state.locale.strings();
        let catalog = self.files.engine.catalog.clone();
        let read = frame_read(ctx, &catalog);
        let timeline = &self.files.engine.timeline;
        let history = frame_read(ctx, &timeline.store);
        let view = shell::View {
            s,
            table,
            panels: crate::panels::View {
                sharing: &self.sharing,
                events: crate::panels::events::View {
                    monitor: &self.monitor,
                    store: history.as_deref(),
                    drops: timeline.journal.dropped() + timeline.deep.dropped(),
                    exporting: timeline.exporting(),
                    strings: s,
                    focused: self.nav.active_panel == Some(Panel::Events),
                },
                model: &self.files.model,
                widths: self.state.widths,
                catalog: read.as_deref(),
                strings: s,
                table,
                fda: self.access == Access::LikelyGranted,
                focus: self.nav,
                drag_behavior: self.state.general.drag_behavior,
            },
            unread: self.notices.unread() || self.scan_activity().is_some(),
            workspace: self.state.tiles.current(),
            modal_open: self.overlays.host.active().is_some() || self.confirmation().is_some(),
            split_path_bar: self.state.split_path_bar,
        };
        let actions = view.draw(ctx, inset, &mut self.state);
        drop(read);
        drop(history);
        let mut hover = None;
        for action in actions {
            if let Action::Browse(crate::browser::Op::Hover(key)) = action {
                hover = key;
            } else {
                self.dispatch(ctx, action);
            }
        }
        if self.files.model.hover != hover {
            self.files.model.hover = hover;
            ctx.request_repaint();
        }
    }
    fn sync_native(
        &mut self,
        ctx: &Context,
        before: &Settings,
        active: bool,
        selected: bool,
        was_recording: bool,
    ) {
        if before.general.dock != self.state.general.dock {
            apply_dock_policy(self.state.general.dock);
        }
        let workspaces_changed = before.tiles.len() != self.state.tiles.len()
            || (0..self.state.tiles.len())
                .any(|i| before.tiles.space_name(i) != self.state.tiles.space_name(i));
        let recording_changed = was_recording != self.prefs.is_recording();
        let menu_needs_sync = active != self.monitor.active()
            || selected != self.files.model.selected.primary.is_some()
            || before.locale != self.state.locale
            || before.shortcuts != self.state.shortcuts
            || workspaces_changed
            || before.tiles.has_windows() != self.state.tiles.has_windows()
            || before.tiles.maximized() != self.state.tiles.maximized()
            || before.tiles.focused().is_some() != self.state.tiles.focused().is_some();
        if !menu_needs_sync && !recording_changed {
            return;
        }
        let mut updated = commands::table(
            self.state.locale.resolve(),
            &self.state.tiles,
            &self.state.shortcuts,
            self.files.model.selected.primary.is_some(),
        );
        commands::capture_label(
            &mut updated,
            self.state.locale.strings(),
            self.monitor.active(),
        );
        if recording_changed
            && let Err(e) = self
                .native
                .set_shortcuts_suspended(self.prefs.is_recording(), &updated)
        {
            self.error(ctx, &e);
        }
        if menu_needs_sync {
            self.native.indicate_capture(self.monitor.active());
            if let Err(e) = self.native.sync(self.state.locale.strings(), &updated) {
                self.error(ctx, &e);
            }
        }
    }
}
