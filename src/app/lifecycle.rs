use super::{
    Action, App, Command, Context, LaunchMode, Lifecycle, ViewportCommand, commands, macos,
};
use std::time::{Duration, Instant};

const CARET_BLINK_IDLE_TIMEOUT: Duration = Duration::from_secs(5);

impl LaunchMode {
    fn initial_focus(self, guide_open: bool, s: &super::Strings) -> Option<String> {
        match self {
            Self::Background => None,
            Self::Foreground if guide_open => Some(super::permission_guide::window_title(s)),
            Self::Foreground => Some(crate::NAME.to_owned()),
        }
    }
}

impl App {
    fn sync_cursor_blink(&mut self, ctx: &Context) {
        if ctx.input(|i| {
            i.events
                .iter()
                .any(|e| !matches!(e, egui::Event::WindowFocused(false)))
        }) {
            self.last_input_at = Instant::now();
        }
        let elapsed = self.last_input_at.elapsed();
        let active_focused =
            macos::presentation() == macos::Presentation::Active && ctx.input(|i| i.focused);
        let want_blink = active_focused && elapsed < CARET_BLINK_IDLE_TIMEOUT;
        if ctx.style().visuals.text_cursor.blink != want_blink {
            ctx.style_mut(|s| s.visuals.text_cursor.blink = want_blink);
        }
        // Schedule a single one-shot transition from blinking to solid caret so focused inputs
        // drop cleanly to 0 FPS once idle instead of repainting at 2 Hz indefinitely.
        if want_blink && ctx.memory(|m| m.focused().is_some()) {
            let remaining = CARET_BLINK_IDLE_TIMEOUT.saturating_sub(elapsed);
            ctx.request_repaint_after(remaining.max(Duration::from_millis(50)));
        }
    }

    fn handle_occluded_update(&mut self, ctx: &Context, close_requested: bool) -> bool {
        if macos::presentation() != macos::Presentation::Occluded
            || self.advanced.open
            || ui_kit::viewport::is_auxiliary_closing(ctx, super::search::ADVANCED_ID)
            || self.search.open
            || ui_kit::viewport::is_auxiliary_closing(ctx, super::search::LIBRARY_ID)
            || self.prefs.open
            || ui_kit::viewport::is_auxiliary_closing(ctx, "preferences")
            || self.overlays.permission_guide.open
            || ui_kit::viewport::is_auxiliary_closing(ctx, "permission-guide")
            || self.overlays.denials.open
            || ui_kit::viewport::is_auxiliary_closing(ctx, "denied-events")
            || self.state.tiles.has_windows()
            || self.lifecycle == Lifecycle::Quitting
            || close_requested
        {
            return false;
        }
        let before = self.state.clone();
        self.background(ctx);
        let incoming: Vec<_> = self.native.incoming.try_iter().collect();
        let had_commands = !incoming.is_empty();
        for cmd in incoming {
            self.dispatch(ctx, Action::Run(cmd));
        }
        if had_commands {
            ctx.request_repaint();
        }
        self.persist(ctx, before != self.state);
        true
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.clear_rgba
    }

    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        static INIT_WINDOW: std::sync::Once = std::sync::Once::new();
        INIT_WINDOW.call_once(|| {
            macos::ensure_reopen_handler(crate::NAME);
            super::apply_dock_policy(self.state.general.dock);
            if let Some(focus) = self.launch_mode.initial_focus(
                self.overlays.permission_guide.open,
                self.state.locale.strings(),
            ) {
                macos::summon_with_focus(crate::NAME, &focus);
            } else if macos::is_hidden() {
                macos::keep_background_hidden(ctx);
            }
        });
        let close_requested = ctx.input(|i| i.viewport().close_requested());
        if close_requested && self.lifecycle != Lifecycle::Quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            macos::quicklook::close();
            macos::hide_main(crate::NAME);
        }
        if self.handle_occluded_update(ctx, close_requested) {
            ui_kit::layers::tick_blur_idle(ctx);
            return;
        }
        let before = self.state.clone();
        let was_recording = self.prefs.is_recording();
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
        self.sync_cursor_blink(ctx);
        let scan = self.scan_activity();
        self.workspace(ctx, frame, &table);
        if self.files.history_ready(ctx) {
            self.commit_search_history(ctx);
        }
        self.show_overlays(ctx, scan.as_ref());
        self.show_preferences_window(ctx, &table);
        self.show_permission_guide_window(ctx, frame);
        self.show_denials_window(ctx);
        self.show_search_window(ctx);
        self.show_advanced(ctx);
        ui_kit::layers::show_tooltip(ctx);
        ui_kit::layers::tick_blur_idle(ctx);
        self.sync_native(ctx, &before, active, selected, was_recording);
        if selected != self.files.model.selected.primary.is_some() {
            ctx.request_repaint();
        }
        self.persist(ctx, before != self.state);
    }
    fn on_exit(&mut self) {
        self.files.stop_file_operations();
        self.owner = None;
        self.mcp = None;
        if !self.ime.is_composing()
            && let Err(e) = self.files.finish_history()
        {
            crate::logging::warn("search_history", &format!("{e:?}"));
        }
        macos::quicklook::close_sync();
        if let Err(e) = self.sharing.stop() {
            crate::logging::record_error("shutdown", &e);
        }
        if let Err(e) = self.monitor.shutdown() {
            crate::logging::record_error("shutdown", &e);
        }
        if let Err(e) = self.files.engine.shutdown() {
            crate::logging::record_error("shutdown", &e);
        }
        if self.save_at.is_some()
            && let Err(e) = self.state.save(&self.path)
        {
            crate::logging::record_error("shutdown", &e);
        }
    }
}

#[test]
fn only_foreground_launches_focus_the_window_opened_at_startup() {
    for &locale in crate::i18n::Locale::ALL {
        let s = locale.strings();
        let guide = super::permission_guide::window_title(s);
        assert_ne!(guide, crate::NAME);
        assert_eq!(
            LaunchMode::Foreground.initial_focus(true, s).as_deref(),
            Some(guide.as_str())
        );
        assert_eq!(
            LaunchMode::Foreground.initial_focus(false, s).as_deref(),
            Some(crate::NAME)
        );
        for open in [true, false] {
            assert!(LaunchMode::Background.initial_focus(open, s).is_none());
        }
    }
}
