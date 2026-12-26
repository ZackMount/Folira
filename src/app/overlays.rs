use super::{Action, App, Context, commands::Spec, denials, events, frame_read, sharing};
use crate::{
    browser::Op,
    notifications::{Message, NoticeAction, ScanActivity},
};
use ui_kit::{
    components as c,
    layers::OverlayHost,
    macos::workspace,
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
    pub permission_guide: super::permission_guide::PermissionGuideState,
    pub denials: denials::DenialsWindow,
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
        if ui_kit::macos::is_hidden()
            || (!self.prefs.open && !ui_kit::viewport::is_auxiliary_closing(ctx, "preferences"))
        {
            return;
        }
        let was_open = self.prefs.open;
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
                default_size: [760., 680.],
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
                    history_enabled: self.files.searches.data().history_settings().0,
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
        if was_open && !open {
            self.prefs.mcp.leave();
            self.prefs.stop_recording();
            self.apply_exclusions(ctx);
        }
        if !open && !ui_kit::viewport::is_auxiliary_closing(ctx, "preferences") {
            ui_kit::macos::sync_after_auxiliary_close();
            ctx.request_repaint();
        }
        for edit in edits {
            self.edit(ctx, edit, table);
        }
    }
    pub(super) fn show_denials_window(&mut self, ctx: &Context) {
        if ui_kit::macos::is_hidden()
            || (!self.overlays.denials.open
                && !ui_kit::viewport::is_auxiliary_closing(ctx, "denied-events"))
        {
            return;
        }
        let was_open = self.overlays.denials.open;
        let s = self.state.locale.strings();
        let title = self.denials_dialog_title(s);
        let window_title = format!("{} — {}", s.denied_events, crate::NAME);
        let mut open = self.overlays.denials.open;
        let mut action = None;
        let catalog_arc = self.files.engine.catalog.clone();
        let catalog_read = frame_read(ctx, &catalog_arc);
        let target_height = self.overlays.denials.desired_window_height(self.state.look);
        auxiliary_window(
            ctx,
            AuxiliarySpec {
                id_salt: "denied-events",
                title: &title,
                window_title: &window_title,
                icon: c::Icon::Shield,
                default_size: denials::DEFAULT_WINDOW_SIZE,
                min_size: denials::MIN_WINDOW_SIZE,
                target_height,
                resizable: true,
                floating: false,
                capture_keys: true,
            },
            &mut open,
            |ui, keep_open| {
                let Some(vid) = self.overlays.denials.volume else {
                    *keep_open = false;
                    return;
                };
                let Some(cat) = catalog_read.as_deref() else {
                    return;
                };
                let Some(vol) = cat.volumes.get(&vid) else {
                    *keep_open = false;
                    return;
                };
                if vol.coordinator.denials.is_empty() {
                    *keep_open = false;
                    return;
                }
                action = denials::window_body(
                    ui,
                    vid,
                    &vol.coordinator.denials,
                    &mut self.overlays.denials,
                    s,
                );
            },
        );
        drop(catalog_read);
        if open && self.overlays.denials.desired_window_height(self.state.look) != target_height {
            ctx.request_repaint();
        }
        self.overlays.denials.open = open;
        if let Some(da) = action
            && self.handle_denials_action(ctx, da)
        {
            self.overlays.denials.open = false;
        }
        if was_open && !self.overlays.denials.open {
            self.overlays.denials.on_closed();
        }
        if !self.overlays.denials.open
            && !ui_kit::viewport::is_auxiliary_closing(ctx, "denied-events")
        {
            ui_kit::macos::sync_after_auxiliary_close();
            ctx.request_repaint();
        }
    }
    pub(super) fn show_overlays(&mut self, ctx: &Context, scan: Option<&ScanActivity>) {
        let s = self.state.locale.strings();
        self.notices.track_files(self.files.file_activity());
        if let Some(notice_action) = self.notices.toasts(ctx, s, scan) {
            match notice_action {
                NoticeAction::OpenUpdate => self.open_overlay(ctx, Kind::Update),
                NoticeAction::RevealLog => Self::reveal_error_log(),
                NoticeAction::CancelFiles => self.files.cancel_files(),
            }
        }
        if let Some(confirm) = self.confirmation() {
            self.overlays.host.open(confirm);
        }
        let Some(kind) = self.overlays.host.active() else {
            return;
        };
        let mut action = None;
        let mut drawer_action = None;
        let mut update_action = None;
        let mut close = false;
        let trash_title = self.files.confirmation_title(s);
        let released = self.overlays.host.show(ctx, kind == Kind::Drawer, |ui| {
            close = header(ui, kind, trash_title, s);
            action = match kind {
                Kind::Drawer => {
                    let (cleared, triggered) = self.notices.drawer(ui, s, scan);
                    if cleared {
                        self.notices.clear();
                    }
                    drawer_action = triggered;
                    None
                }
                Kind::Trash => self.files.confirm(ui, s).map(Action::Browse),
                Kind::Deep => self
                    .monitor
                    .dialog(ui, s)
                    .map(|a| Action::Browse(Op::Event(a))),
                Kind::Share => share_confirmation_body(ui, self.sharing.pending.as_ref(), s),
                Kind::Update => {
                    update_action = crate::updater::ui::dialog_body(ui, s, self.updater.status());
                    None
                }
            };
        });
        match drawer_action {
            Some(NoticeAction::OpenUpdate) => {
                self.overlays.open_after = Some(Kind::Update);
                close = true;
            }
            Some(NoticeAction::RevealLog) => Self::reveal_error_log(),
            Some(NoticeAction::CancelFiles) => self.files.cancel_files(),
            None => {}
        }
        if let Some(ua) = update_action {
            close |= self.handle_update_action(ctx, ua);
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

    fn handle_update_action(
        &mut self,
        ctx: &Context,
        ua: crate::updater::ui::UpdateAction,
    ) -> bool {
        match ua {
            crate::updater::ui::UpdateAction::Install => self.updater.start_install(ctx),
            crate::updater::ui::UpdateAction::Cancel => self.updater.cancel_install(),
            crate::updater::ui::UpdateAction::OpenUrl(url) => {
                if let Err(e) = crate::updater::open_url(&url) {
                    self.error_with(ctx, "updater", &e);
                }
            }
            crate::updater::ui::UpdateAction::RevealLog => Self::reveal_error_log(),
            crate::updater::ui::UpdateAction::Dismiss => return true,
        }
        false
    }

    fn denials_dialog_title(&self, s: &crate::i18n::Strings) -> String {
        let Some(vid) = self.overlays.denials.volume else {
            return s.denied_events.to_owned();
        };
        let Some(card) = self.files.model.cards.get(&vid) else {
            return s.denied_events.to_owned();
        };
        let path = card.mount.path.display().to_string();
        let name = card
            .mount
            .path
            .file_name()
            .map_or(path, |n| n.to_string_lossy().into_owned());
        format!("{} · {name}", s.denied_events)
    }

    fn handle_denials_action(&mut self, ctx: &Context, da: denials::DenialsAction) -> bool {
        match da {
            denials::DenialsAction::Close => return true,
            denials::DenialsAction::OpenFullDiskSettings => {
                self.dispatch(ctx, Action::Run(crate::commands::Command::Privacy));
            }
            denials::DenialsAction::OpenFilesAndFoldersSettings => {
                let url = super::permission_guide::FILES_SETTINGS;
                if let Err(e) = workspace::open_url(url) {
                    self.error_with(ctx, "permission", &e.into());
                } else {
                    self.probe_on_focus = true;
                }
            }
            denials::DenialsAction::RevealPath(path) => {
                if let Err(e) = fs_macos::actions::existing_or_ancestor(&path)
                    .and_then(|target| workspace::reveal_in_finder(&[target]))
                {
                    self.error_with(ctx, "app", &e.into());
                }
            }
            denials::DenialsAction::CopyText(text) => {
                ctx.copy_text(text);
                self.notices.push(ctx, Message::Copied);
            }
            denials::DenialsAction::RescanVolume(vid) => {
                self.dispatch(ctx, Action::Browse(Op::Rescan(vid)));
                return true;
            }
        }
        false
    }
}

fn share_confirmation_body(
    ui: &mut egui::Ui,
    pending: Option<&(fs_http::SharedRoot, bool)>,
    s: &crate::i18n::Strings,
) -> Option<Action> {
    let (root, volume) = pending?;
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

fn consume_fresh_enter(ctx: &Context) -> bool {
    ctx.input_mut(|input| {
        let pos = input.events.iter().position(|event| {
            matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Enter,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if modifiers.is_none()
            )
        });
        if let Some(index) = pos {
            input.events.remove(index);
            true
        } else {
            false
        }
    })
}

fn confirm_enter_action(ctx: &Context, kind: Kind) -> Option<Action> {
    if !matches!(kind, Kind::Trash | Kind::Deep | Kind::Share) || ctx.wants_keyboard_input() {
        return None;
    }
    if !consume_fresh_enter(ctx) {
        return None;
    }
    match kind {
        Kind::Trash => Some(Action::Browse(Op::Confirm)),
        Kind::Deep => Some(Action::Browse(Op::Event(events::Action::Authorize))),
        Kind::Share => Some(Action::Browse(Op::Share(sharing::Action::Confirm))),
        Kind::Drawer | Kind::Update => None,
    }
}

fn header(ui: &mut egui::Ui, kind: Kind, trash_title: &str, s: &crate::i18n::Strings) -> bool {
    let (width, icon, title) = match kind {
        Kind::Drawer => (360., c::Icon::Bell, s.notifications),
        Kind::Trash => (420., c::Icon::Trash, trash_title),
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
                            let s = locale.strings();
                            let _ = header(ui, kind, s.confirm_trash, s);
                            ui.label("detail");
                        });
                    },
                );
                assert_ne!(result.shapes.len(), 0);
            }
        }
    }
}
