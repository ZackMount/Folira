use super::{Action, App, Command, Context, commands::Spec, events, sharing};
use crate::{browser::Op, notifications::ScanActivity};
use ui_kit::{
    components as c,
    layers::OverlayHost,
    tokens::{Space, Tone},
    viewport::{AuxiliarySpec, auxiliary_window},
};
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Drawer,
    Trash,
    Deep,
    Share,
    Update,
}
#[derive(Default)]
pub(super) struct Overlays {
    pub host: OverlayHost<Kind>,
    pub fda_guide_open: bool,
    open_after: Option<Kind>,
    after: Option<Action>,
}
impl App {
    pub(super) fn confirmation(&self) -> Option<Kind> {
        if self.files.confirmation.is_some() {
            Some(Kind::Trash)
        } else if self.monitor.confirm {
            Some(Kind::Deep)
        } else if self.sharing.pending.is_some() {
            Some(Kind::Share)
        } else {
            None
        }
    }
    pub(super) fn open_overlay(&mut self, ctx: &Context, kind: Kind) {
        ui_kit::layers::suppress_tooltips(ctx);
        if let Some(current) = self.overlays.host.active()
            && current != kind
        {
            if !matches!(current, Kind::Trash | Kind::Deep | Kind::Share) {
                self.overlays.open_after = Some(kind);
                self.overlays.host.close(ctx);
            }
            return;
        }
        if self.overlays.host.active() == Some(kind) {
            self.overlays.host.close(ctx);
        } else {
            self.overlays.host.open(kind);
        }
    }
    pub(super) fn show_preferences_window(&mut self, ctx: &Context, table: &[Spec]) {
        if !self.prefs.open || ui_kit::macos::is_hidden() {
            return;
        }
        let s = self.state.locale.strings();
        let status = self.status(s);
        let registered = self.native.registered();
        let window_title = format!("{} — {}", s.prefs, crate::NAME);
        let mut open = self.prefs.open;
        let mut edits = vec![];
        let target_height = self.prefs.desired_window_height(self.state.look);
        auxiliary_window(
            ctx,
            AuxiliarySpec {
                id_salt: "preferences",
                title: s.prefs,
                window_title: &window_title,
                icon: c::Icon::Settings,
                default_size: [760., 540.],
                min_size: [620., 440.],
                target_height,
                resizable: true,
                floating: false,
                capture_keys: true,
            },
            &mut open,
            |ui, keep_open| {
                let info = crate::preferences::PrefsContext {
                    table,
                    status,
                    update: self.updater.status(),
                    registered,
                    launch_at_login: self.launch_at_login,
                    home: &self.home,
                    active_exclusions: self.files.engine.exclusions(),
                };
                edits = self.prefs.show(ui, &mut self.state, &info);
                if !self.prefs.open {
                    *keep_open = false;
                }
            },
        );
        if open && self.prefs.desired_window_height(self.state.look) != target_height {
            ctx.request_repaint();
        }
        self.prefs.open = open;
        if !open {
            self.prefs.stop_recording();
            self.apply_exclusions(ctx);
            ui_kit::macos::sync_after_auxiliary_close();
            ctx.request_repaint();
        }
        for edit in edits {
            self.edit(ctx, edit, table);
        }
    }
    pub(super) fn show_fda_guide_window(&mut self, ctx: &Context) {
        if !self.overlays.fda_guide_open || ui_kit::macos::is_hidden() {
            return;
        }
        let s = self.state.locale.strings();
        let granted = self.access == fs_macos::permissions::Access::LikelyGranted;
        let window_title = format!("{} — {}", s.fda_guide_title, crate::NAME);
        let bundle = ui_kit::macos::drag::current_app_bundle();
        let app_name = bundle.as_deref().and_then(|p| p.file_name()).map_or_else(
            || format!("{}.app", crate::NAME),
            |n| n.to_string_lossy().into_owned(),
        );
        let fda_size = if granted { [440., 196.] } else { [460., 356.] };
        let mut open = self.overlays.fda_guide_open;
        let mut outcome = GuideOutcome::default();
        auxiliary_window(
            ctx,
            AuxiliarySpec {
                id_salt: "fda-guide",
                title: s.fda_guide_title,
                window_title: &window_title,
                icon: c::Icon::Shield,
                default_size: fda_size,
                min_size: fda_size,
                target_height: None,
                resizable: false,
                floating: true,
                capture_keys: false,
            },
            &mut open,
            |ui, keep_open| {
                outcome = fda_guide_body(ui, s, granted, bundle.as_deref(), &app_name);
                if outcome.close {
                    *keep_open = false;
                }
            },
        );
        self.overlays.fda_guide_open = open;
        if !open {
            ui_kit::macos::sync_after_auxiliary_close();
        }
        if outcome.drag
            && let Some(path) = bundle.as_deref()
            && !ui_kit::macos::drag::begin_file_drag(&window_title, path)
        {
            ui_kit::macos::drag::reveal_in_finder(path);
        }
        if let Some(cmd) = outcome.command {
            self.dispatch(ctx, Action::Run(cmd));
        }
    }
    pub(super) fn show_overlays(&mut self, ctx: &Context, scan: Option<&ScanActivity>) {
        let s = self.state.locale.strings();
        if self.notices.toasts(ctx, s, scan) {
            self.open_overlay(ctx, Kind::Update);
        }
        if let Some(confirm) = self.confirmation() {
            self.overlays.host.open(confirm);
        }
        let Some(kind) = self.overlays.host.active() else {
            return;
        };
        let mut action = None;
        let mut open_update_after = false;
        let mut update_action = None;
        let mut close = false;
        let released = self.overlays.host.show(ctx, kind == Kind::Drawer, |ui| {
            close = header(ui, kind, s);
            action = match kind {
                Kind::Drawer => {
                    let (cleared, open_update) = self.notices.drawer(ui, s, scan);
                    if cleared {
                        self.notices.clear();
                    }
                    open_update_after = open_update;
                    None
                }
                Kind::Trash => self.files.confirm(ui, s).map(Action::Browse),
                Kind::Deep => self
                    .monitor
                    .dialog(ui, s)
                    .map(|a| Action::Browse(Op::Event(a))),
                Kind::Share => {
                    let (root, volume) = self.sharing.pending.as_ref().expect("pending share");
                    ui.set_width(440.);

                    if *volume {
                        c::banner(ui, Tone::Danger, s.whole_disk, None, false);
                    }
                    c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
                        c::wrap_label(
                            ui,
                            root.path().display().to_string(),
                            ui_kit::tokens::palette(ui.ctx()).text,
                        );
                    });
                    c::confirm_buttons(ui, s.cancel, s.add_share, *volume).map(|yes| {
                        Action::Browse(Op::Share(if yes {
                            sharing::Action::Confirm
                        } else {
                            sharing::Action::Cancel
                        }))
                    })
                }
                Kind::Update => {
                    update_action = crate::updater::ui::dialog_body(ui, s, self.updater.status());
                    None
                }
            };
        });
        if open_update_after {
            self.overlays.open_after = Some(Kind::Update);
            close = true;
        }
        if let Some(ua) = update_action {
            match ua {
                crate::updater::ui::UpdateAction::Install => {
                    self.updater
                        .start_install(ctx, s.update_no_asset, s.update_move_to_apps);
                }
                crate::updater::ui::UpdateAction::Cancel => self.updater.cancel_install(),
                crate::updater::ui::UpdateAction::OpenUrl(url) => {
                    if let Err(e) = crate::updater::open_url(&url) {
                        self.error(ctx, &e);
                    }
                }
                crate::updater::ui::UpdateAction::Dismiss => close = true,
            }
        }
        if action.is_none() {
            action = confirm_enter_action(ctx, kind);
        }
        if action.is_some() {
            self.overlays.after = action;
            close = true;
        }
        if close {
            self.overlays.host.close(ctx);
        }
        if let Some(old) = released {
            if let Some(next_overlay) = self.overlays.open_after.take() {
                self.overlays.host.open(next_overlay);
            }
            let action = self.overlays.after.take().or(match old {
                Kind::Trash => Some(Action::Browse(Op::Cancel)),
                Kind::Deep => Some(Action::Browse(Op::Event(events::Action::Cancel))),
                Kind::Share => Some(Action::Browse(Op::Share(sharing::Action::Cancel))),
                Kind::Drawer | Kind::Update => None,
            });
            if let Some(a) = action {
                self.dispatch(ctx, a);
            }
        }
    }
}

