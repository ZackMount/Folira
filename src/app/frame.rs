use super::{App, Lifecycle, apply_dock_policy, events, frame_read};
use crate::{
    commands::{self, Command, Panel},
    notifications::Message,
    preferences::Settings,
    shell::{self, Action},
};
use anyhow::{Context as _, Result};
use egui::{Context, ViewportCommand};
use fs_macos::permissions::Access;
use std::time::{Duration, Instant};
use ui_kit::{macos, theme};

impl App {
    pub(super) fn event(&mut self, ctx: &Context, action: events::Action) -> Result<()> {
        if let events::Action::Run(cmd) = action {
            return self.run(ctx, cmd);
        }
        if let Some(path) =
            self.monitor
                .apply(ctx, &self.home, &self.files.engine.timeline, action)?
        {
            let text = path
                .to_str()
                .context(self.state.locale.strings().err_invalid_path)?;
            self.files
                .model
                .filter
                .state
                .set_scope(crate::unified::Scope::Global);
            self.files.model.filter.state.filter = None;
            self.files.model.filter.state.advanced.clear();
            self.files.model.filter.state.text = format!("path:\"{}\"", text.replace('"', "\\\""));
            self.files.model.filter.state.options = fs_query::parser::Options {
                fuzzy: self.state.general.search.matching.pinyin_fuzzy_search,
                typo: if self.state.general.search.matching.typo_tolerance {
                    fs_query::parser::TypoMode::Edit1
                } else {
                    fs_query::parser::TypoMode::Off
                },
                ..fs_query::parser::Options::default()
            };
            self.files.query()?;
            self.run(ctx, Command::FocusSearch)?;
        }
        Ok(())
    }

    pub(super) fn background(&mut self, ctx: &Context) {
        let presentation = macos::presentation();
        let hidden = presentation == macos::Presentation::Occluded;
        let active_app = presentation == macos::Presentation::Active;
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
        let demand =
            super::search::Demand::new(&self.files.model, &self.search, &presented, hidden);
        let events = presented(Panel::Events);
        let inspector = active_app && presented(Panel::Inspector);
        if let Err(e) = self.files.engine.panels(
            demand.search(),
            demand.disk() || self.inspection.preparing(),
            presented(Panel::Volumes),
        ) {
            self.error(ctx, &e);
        }
        self.files
            .engine
            .timeline
            .set_ui_listening(active_app && events);
        // MCP can wake a hidden app. Defer the one startup check until
        // there's a visible window in which to present the result.
        if root
            && self.state.general.auto_check_updates
            && matches!(self.updater.status(), crate::updater::UpdateStatus::Idle)
        {
            self.updater.check(ctx, crate::updater::Trigger::Automatic);
        }
        self.poll_updater(ctx);
        self.poll_dialogs(ctx);
        self.poll_owner(ctx);
        let share_visible = active_app
            && (self.state.tiles.is_open(Panel::Server)
                || self.state.tiles.is_open(Panel::Transfers));
        match self.sharing.poll(ctx, share_visible) {
            Ok(true) => self.notices.push(ctx, Message::ShareExpired),
            Ok(false) => (),
            Err(e) => self.error(ctx, &e),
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
        self.poll_permission_guide(ctx);
        match self.files.tick(
            ctx,
            self.state.general.search.auto_select_first_result,
            self.state.locale.strings(),
        ) {
            Ok(messages) => {
                for message in messages {
                    self.notices.push(ctx, message);
                }
            }
            Err(e) => self.error_with(ctx, "engine", &e),
        }
        self.poll_inspection(ctx, inspector, hidden);
        self.poll_search(ctx, demand);
        let scan = self.scan_activity();
        if self.notices.track_scan(scan.as_ref())
            && let Ok(catalog) = self.files.engine.catalog.try_read()
        {
            let total: usize = catalog.volumes.values().map(|v| v.index().count()).sum();
            if total > 0 {
                self.notices.push(ctx, Message::Indexed(total));
            }
        }
        self.poll_access(ctx, hidden);
        self.poll_mcp(ctx);
    }

    fn poll_updater(&mut self, ctx: &Context) {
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
                if self.access == Access::LikelyGranted
                    || self.state.permissions.mode
                        == crate::preferences::permissions::PermissionMode::FullDisk
                {
                    self.state.permissions.pending_update_reauth = true;
                }
                if let Err(e) = self.state.save(&self.path) {
                    crate::logging::record_error("save_on_relaunch", &e);
                }
                self.save_at = None;
                self.lifecycle = Lifecycle::Quitting;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            _ => {}
        }
    }

