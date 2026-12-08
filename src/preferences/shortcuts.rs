use super::spotlight::SettingTarget as ST;
use super::{Edit, Preferences, RecordTarget, Settings};
use crate::{
    commands::{self, Spec},
    i18n::Strings,
};
use egui::{Align, Layout, Ui};
use ui_kit::{
    components as c,
    theme::{self, palette},
    tokens::Radius,
};

impl Preferences {
    fn capture_recorded_key(
        &mut self,
        ctx: &egui::Context,
        state: &Settings,
        table: &[Spec],
        s: &Strings,
        edits: &mut Vec<Edit>,
    ) {
        let Some(target) = self.recording else {
            return;
        };
        let captured = ctx.input_mut(|input| {
            let mut got = None;
            input.events.retain(|ev| {
                if got.is_none()
                    && let egui::Event::Key {
                        key,
                        modifiers,
                        pressed: true,
                        ..
                    } = ev
                {
                    got = Some((*key, *modifiers));
                    return false;
                }
                true
            });
            got
        });
        let Some((key, modifiers)) = captured else {
            return;
        };
        if key == egui::Key::Escape {
            self.stop_recording();
            return;
        }
        let Some(candidate) = commands::Binding::from_event(key, modifiers) else {
            return;
        };
        match target {
            RecordTarget::Global => {
                if !candidate.has_modifier() {
                    self.shortcut_error = Some(s.modifier_required.into());
                    return;
                }
                let encoded = candidate.to_global_hotkey_string();
                self.stop_recording();
                edits.push(Edit::Bind(encoded));
            }
            RecordTarget::Local(cmd) => {
                if !candidate.is_valid_for(cmd.allows_bare_key()) {
                    self.shortcut_error = Some(s.shortcut_need_mod.into());
                    return;
                }
                let conflicts_local = table.iter().any(|spec| {
                    spec.command.conflicts_with(cmd) && spec.binding == Some(candidate)
                });
                let conflicts_global = crate::native::shortcut_hotkey(&state.hotkey)
                    .is_some_and(|hk| candidate.accelerator().matches(hk.mods, hk.key));
                if conflicts_local || conflicts_global {
                    self.shortcut_error = Some(s.conflict.into());
                    return;
                }
                self.stop_recording();
                edits.push(Edit::Shortcut(cmd, Some(candidate)));
            }
        }
    }

