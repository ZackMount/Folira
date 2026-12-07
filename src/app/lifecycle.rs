use super::{
    Action, App, Command, Context, LaunchMode, Lifecycle, ViewportCommand, commands, macos,
};

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        static INIT_WINDOW: std::sync::Once = std::sync::Once::new();
        INIT_WINDOW.call_once(|| {
            macos::ensure_reopen_handler(crate::NAME);
            super::apply_dock_policy(self.state.general.dock);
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
