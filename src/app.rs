pub(crate) mod events;
mod files;
pub(crate) mod navigation;
mod overlays;
pub(crate) mod sharing;
use crate::{
    commands::{self, Command, Panel},
    i18n::Strings,
    native::Native,
    notifications::{Message, Notices},
    preferences::{Edit, LayoutEdit, Preferences, Settings},
    shell::{self, Action, WorkspaceOp},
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
    tiles::{Intent, LayoutBundle},
};
// A busy writer leaves the last visible paint snapshot on screen until the next frame.
pub(crate) fn frame_read<'a, T>(
    ctx: &Context,
    lock: &'a std::sync::RwLock<T>,
) -> Option<std::sync::RwLockReadGuard<'a, T>> {
    match lock.try_read() {
        Ok(view) => Some(view),
        Err(std::sync::TryLockError::WouldBlock) => {
            if !macos::is_hidden() {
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
impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, start_hidden: bool) -> Result<Self> {
        let ctx = &cc.egui_ctx;
        let home = std::env::home_dir().context("macOS home directory")?;
        let path = home.join("Library/Application Support/Folira/preferences.json");
        let (mut state, recovered_err) = Settings::load_or_recover(&path);
        macos::set_dock_visible(state.general.show_in_dock, crate::APP_ICON_PNG);
        let launch_mode = if start_hidden {
            macos::mark_hidden(true);
            LaunchMode::Background
        } else {
            LaunchMode::Foreground
        };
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
        files.engine.set_exclusions(&state.excluded_paths);
        macos::observe_system(
            ctx,
            files.engine.visibility_notifier(),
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
    fn run(&mut self, ctx: &Context, cmd: Command) -> Result<()> {
        match cmd {
            Command::ToggleHttpServer | Command::ShareFolder => self.share_command(cmd)?,
            Command::EventPause
            | Command::EventFollow
            | Command::EventClear
            | Command::ExportCsv
            | Command::ExportJson
            | Command::Deep => {
                if cmd == Command::Deep && !self.monitor.active() {
                    self.focus_panel(Panel::Events);
                }
                self.monitor.command(
                    ctx,
                    &mut self.files.engine.timeline,
                    cmd,
                    self.state.locale.strings(),
                )?;
            }
            Command::FocusEventFilter
            | Command::FocusSearch
            | Command::DiskBack
            | Command::DiskForward
            | Command::DiskUp
            | Command::JumpTop
            | Command::JumpBottom
            | Command::ExpandSubtree
            | Command::FocusPaneUp
            | Command::FocusPaneDown
            | Command::FocusPaneLeft
            | Command::FocusPaneRight
            | Command::NextPane
            | Command::PrevPane
            | Command::ResizePaneUp
            | Command::ResizePaneDown
            | Command::ResizePaneLeft
            | Command::ResizePaneRight
            | Command::PrevTab
            | Command::NextTab
            | Command::NextWorkspace
            | Command::PrevWorkspace
            | Command::SelectAll
            | Command::ZoomIn
            | Command::ZoomOut
            | Command::ZoomReset => self.run_nav_command(ctx, cmd),
            Command::Rescan
            | Command::OpenItem
            | Command::QuickLook
            | Command::Reveal
            | Command::CopyFiles
            | Command::CopyPaths
            | Command::Trash
            | Command::Analyze => {
                self.files.command(ctx, cmd, self.state.locale.strings())?;
                if cmd == Command::Analyze {
                    self.focus_panel(Panel::Tree);
                }
            }
            Command::Summon => self.toggle_summon(),
            Command::Hide => macos::hide(),
            Command::Quit => {
                self.state.save(&self.path)?;
                self.save_at = None;
                self.lifecycle = Lifecycle::Quitting;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Command::About => self.open_preferences(true),
            Command::CheckUpdates => {
                self.open_preferences(true);
                self.updater.check(ctx);
            }
            Command::Preferences => self.open_preferences(false),
            Command::Theme => {
                self.state.look.mode = if resolve(self.state.look.mode)? {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                };
            }
            Command::Notifications => self.open_overlay(ctx, overlays::Kind::Drawer),
            Command::Clear => self.notices.clear(),
            Command::Workspace(_)
            | Command::NewWorkspace
            | Command::Open(_)
            | Command::Maximize
            | Command::Detach
            | Command::Close
            | Command::DockAll
            | Command::Reset => self.run_tile_command(ctx, cmd),
            Command::Probe => self.refresh_access(ctx, true)?,
            Command::Privacy => {
                permissions::open_settings()?;
                self.probe_on_focus = true;
            }
            Command::PermissionGuide => self.open_fda_guide(),
        }
        ctx.request_repaint();
        Ok(())
    }
    fn run_tile_command(&mut self, ctx: &Context, cmd: Command) {
        match cmd {
            Command::Workspace(i) => {
                if i < self.state.tiles.len() {
                    self.state.tiles.switch(i);
                    self.on_workspace_switched(ctx);
                }
            }
            Command::NewWorkspace => {
                let s = self.state.locale.strings();
                let name = format!("{} {}", s.layout_prefix, self.state.tiles.len() + 1);
                self.state.tiles.add_space(
                    name,
                    Some(ui_kit::tiles::Node::tile(Panel::Search)),
                    Some(Panel::Search),
                );
            }
            Command::Open(p) => self.state.tiles.open(p),
            Command::Maximize | Command::Detach | Command::Close => {
                if let Some(p) = self.state.tiles.focused() {
                    match cmd {
                        Command::Maximize => self.state.tiles.toggle_max(p),
                        Command::Detach => self.state.tiles.detach(p),
                        Command::Close => self.state.tiles.close(p),
                        _ => unreachable!(),
                    }
                }
            }
            Command::DockAll => self.state.tiles.dock_all(),
            Command::Reset => {
                self.state.tiles.reset(commands::defaults());
                self.notices.push(ctx, Message::Reset);
            }
            _ => unreachable!("tile command"),
        }
    }
    fn dispatch(&mut self, ctx: &Context, action: Action) {
        let command = match action {
            Action::Browse(crate::browser::Op::Share(a)) => {
                if let Err(e) = self.sharing.apply(ctx, a, self.state.locale.strings()) {
                    self.error(ctx, &e);
                }
                ctx.request_repaint();
                return;
            }
            Action::Browse(crate::browser::Op::Event(event)) => {
                if let Err(e) = self.event(ctx, event) {
                    self.error(ctx, &e);
                }
                return;
            }
            Action::Browse(crate::browser::Op::Width(i, w)) => {
                self.state.widths[i] = w;
                ctx.request_repaint();
                return;
            }
            Action::Browse(crate::browser::Op::MiddleClickFile(key)) => {
                let cmd = match self.state.general.middle_click_file {
                    crate::preferences::MiddleClickFileAction::QuickLook => Command::QuickLook,
                    crate::preferences::MiddleClickFileAction::Reveal => Command::Reveal,
                };
                self.dispatch(ctx, Action::Browse(crate::browser::Op::Context(key, cmd)));
                return;
            }
            Action::Browse(crate::browser::Op::DragFiles(key)) => {
                let paths = self.files.drag_paths(key);
                if !paths.is_empty() {
                    let _started = ui_kit::macos::drag::begin_files_drag(crate::NAME, &paths);
                }
                return;
            }
            Action::Browse(op) => match self.files.apply(ctx, op, self.state.locale.strings()) {
                Ok(Some(cmd)) => cmd,
                Ok(None) => return,
                Err(e) => {
                    self.error(ctx, &e);
                    return;
                }
            },
            Action::Run(cmd) => cmd,
            Action::FocusPanel(panel) => {
                self.focus_panel(panel);
                ctx.request_repaint();
                return;
            }
            Action::CopyText(text) => {
                ctx.copy_text(text);
                ctx.request_repaint();
                return;
            }
            Action::Workspace(op) => {
                let s = self.state.locale.strings();
                match op {
                    WorkspaceOp::Add => {
                        let name = format!("{} {}", s.layout_prefix, self.state.tiles.len() + 1);
                        self.state.tiles.add_space(
                            name,
                            Some(ui_kit::tiles::Node::tile(Panel::Search)),
                            Some(Panel::Search),
                        );
                    }
                    WorkspaceOp::Duplicate(i) => {
                        let base = commands::workspace_name(&self.state.tiles, i, s);
                        self.state.tiles.duplicate_space(i, format!("{base} 2"));
                    }
                    WorkspaceOp::Delete(i) => {
                        self.state.tiles.remove_space(i);
                    }
                    WorkspaceOp::Rename(i, name) => {
                        self.state.tiles.rename_space(i, &name);
                    }
                }
                ctx.request_repaint();
                return;
            }
            Action::Tile(Intent::Dock(p)) => {
                self.state.tiles.dock(p);
                ctx.request_repaint();
                return;
            }
            Action::Tile(intent) => {
                let (p, cmd) = match intent {
                    Intent::Close(p) => (p, Command::Close),
                    Intent::Detach(p) => (p, Command::Detach),
                    Intent::Maximize(p) => (p, Command::Maximize),
                    Intent::Dock(_) => unreachable!(),
                };
                self.state.tiles.focus(p);
                cmd
            }
        };
        if let Err(e) = self.run(ctx, command) {
            self.error(ctx, &e);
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
    fn edit(&mut self, ctx: &Context, edit: Edit, table: &[commands::Spec]) {
        match edit {
            Edit::Command(cmd) => self.dispatch(ctx, Action::Run(cmd)),
            Edit::Bind(text) => match self.native.bind(&text, table, self.state.locale.strings()) {
                Ok(()) => {
                    self.state.hotkey = text;
                    self.notices.push(ctx, Message::Saved);
                }
                Err(e) => self.error(ctx, &e),
            },
            Edit::Shortcut(cmd, binding) => {
                if let Some(id) = cmd.shortcut_id() {
                    let is_default = table
                        .iter()
                        .find(|spec| spec.command == cmd)
                        .is_some_and(|spec| spec.default_binding == binding);
                    if is_default {
                        self.state.shortcuts.remove(&id);
                    } else {
                        self.state.shortcuts.insert(id, binding);
                    }
                    self.notices.push(ctx, Message::Saved);
                }
            }
            Edit::ResetShortcut(cmd) => {
                if let Some(id) = cmd.shortcut_id() {
                    self.state.shortcuts.remove(&id);
                    self.notices.push(ctx, Message::Saved);
                }
            }
            Edit::ResetAllShortcuts => {
                self.state.shortcuts.clear();
                self.notices.push(ctx, Message::Saved);
            }
            Edit::Layout(op) => self.layout_edit(ctx, op),
            Edit::Color(op) => self.color_edit(ctx, op),
            Edit::CheckUpdates => self.updater.check(ctx),
            Edit::InstallUpdate => {
                let s = self.state.locale.strings();
                self.updater
                    .start_install(ctx, s.update_no_asset, s.update_move_to_apps);
            }
            Edit::CancelUpdate => self.updater.cancel_install(),
            Edit::LaunchAtLogin(enabled) => {
                match crate::autostart::set_enabled(&self.home, enabled) {
                    Ok(()) => {
                        self.launch_at_login = enabled;
                        self.notices.push(ctx, Message::Saved);
                    }
                    Err(e) => self.error(ctx, &e),
                }
            }
            Edit::OpenUrl(url) => {
                if let Err(e) = crate::updater::open_url(&url) {
                    self.error(ctx, &e);
                }
            }
        }
    }

    fn color_edit(&mut self, ctx: &Context, op: crate::preferences::ColorAction) {
        use crate::preferences::ColorAction;
        match op {
            ColorAction::Export => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name("Folira-Colors.json")
                    .add_filter("JSON", &["json"])
                    .save_file()
                {
                    let preset = theme::ColorPresetFile::new(
                        self.state.look.mode,
                        self.state.look.accent,
                        self.state.colors.clone(),
                    );
                    match serde_json::to_vec_pretty(&preset)
                        .map_err(anyhow::Error::from)
                        .and_then(|bytes| std::fs::write(&path, bytes).map_err(anyhow::Error::from))
                    {
                        Ok(()) => self.notices.push(ctx, Message::ColorsExported),
                        Err(e) => self.error(ctx, &e),
                    }
                }
            }
            ColorAction::Import => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("JSON", &["json"])
                    .pick_file()
                {
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(ToOwned::to_owned);
                    let res = std::fs::read(&path)
                        .map_err(anyhow::Error::from)
                        .and_then(|bytes| {
                            serde_json::from_slice::<theme::ColorPresetFile>(&bytes)
                                .map_err(anyhow::Error::from)
                        })
                        .and_then(|preset| {
                            anyhow::ensure!(preset.valid(), "Unsupported color preset version");
                            self.state.look.mode = preset.mode;
                            if preset.colors.is_empty() {
                                self.state.select_builtin_accent(preset.accent);
                            } else {
                                self.state.add_imported_color_preset(
                                    stem,
                                    preset.accent,
                                    preset.colors,
                                );
                            }
                            Ok(())
                        });
                    match res {
                        Ok(()) => self.notices.push(ctx, Message::ColorsImported),
                        Err(e) => self.error(ctx, &e),
                    }
                }
            }
        }
    }
    fn layout_edit(&mut self, ctx: &Context, op: LayoutEdit) {
        let s = self.state.locale.strings();
        match op {
            LayoutEdit::Add => {
                let name = format!("{} {}", s.layout_prefix, self.state.tiles.len() + 1);
                self.state.tiles.add_space(
                    name,
                    Some(ui_kit::tiles::Node::tile(Panel::Search)),
                    Some(Panel::Search),
                );
            }
            LayoutEdit::Switch(i) => {
                if i < self.state.tiles.len() {
                    self.state.tiles.switch(i);
                }
            }
            LayoutEdit::Duplicate(i) => {
                let base = commands::workspace_name(&self.state.tiles, i, s);
                self.state.tiles.duplicate_space(i, format!("{base} 2"));
            }
            LayoutEdit::Delete(i) => {
                self.state.tiles.remove_space(i);
            }
            LayoutEdit::Rename(i, name) => {
                self.state.tiles.rename_space(i, &name);
            }
            LayoutEdit::Move(from, to) => {
                self.state.tiles.move_space(from, to);
            }
            LayoutEdit::Export(indices) => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name("Folira-Layouts.json")
                    .add_filter("JSON", &["json"])
                    .save_file()
                {
                    let bundle = self.state.tiles.export_bundle(&indices);
                    let count = bundle.layouts.len();
                    match serde_json::to_vec_pretty(&bundle)
                        .map_err(anyhow::Error::from)
                        .and_then(|bytes| std::fs::write(&path, bytes).map_err(anyhow::Error::from))
                    {
                        Ok(()) => self.notices.push(ctx, Message::LayoutsExported(count)),
                        Err(e) => self.error(ctx, &e),
                    }
                }
            }
            LayoutEdit::Import { replace } => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("JSON", &["json"])
                    .pick_file()
                {
                    let res = std::fs::read(&path)
                        .map_err(anyhow::Error::from)
                        .and_then(|bytes| {
                            serde_json::from_slice::<LayoutBundle<Panel>>(&bytes)
                                .map_err(anyhow::Error::from)
                        })
                        .and_then(|bundle| {
                            self.state
                                .tiles
                                .import_bundle(bundle, replace)
                                .map_err(|msg| anyhow::anyhow!(msg))
                        });
                    match res {
                        Ok(count) => self.notices.push(ctx, Message::LayoutsImported(count)),
                        Err(e) => self.error(ctx, &e),
                    }
                }
            }
        }
        ctx.request_repaint();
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
        let hidden = macos::is_hidden();
        self.files
            .engine
            .timeline
            .set_ui_listening(!hidden && self.state.tiles.is_open(Panel::Events));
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
        if before.general.show_in_dock != self.state.general.show_in_dock {
            macos::set_dock_visible(self.state.general.show_in_dock, crate::APP_ICON_PNG);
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
impl eframe::App for App {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        static INIT_WINDOW: std::sync::Once = std::sync::Once::new();
        INIT_WINDOW.call_once(|| {
            macos::set_dock_visible(self.state.general.show_in_dock, crate::APP_ICON_PNG);
            if self.launch_mode == LaunchMode::Foreground {
                macos::summon_open(crate::NAME);
            }
        });
        let before = self.state.clone();
        let was_recording = self.prefs.is_recording();
        if ctx.input(|i| i.viewport().close_requested()) && self.lifecycle != Lifecycle::Quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            macos::hide_main(crate::NAME);
        }
        if self.native.take_summoned() {
            self.focus_search_if_open();
        }
        self.update_ime_state(ctx);
        let active = self.monitor.active();
        let selected = self.files.model.selected.primary.is_some();
        self.background(ctx);
        self.handle_mouse_shortcuts(ctx);
        let mut table = commands::table(
            self.state.locale.resolve(),
            &self.state.tiles,
            &self.state.shortcuts,
            self.files.model.selected.primary.is_some(),
        );
        commands::capture_label(
            &mut table,
            self.state.locale.strings(),
            self.monitor.active(),
        );
        self.handle_keyboard_navigation(ctx, &table);
        let mut commands: Vec<_> = if self.prefs.is_recording() {
            for _ in self.native.incoming.try_iter() {}
            Vec::new()
        } else {
            self.native.incoming.try_iter().collect()
        };
        for cmd in commands::pressed(
            ctx,
            &table,
            self.overlays.host.active().is_some()
                || self.confirmation().is_some()
                || self.prefs.is_recording()
                || self.ime.is_composing(),
        ) {
            if !commands.contains(&cmd) {
                commands.push(cmd);
            }
        }
        for cmd in commands {
            if (self.overlays.host.active().is_some() || self.confirmation().is_some())
                && !matches!(
                    cmd,
                    Command::Quit
                        | Command::Hide
                        | Command::Summon
                        | Command::Preferences
                        | Command::Notifications
                )
            {
                continue;
            }
            self.dispatch(ctx, Action::Run(cmd));
        }
        self.appearance(ctx);
        let scan = self.scan_activity();
        self.workspace(ctx, frame, &table);
        self.show_overlays(ctx, scan.as_ref());
        self.show_preferences_window(ctx, &table);
        self.show_fda_guide_window(ctx);
        ui_kit::layers::show_tooltip(ctx);
        self.sync_native(ctx, &before, active, selected, was_recording);
        if selected != self.files.model.selected.primary.is_some() {
            ctx.request_repaint();
        }
        self.persist(ctx, before != self.state);
    }
    fn on_exit(&mut self) {
        if let Err(e) = self.sharing.stop() {
            eprintln!("{e:#}");
        }
        if let Err(e) = self.monitor.shutdown() {
            eprintln!("{e:#}");
        }
        if let Err(e) = self.files.engine.shutdown() {
            eprintln!("{e:#}");
        }
        if self.save_at.is_some()
            && let Err(e) = self.state.save(&self.path)
        {
            eprintln!("{e:#}");
        }
    }
}