    fn global_shortcut_section(
        &mut self,
        ui: &mut Ui,
        state: &Settings,
        registered: bool,
        edits: &mut Vec<Edit>,
    ) {
        let s = state.locale.strings();
        let p = palette(ui.ctx());
        c::strong(ui, s.global);
        c::wrap_caption(ui, s.global_hint, p.subtext);
        ui.add_space(theme::Space::XS);
        let global_rec = self.recording == Some(RecordTarget::Global);
        let global_hint = commands::format_global_hotkey(&state.hotkey);
        let row_h = (ui_kit::text::line_height(ui.ctx(), theme::TextRole::Caption, false).ceil()
            + 14.)
            .max(30.);
        let global_row = ui.horizontal(|ui| {
            ui.set_min_height(row_h);
            c::label(ui, s.summon);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = theme::Space::XS;
                if !global_rec && state.hotkey != commands::DEFAULT_HOTKEY {
                    let reset = c::icon_button(ui, c::Icon::Refresh, s.shortcut_reset, false);
                    if self.nav.click_res(ui, &reset, Radius::CONTROL) {
                        self.shortcut_error = None;
                        edits.push(Edit::Bind(commands::DEFAULT_HOTKEY.into()));
                    }
                }
                let rec = c::shortcut_recorder(
                    ui,
                    "sc-rec-global",
                    &global_hint,
                    global_rec,
                    s.shortcut_record,
                    s.shortcut_unset,
                );
                let rec = if global_rec {
                    rec
                } else {
                    c::tooltip(rec, s.shortcut_click_tip)
                };
                if self.nav.click_res(ui, &rec, Radius::CONTROL) {
                    self.shortcut_error = None;
                    self.recording = (!global_rec).then_some(RecordTarget::Global);
                }
            });
        });
        self.nav
            .mark_spotlight(ui, ST::ShortcutsGlobal, global_row.response.rect);
        if !registered {
            c::colored_label(ui, p.yellow, s.unavailable);
        }
    }

    pub(super) fn shortcuts_page(
        &mut self,
        ui: &mut Ui,
        state: &Settings,
        table: &[Spec],
        registered: bool,
        edits: &mut Vec<Edit>,
    ) {
        let s = state.locale.strings();
        let p = palette(ui.ctx());
        self.capture_recorded_key(ui.ctx(), state, table, s, edits);
        self.global_shortcut_section(ui, state, registered, edits);

        ui.separator();
        ui.horizontal(|ui| {
            c::strong(ui, s.shortcuts);
            if !state.shortcuts.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let reset_all = c::ghost(ui, s.shortcut_reset);
                    if self.nav.click_res(ui, &reset_all, Radius::CONTROL) {
                        self.stop_recording();
                        edits.push(Edit::ResetAllShortcuts);
                    }
                });
            }
        });
        if let Some(error) = &self.shortcut_error {
            let (_, dismissed) = c::banner(ui, theme::Tone::Warning, error, None, true);
            if dismissed {
                self.shortcut_error = None;
            }
        }
        ui.add_space(theme::Space::XS);

        // Grouped macOS System Settings style rows: section heading, label flush-left, keycaps flush-right.
        let mut first_group = true;
        for group in commands::Group::SHORTCUT_GROUPS {
            let group_specs: Vec<_> = table
                .iter()
                .filter(|spec| spec.group == group && spec.command.shortcut_id().is_some())
                .collect();
            if group_specs.is_empty() {
                continue;
            }
            if !first_group {
                ui.add_space(theme::Space::SM);
            }
            first_group = false;
            c::small(ui, group.title(s));
            ui.add_space(2.);
            for (idx, spec) in group_specs.iter().enumerate() {
                let is_rec = self.recording == Some(RecordTarget::Local(spec.command));
                let hint = spec.hint(&state.hotkey);
                let row_h = (ui_kit::text::line_height(ui.ctx(), theme::TextRole::Caption, false)
                    .ceil()
                    + 16.)
                    .max(32.);
                let row_resp = ui.horizontal(|ui| {
                    ui.set_min_height(row_h);
                    c::label(ui, &spec.label);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = theme::Space::XS;
                        self.shortcut_row_controls(ui, spec, &hint, is_rec, s, edits);
                    });
                });
                self.nav.mark_spotlight(
                    ui,
                    ST::ShortcutsCommand(spec.command),
                    row_resp.response.rect,
                );
                if idx + 1 < group_specs.len() {
                    let r = row_resp.response.rect;
                    ui.painter().line_segment(
                        [r.left_bottom(), r.right_bottom()],
                        (1_f32, p.surface0.gamma_multiply(0.55)),
                    );
                }
            }
        }
    }
    fn shortcut_row_controls(
        &mut self,
        ui: &mut Ui,
        spec: &Spec,
        hint: &str,
        is_rec: bool,
        s: &Strings,
        edits: &mut Vec<Edit>,
    ) {
        if is_rec && spec.binding.is_some() {
            let clear = c::icon_button(ui, c::Icon::Close, s.shortcut_clear, false);
            if self.nav.click_res(ui, &clear, Radius::CONTROL) {
                self.stop_recording();
                edits.push(Edit::Shortcut(spec.command, None));
            }
        } else if !is_rec && spec.customized() {
            let reset = c::icon_button(ui, c::Icon::Refresh, s.shortcut_reset, false);
            if self.nav.click_res(ui, &reset, Radius::CONTROL) {
                self.shortcut_error = None;
                edits.push(Edit::ResetShortcut(spec.command));
            }
        }
        let rec = c::shortcut_recorder(
            ui,
            ("sc-rec", spec.command),
            hint,
            is_rec,
            s.shortcut_record,
            s.shortcut_unset,
        );
        let rec = if is_rec {
            rec
        } else {
            c::tooltip(rec, s.shortcut_click_tip)
        };
        if self.nav.click_res(ui, &rec, Radius::CONTROL) {
            self.shortcut_error = None;
            self.recording = (!is_rec).then_some(RecordTarget::Local(spec.command));
        }
    }
}