fn confirm_enter_action(ctx: &Context, kind: Kind) -> Option<Action> {
    if !matches!(kind, Kind::Trash | Kind::Deep | Kind::Share) || ctx.wants_keyboard_input() {
        return None;
    }
    if !ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
        return None;
    }
    match kind {
        Kind::Trash => Some(Action::Browse(Op::Confirm)),
        Kind::Deep => Some(Action::Browse(Op::Event(events::Action::Authorize))),
        Kind::Share => Some(Action::Browse(Op::Share(sharing::Action::Confirm))),
        Kind::Drawer | Kind::Update => None,
    }
}

#[derive(Default)]
struct GuideOutcome {
    command: Option<Command>,
    drag: bool,
    close: bool,
}

fn fda_guide_body(
    ui: &mut egui::Ui,
    s: &crate::i18n::Strings,
    granted: bool,
    bundle: Option<&std::path::Path>,
    app_name: &str,
) -> GuideOutcome {
    let mut out = GuideOutcome::default();
    let l = ui_kit::theme::look(ui.ctx());
    let p = ui_kit::tokens::palette(ui.ctx());
    let icon_tex = c::image_bytes_texture(ui.ctx(), "folira-brand", crate::APP_ICON_PNG, 48.)
        .or_else(|| bundle.and_then(|path| c::file_icon_texture(ui.ctx(), path, 48.)));
    let card_rect = ui.available_rect_before_wrap();
    ui_kit::theme::shadow(ui.painter(), card_rect);
    ui.painter().rect(
        card_rect,
        l.rounding,
        p.base,
        (1_f32, p.surface0),
        egui::StrokeKind::Inside,
    );
    let mut inner = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("fda-guide-card")
            .max_rect(card_rect.shrink(Space::LG))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    inner.set_clip_rect(card_rect.shrink(1.));
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(&mut inner, |ui| {
            let w = (card_rect.width() - Space::LG * 2.).max(200.);
            ui.set_width(w);
            ui.set_max_width(w);
            ui.spacing_mut().item_spacing.y = Space::MD;
            if granted {
                c::surface(ui, c::SurfaceKind::Tinted(Tone::Success), Space::LG, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = Space::SM;
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), 20.),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            c::glyph(ui, c::Icon::Check, p.tone(Tone::Success).fg);
                            c::strong(ui, s.fda_granted_notice);
                        },
                    );
                    c::wrap_label(ui, s.fda_granted_body, p.text);
                });
            } else {
                // Step 1: Open System Settings -> Full Disk Access
                c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = Space::SM;
                    ui.horizontal(|ui| {
                        c::badge(ui, s.fda_step1_title, Tone::Info);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if c::button(
                                ui,
                                s.settings,
                                c::ButtonSpec {
                                    size: c::Size::Sm,
                                    ..c::ButtonSpec::variant(c::Variant::Primary)
                                },
                            )
                            .clicked()
                            {
                                out.command = Some(Command::Privacy);
                            }
                        });
                    });
                    c::wrap_label(ui, s.fda_step1_desc, p.text);
                });
                // Step 2: Drag Folira.app directly into the System Settings list
                c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = Space::SM;
                    c::badge(ui, s.fda_step2_title, Tone::Info);
                    c::wrap_label(ui, s.fda_step2_desc, p.text);
                    let drag = c::drag_app_card(ui, icon_tex.as_ref(), app_name, s.fda_drag_hint);
                    if drag.drag_started() {
                        out.drag = true;
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if granted
                        && c::button(ui, s.done, c::ButtonSpec::variant(c::Variant::Primary))
                            .clicked()
                    {
                        out.close = true;
                    }
                    if c::secondary(ui, s.recheck_access).clicked() {
                        out.command = Some(Command::Probe);
                    }
                });
            });
        });
    out
}

