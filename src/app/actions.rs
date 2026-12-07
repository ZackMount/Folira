use super::{App, Lifecycle, Panel, overlays, resolve};
use crate::{
    commands::{self, Command},
    notifications::Message,
    preferences::{Edit, LayoutEdit},
    shell::{Action, WorkspaceOp},
};
use anyhow::Result;
use egui::{Context, ViewportCommand};
use fs_macos::permissions;
use ui_kit::{
    macos,
    theme::{self, ThemeMode},
    tiles::{Intent, LayoutBundle},
};

impl App {
    pub(super) fn run(&mut self, ctx: &Context, cmd: Command) -> Result<()> {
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
            Command::Hide => self.hide_key_window(ctx),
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
    fn hide_key_window(&mut self, ctx: &Context) {
        let s = self.state.locale.strings();
        let prefs_title = format!("{} — {}", s.prefs, crate::NAME);
        if self.prefs.open && macos::is_key_window(&prefs_title) {
            self.prefs.open = false;
            self.prefs.stop_recording();
            self.apply_exclusions(ctx);
            return;
        }
        let fda_title = format!("{} — {}", s.fda_guide_title, crate::NAME);
        if self.overlays.fda_guide_open && macos::is_key_window(&fda_title) {
            self.overlays.fda_guide_open = false;
            return;
        }
        macos::hide();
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
    fn dispatch_workspace(&mut self, op: WorkspaceOp) {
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
    }
    pub(super) fn dispatch(&mut self, ctx: &Context, action: Action) {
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
            Action::Browse(op) => {
                if matches!(op, crate::browser::Op::SelectTree(..)) {
                    self.nav.tree = super::navigation::TreeFocus::List;
                }
                match self.files.apply(ctx, op, self.state.locale.strings()) {
                    Ok(Some(cmd)) => cmd,
                    Ok(None) => return,
                    Err(e) => {
                        self.error(ctx, &e);
                        return;
                    }
                }
            }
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
                self.dispatch_workspace(op);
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
    pub(super) fn edit(&mut self, ctx: &Context, edit: Edit, table: &[commands::Spec]) {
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
            Edit::PickExclusionFolder => {
                if let Some(dir) = rfd::FileDialog::new().pick_folder()
                    && let Some(raw) = dir.to_str()
                {
                    self.state.exclusions.append_path(raw, &self.home);
                    ctx.request_repaint();
                }
            }
            Edit::ApplyExclusions => self.apply_exclusions(ctx),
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