    fn poll_access(&mut self, ctx: &Context, hidden: bool) {
        let active_app = macos::presentation() == macos::Presentation::Active;
        let now = Instant::now();
        let (returned, watching) = self
            .overlays
            .permission_guide
            .probe_schedule(active_app, now);
        if hidden {
            return;
        }
        let elapsed = now.duration_since(self.last_probe);
        let interval = Duration::from_secs(if watching { 2 } else { 30 });
        if returned
            || (self.probe_on_focus && active_app)
            || ((active_app || watching)
                && self.access != Access::LikelyGranted
                && elapsed >= interval)
        {
            self.probe_on_focus = false;
            if let Err(e) = self.refresh_access(ctx, false) {
                self.error_with(ctx, "permission", &e);
            }
        }
        // The root may be idle while System Settings owns the keyboard.
        if watching && self.access != Access::LikelyGranted {
            ctx.request_repaint_after(interval.saturating_sub(self.last_probe.elapsed()));
        }
    }

    pub(super) fn scan_activity(&self) -> Option<crate::notifications::ScanActivity> {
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

    pub(super) fn workspace(
        &mut self,
        ctx: &Context,
        frame: &eframe::Frame,
        table: &[commands::Spec],
    ) {
        let l = self.state.look;
        let inset = match macos::align(frame, l.margin + l.bar_height() / 2., l.margin + theme::PAD)
        {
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
        let can_paste_files = (ctx.input(|i| i.pointer.secondary_clicked())
            || egui::Popup::is_any_open(ctx))
            && macos::pasteboard::has_files();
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
                created_width: self.state.created_width,
                show_created_column: self.state.general.search.columns.show_created_column,
                tree_name_width: self.state.tree_name_width,
                catalog: read.as_deref(),
                strings: s,
                table,
                access: self.access_state(),
                focus: self.nav,
                drag: self.state.general.drag_config(),
                library: Some(self.files.searches.data()),
                can_paste_files,
            },
            unread: self.notices.unread() || self.scan_activity().is_some(),
            workspace: self.state.tiles.current(),
            modal_open: self.overlays.host.active().is_some() || self.confirmation().is_some(),
            split_path_bar: self.state.split_path_bar,
        };
        let actions = view.draw(ctx, inset, &mut self.state);
        drop(history);
        let mut remaining = Vec::with_capacity(actions.len());
        let mut live_errors = Vec::new();
        let mut used_results = false;
        let mut hover = None;
        for action in actions {
            match action {
                Action::Browse(crate::browser::Op::Hover(key)) => hover = key,
                Action::Browse(op) if read.is_some() && op.is_live_selection() => {
                    used_results |= matches!(
                        op,
                        crate::browser::Op::Select(_, Some(_), ..)
                            | crate::browser::Op::SelectSearchRange { .. }
                    );
                    if let Some(c) = read.as_deref()
                        && let Err(e) = self.files.apply_live_selection(ctx, c, op, s)
                    {
                        live_errors.push(e);
                    }
                }
                other => remaining.push(other),
            }
        }
        drop(read);
        if used_results {
            self.commit_search_history(ctx);
        }
        for err in live_errors {
            self.error(ctx, &err);
        }
        for action in remaining {
            self.dispatch(ctx, action);
        }
        if self.files.model.hover != hover {
            self.files.model.hover = hover;
            ctx.request_repaint();
        }
    }

    pub(super) fn sync_native(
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
        if before.general.search.hide_folders_in_search
            != self.state.general.search.hide_folders_in_search
            && let Err(e) = self
                .files
                .set_hide_folders_default(self.state.general.search.hide_folders_in_search)
        {
            self.error(ctx, &e);
        }
        if before.general.search.matching.pinyin_fuzzy_search
            != self.state.general.search.matching.pinyin_fuzzy_search
            && let Err(e) = self
                .files
                .set_fuzzy_default(self.state.general.search.matching.pinyin_fuzzy_search)
        {
            self.error(ctx, &e);
        }
        if before.general.search.matching.typo_tolerance
            != self.state.general.search.matching.typo_tolerance
            && let Err(e) = self
                .files
                .set_typo_default(self.state.general.search.matching.typo_tolerance)
        {
            self.error(ctx, &e);
        }
        if before.general.event_log_max_mb != self.state.general.event_log_max_mb
            && let Err(e) = self
                .files
                .engine
                .timeline
                .set_max_bytes(self.state.general.event_log_max_bytes())
        {
            self.error(ctx, &e);
        }
        let workspaces_changed = before.tiles.len() != self.state.tiles.len()
            || (0..self.state.tiles.len()).any(|i| {
                before.tiles.space_name(i) != self.state.tiles.space_name(i)
                    || before.tiles.space_preset(i) != self.state.tiles.space_preset(i)
            });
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
