use super::{App, Lifecycle, Panel, overlays, resolve};
use crate::{
    commands::{self, Command},
    notifications::Message,
    preferences::{Edit, LayoutEdit},
    shell::{Action, WorkspaceOp},
};
use anyhow::Result;
use egui::{Context, ViewportCommand};
use ui_kit::{macos, theme::ThemeMode, tiles::Intent};

impl App {
    pub(super) fn run(&mut self, ctx: &Context, cmd: Command) -> Result<()> {
        match cmd {
            Command::SearchTool(tool) => self.search_tool(ctx, tool),
            Command::ToggleHttpServer | Command::ShareFolder => self.share_command(ctx, cmd)?,
            Command::ExportCsv | Command::ExportJson => {
                anyhow::ensure!(
                    self.monitor.invalid.is_none(),
                    "{}",
                    self.state.locale.strings().filter_error
                );
                let format = if cmd == Command::ExportCsv {
                    fs_events::Format::Csv
                } else {
                    fs_events::Format::Json
                };
                self.export_events_dialog(ctx, format);
            }
            Command::EventPause | Command::EventFollow | Command::EventClear | Command::Deep => {
                if cmd == Command::Deep && !self.monitor.active() {
                    self.focus_panel(Panel::Events);
                }
                self.monitor
                    .command(ctx, &mut self.files.engine.timeline, cmd)?;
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
            | Command::ZoomReset
            | Command::MapZoomIn
            | Command::MapZoomOut
            | Command::MapZoomReset
            | Command::MapPanUp
            | Command::MapPanDown
            | Command::MapPanLeft
            | Command::MapPanRight => self.run_nav_command(ctx, cmd),
            Command::PasteFiles
            | Command::Rescan
            | Command::OpenItem
            | Command::QuickLook
            | Command::Reveal
            | Command::CopyFiles
            | Command::CutFiles
            | Command::CopyPaths
            | Command::Exclude
            | Command::RestoreFromTrash
            | Command::Trash
            | Command::Analyze => self.run_file_command(ctx, cmd)?,
            Command::Workspace(_)
            | Command::NewWorkspace
            | Command::Open(_)
            | Command::Maximize
            | Command::Detach
            | Command::Close
            | Command::DockAll
            | Command::Reset => self.run_tile_command(ctx, cmd),
            Command::Summon
            | Command::Hide
            | Command::Quit
            | Command::About
            | Command::CheckUpdates
            | Command::Preferences
            | Command::Theme
            | Command::Notifications
            | Command::Clear
            | Command::Probe
            | Command::Privacy
            | Command::PermissionGuide => self.run_app_command(ctx, cmd)?,
        }
        ctx.request_repaint();
        Ok(())
    }
    pub(super) fn quit(&mut self, ctx: &Context, reopen: bool) -> Result<()> {
        self.state.save(&self.path)?;
        if reopen {
            self.reopen.request(&self.cli_roots)?;
        }
        self.save_at = None;
        self.lifecycle = Lifecycle::Quitting;
        ctx.send_viewport_cmd(ViewportCommand::Close);
        Ok(())
    }
    fn run_app_command(&mut self, ctx: &Context, cmd: Command) -> Result<()> {
        match cmd {
            Command::Summon => self.toggle_summon(),
            Command::Hide => self.hide_key_window(ctx),
            Command::Quit => self.quit(ctx, false)?,
            Command::About => self.open_preferences(true),
            Command::CheckUpdates => {
                self.open_preferences(true);
                self.updater.check(ctx, crate::updater::Trigger::Manual);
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
            Command::Probe => self.refresh_access(ctx, true)?,
            Command::Privacy => self.start_disk_guide(ctx)?,
            Command::PermissionGuide => self.open_fda_guide(),
            _ => unreachable!("app command"),
        }
        Ok(())
    }
    fn run_file_command(&mut self, ctx: &Context, cmd: Command) -> Result<()> {
        if cmd == Command::PasteFiles {
            return self.start_paste_files(ctx);
        }
        if cmd == Command::Exclude {
            return self.exclude_selected(ctx);
        }
        if let Some(notice) = self.files.command(ctx, cmd, self.state.locale.strings())? {
            self.notices.push(ctx, notice);
        }
        if cmd == Command::Analyze {
            self.focus_panel(Panel::Tree);
        }
        Ok(())
    }
    fn exclude_selected(&mut self, ctx: &Context) -> Result<()> {
        let s = self.state.locale.strings();
        let paths = self.files.selected_exclude_paths(s)?;
        let count = paths.len();
        self.state.exclusions.enabled = true;
        for path in &paths {
            self.state
                .exclusions
                .append_path(&path.to_string_lossy(), &self.home);
        }
        self.files.model.selected.clear();
        self.apply_exclusions(ctx);
        self.notices.push(ctx, Message::Excluded(count));
        Ok(())
    }
    fn hide_key_window(&mut self, ctx: &Context) {
        let s = self.state.locale.strings();
        if (self.advanced.open
            || ui_kit::viewport::is_auxiliary_closing(ctx, super::search::ADVANCED_ID))
            && macos::is_key_window(&super::search::Advanced::title(s))
        {
            self.advanced.open = false;
            return;
        }
        if (self.search.open
            || ui_kit::viewport::is_auxiliary_closing(ctx, super::search::LIBRARY_ID))
            && macos::is_key_window(&super::search::Window::title(s))
        {
            self.search.open = false;
            return;
        }
        let prefs_title = format!("{} — {}", s.prefs, crate::NAME);
        if self.prefs.open && macos::is_key_window(&prefs_title) {
            self.prefs.open = false;
            self.prefs.mcp.leave();
            self.prefs.stop_recording();
            self.apply_exclusions(ctx);
            return;
        }
        if self.overlays.permission_guide.open
            && macos::is_key_window(&super::permission_guide::window_title(s))
        {
            self.overlays.permission_guide.open = false;
            return;
        }
        let denials_title = format!("{} — {}", s.denied_events, crate::NAME);
        if self.overlays.denials.open && macos::is_key_window(&denials_title) {
            self.overlays.denials.open = false;
            return;
        }
        macos::quicklook::close();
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
    fn dispatch_browse(&mut self, ctx: &Context, op: crate::browser::Op) -> Option<Command> {
        match op {
            crate::browser::Op::Search(action) => self.search_action(ctx, *action),
            crate::browser::Op::Share(super::sharing::Action::Pick) => {
                if self.sharing.server.is_some() {
                    let msg = anyhow::anyhow!(self.state.locale.strings().stop_first);
                    self.error_with(ctx, "share", &msg);
                } else {
                    self.pick_share_folder_dialog(ctx);
                }
                ctx.request_repaint();
            }
            crate::browser::Op::Share(a) => {
                if let Err(e) = self.sharing.apply(ctx, a, self.state.locale.strings()) {
                    self.error_with(ctx, "share", &e);
                }
                ctx.request_repaint();
            }
            crate::browser::Op::Event(event) => {
                if let Err(e) = self.event(ctx, event) {
                    self.error_with(ctx, "events", &e);
                }
            }
            crate::browser::Op::Width(i, w) => {
                self.state.widths[i] = w;
                ctx.request_repaint();
            }
            crate::browser::Op::CreatedWidth(w) => {
                self.state.created_width = w;
                ctx.request_repaint();
            }
            crate::browser::Op::ToggleCreatedColumn(show) => {
                self.state.general.search.columns.show_created_column = show;
                if !show
                    && matches!(
                        self.files.model.filter.state.sort,
                        fs_query::SearchSort::Column(fs_index::sort::SortColumn::Created, _)
                    )
                {
                    if let Err(e) = self.files.apply(
                        ctx,
                        crate::browser::Op::Sort(fs_index::sort::SortColumn::AllocSize),
                        self.state.locale.strings(),
                    ) {
                        self.error(ctx, &e);
                    }
                    self.sync_saved_search_sort();
                }
                ctx.request_repaint();
            }
            crate::browser::Op::TreeNameWidth(w) => {
                self.state.tree_name_width = w;
                ctx.request_repaint();
            }
            crate::browser::Op::MiddleClickFile(key) => {
                let cmd = match self.state.general.middle_click_file {
                    crate::preferences::MiddleClickFileAction::QuickLook => Command::QuickLook,
                    crate::preferences::MiddleClickFileAction::Reveal => Command::Reveal,
                };
                self.dispatch(ctx, Action::Browse(crate::browser::Op::Context(key, cmd)));
            }
            crate::browser::Op::InspectDenials(volume) => {
                self.open_denials_window(volume);
                ctx.request_repaint();
            }
            crate::browser::Op::DragFiles(key) => {
                let paths = self.files.drag_paths(key);
                if !paths.is_empty() {
                    let _started = ui_kit::macos::drag::begin_files_drag(
                        crate::NAME,
                        &paths,
                        self.state.general.drag_transfer,
                    );
                }
            }
            op => {
                let persist_sort = matches!(
                    op,
                    crate::browser::Op::Sort(_)
                        | crate::browser::Op::SortRelevance
                        | crate::browser::Op::JumpFolder(..)
                );
                if matches!(op, crate::browser::Op::SelectTree(..)) {
                    self.nav.tree = super::navigation::TreeFocus::List;
                }
                match self.files.apply(ctx, op, self.state.locale.strings()) {
                    Ok(cmd) => {
                        if persist_sort {
                            self.sync_saved_search_sort();
                        }
                        return cmd;
                    }
                    Err(e) => self.error(ctx, &e),
                }
            }
        }
        None
    }
    pub(super) fn sync_saved_search_sort(&mut self) {
        self.state.general.search.search_sort = self.files.model.filter.state.sort.into();
        let (col, ord) = self.files.last_column_sort();
        self.state.general.search.last_column_sort = (col.into(), ord.into());
    }
    pub(super) fn dispatch(&mut self, ctx: &Context, action: Action) {
        let command = match action {
            Action::Browse(op) => {
                let Some(cmd) = self.dispatch_browse(ctx, op) else {
                    return;
                };
                cmd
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
            let scope = match command {
                Command::QuickLook => "quicklook",
                Command::PasteFiles => "paste",
                Command::ToggleHttpServer | Command::ShareFolder => "share",
                Command::Probe | Command::Privacy => "permission",
                Command::ExportCsv | Command::ExportJson | Command::Deep => "events",
                _ => "app",
            };
            self.error_with(ctx, scope, &e);
        }
    }
    pub(super) fn edit(&mut self, ctx: &Context, edit: Edit, table: &[commands::Spec]) {
        match edit {
            Edit::Mcp(action) => self.edit_mcp(ctx, action),
            Edit::RememberSearches(enabled) => {
                let limit = self.files.searches.data().history_settings().1;
                self.edit_search(ctx, crate::unified::Edit::History { enabled, limit });
            }
            Edit::Command(cmd) => self.dispatch(ctx, Action::Run(cmd)),
            Edit::Bind(text) => match self.native.bind(&text, table, self.state.locale.strings()) {
                Ok(()) => {
                    self.state.hotkey = text;
                    self.notices.push(ctx, Message::Saved);
                }
                Err(e) => self.error_with(ctx, "hotkey", &e),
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
            Edit::PickExclusionFolder => self.pick_exclusion_folder(ctx),
            Edit::ApplyExclusions => self.apply_exclusions(ctx),
            Edit::CheckUpdates => self.updater.check(ctx, crate::updater::Trigger::Manual),
            Edit::InstallUpdate => {
                self.updater.start_install(ctx);
            }
            Edit::CancelUpdate => self.updater.cancel_install(),
            Edit::LaunchAtLogin(enabled) => {
                match crate::autostart::set_enabled(&self.home, enabled) {
                    Ok(()) => {
                        self.launch_at_login = enabled;
                        self.notices.push(ctx, Message::Saved);
                    }
                    Err(e) => self.error_with(ctx, "autostart", &e),
                }
            }
            Edit::OpenUrl(url) => {
                if let Err(e) = crate::updater::open_url(&url) {
                    self.error_with(ctx, "updater", &e);
                }
            }
            Edit::RevealLog => Self::reveal_error_log(),
        }
    }

    fn color_edit(&mut self, ctx: &Context, op: crate::preferences::ColorAction) {
        use crate::preferences::ColorAction;
        match op {
            ColorAction::Export => self.export_colors_dialog(ctx),
            ColorAction::Import => self.import_colors_dialog(ctx),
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
            LayoutEdit::Export(indices) => self.export_layouts_dialog(ctx, indices),
            LayoutEdit::Import { replace } => self.import_layouts_dialog(ctx, replace),
        }
        ctx.request_repaint();
    }
}