fn header(ui: &mut egui::Ui, kind: Kind, s: &crate::i18n::Strings) -> bool {
    let (width, icon, title) = match kind {
        Kind::Drawer => (360., c::Icon::Bell, s.notifications),
        Kind::Trash => (420., c::Icon::Trash, s.confirm_trash),
        Kind::Deep => (430., c::Icon::Pulse, s.consent),
        Kind::Share => (440., c::Icon::Share, s.confirm_share),
        Kind::Update => (452., c::Icon::Refresh, s.update_dialog_title),
    };
    ui.set_width(ui.available_width().min(width));
    c::overlay_header(ui, icon, title, s.dismiss).clicked()
}

#[cfg(test)]
mod tests {
    use super::{Kind, header};
    #[test]
    fn overlay_headings_and_actions_fit_short_windows() {
        let ctx = egui::Context::default();
        ui_kit::tokens::apply(
            &ctx,
            ui_kit::tokens::Look::default(),
            ui_kit::tokens::Palette::new(true, ui_kit::tokens::Accent::Aurora),
        );
        for locale in crate::i18n::Locale::ALL {
            for kind in [
                Kind::Trash,
                Kind::Deep,
                Kind::Share,
                Kind::Drawer,
                Kind::Update,
            ] {
                let result = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(680., 460.),
                        )),
                        ..egui::RawInput::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let _ = header(ui, kind, locale.strings());
                            ui.label("detail");
                        });
                    },
                );
                assert_ne!(result.shapes.len(), 0);
            }
        }
    }
}
