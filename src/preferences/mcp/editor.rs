use super::{
    Configuration, Draft, Edit, Feedback, Focus, Location, McpEdit, Permissions, PrefsNav, Strings,
    Target, measure, summary,
};
use crate::mcp::DesktopAccess;
use egui::{Align, Layout, Ui, vec2};
use ui_kit::{
    components as c,
    theme::{self, Radius, Space, Tone, palette},
};

#[derive(Default)]
pub(super) struct Form {
    pub session: u64,
    pub initial: Option<super::Connection>,
    pub key_missing: bool,
    pub name: String,
    pub format: Configuration,
    pub rights: Permissions,
    pub all: bool,
    pub expanded: bool,
}

impl Form {
    pub fn permissions(&self) -> Option<Permissions> {
        Some(Permissions {
            folder: if self.all {
                None
            } else {
                Some(self.rights.folder.clone()?)
            },
            content: self.rights.content,
            events: self.rights.events,
            desktop: DesktopAccess {
                library: self.all && self.rights.desktop.library,
                show: self.rights.desktop.show,
                save: self.all && self.rights.desktop.library && self.rights.desktop.save,
            },
        })
    }

    pub(super) fn reset_access(&mut self) {
        self.rights.content = false;
        self.rights.events = false;
        self.rights.desktop = DesktopAccess::default();
    }

    fn permissions_editor(&mut self, ui: &mut Ui, s: &Strings, nav: &mut PrefsNav, animate: bool) {
        let count = [
            self.rights.content,
            self.rights.events,
            self.rights.desktop.show,
            self.all && self.rights.desktop.library,
            self.all && self.rights.desktop.library && self.rights.desktop.save,
        ]
        .into_iter()
        .filter(|on| *on)
        .count();
        let label = summary(s, count);
        let header = c::animated_inline(ui, "permission-summary", count, |ui| {
            c::disclosure_row(
                ui,
                c::Icon::Access,
                s.mcp_extra,
                c::DisclosureCaption::Wrap(s.mcp_metadata),
                Some((
                    &label,
                    if count > 0 {
                        Tone::Accent
                    } else {
                        Tone::Neutral
                    },
                )),
                self.expanded,
            )
        });
        nav.mark_spotlight(ui, Target::McpExtra, header.rect);
        if nav.click_res(ui, &header, Radius::CONTROL) {
            self.expanded = !self.expanded;
            ui.ctx().request_repaint();
        }
        c::animated_section(ui, "extra-access", self.expanded, animate, |ui| {
            permission(
                ui,
                s.mcp_content,
                &mut self.rights.content,
                nav,
                Target::McpContent,
            );
            permission(
                ui,
                s.mcp_events,
                &mut self.rights.events,
                nav,
                Target::McpEvents,
            );
            permission(
                ui,
                s.mcp_actions,
                &mut self.rights.desktop.show,
                nav,
                Target::McpActions,
            );
            c::animated_section(ui, "library-read", self.all, animate, |ui| {
                if permission(
                    ui,
                    s.mcp_library,
                    &mut self.rights.desktop.library,
                    nav,
                    Target::McpLibrary,
                ) && !self.rights.desktop.library
                {
                    self.rights.desktop.save = false;
                }
                c::animated_section(
                    ui,
                    "library-save",
                    self.rights.desktop.library,
                    animate,
                    |ui| {
                        permission(
                            ui,
                            s.mcp_save,
                            &mut self.rights.desktop.save,
                            nav,
                            Target::McpSave,
                        );
                    },
                );
            });
            c::animated_section(ui, "global-note", !self.all, animate, |ui| {
                c::wrap_caption(ui, s.mcp_global_only, palette(ui.ctx()).subtext);
            });
        });
    }
}

impl Draft {
    pub(super) fn editor(
        &mut self,
        ui: &mut Ui,
        s: &Strings,
        nav: &mut PrefsNav,
        edits: &mut Vec<Edit>,
        animate: bool,
        ready: bool,
    ) {
        c::surface(ui, c::SurfaceKind::Inset, theme::PAD, |ui| {
            if self.working.is_some() {
                ui.disable();
            }
            ui.spacing_mut().item_spacing.y = Space::MD;
            ui.set_width(ui.available_width());
            let name = c::text_input(
                ui,
                &mut self.form.name,
                c::TextInputSpec {
                    width: ui.available_width(),
                    placeholder: s.mcp_name,
                    clearable: true,
                    ..c::TextInputSpec::new(("mcp-connection-name", self.form.session))
                },
            );
            if name.changed() {
                if let Some((limit, _)) = self.form.name.char_indices().nth(96) {
                    self.form.name.truncate(limit);
                }
                if self.feedback == Some(Feedback::Failed) {
                    self.feedback = None;
                }
            }
            if matches!(self.focus, Focus::Name) && ui.is_enabled() {
                name.scroll_to_me(Some(Align::Min));
                nav.focus_next();
                self.focus = Focus::None;
                name.request_focus();
            }
            nav.text_slot(ui, &name, Radius::CONTROL);
            if !ready {
                let opacity = ui.opacity();
                ui.disable();
                ui.set_opacity(opacity);
            }
            nav.spot_row(ui, Target::McpFormat, |ui, nav| {
                choice(
                    ui,
                    nav,
                    s.mcp_format,
                    &mut self.form.format,
                    &[
                        (Configuration::Json, s.mcp_json),
                        (Configuration::Codex, s.mcp_codex),
                    ],
                );
            });
            nav.spot_row(ui, Target::McpScope, |ui, nav| {
                if choice(
                    ui,
                    nav,
                    s.mcp_scope,
                    &mut self.form.all,
                    &[(false, s.mcp_folder), (true, s.mcp_all)],
                ) {
                    self.picker = None;
                    self.feedback = None;
                    // Broadening the scope must not silently broaden extra permissions.
                    self.form.reset_access();
                }
                c::animated_section(ui, "pick-folder", !self.form.all, animate, |ui| {
                    self.picker_row(ui, s, nav, edits);
                });
            });
            ui.separator();
            self.form.permissions_editor(ui, s, nav, animate);
            ui.separator();
            self.submit_row(ui, s, nav, edits);
        });
    }

    fn picker_row(&mut self, ui: &mut Ui, s: &Strings, nav: &mut PrefsNav, edits: &mut Vec<Edit>) {
        let p = palette(ui.ctx());
        let selected = self.form.rights.folder.as_ref().map(Location::display_path);
        let path = selected.map(|p| p.to_string_lossy());
        let active = self.picker.is_none();
        let width = measure(ui, s.exclusions_choose_folder, false) + 42.;
        let pick = |ui: &mut Ui| {
            let response = c::animated_inline(ui, "mcp-picking", active, |ui| {
                c::button(
                    ui,
                    s.exclusions_choose_folder,
                    c::ButtonSpec {
                        icon: Some(c::Icon::Folder),
                        enabled: active,
                        ..Default::default()
                    },
                )
            });
            active && nav.click_res(ui, &response, Radius::CONTROL)
        };
        let label = |ui: &mut Ui| {
            c::animated_inline(ui, "path", selected, |ui| {
                if let Some(path) = path.as_deref() {
                    let short = selected
                        .and_then(std::path::Path::file_name)
                        .map(std::ffi::OsStr::to_string_lossy);
                    c::single_line_value(ui, path, short.as_deref().unwrap_or(path));
                } else {
                    c::wrap_caption(ui, s.mcp_no_folder, p.subtext);
                }
            });
        };
        let clicked = split(ui, width, label, pick);
        if clicked && self.composing && !self.form.all {
            self.serial += 1;
            self.picker = Some(self.serial);
            self.feedback = None;
            edits.push(Edit::Mcp(McpEdit::Choose(self.serial)));
        }
    }

    fn submit_row(&mut self, ui: &mut Ui, s: &Strings, nav: &mut PrefsNav, edits: &mut Vec<Edit>) {
        let enabled = self.composing
            && !self.submitting
            && self.picker.is_none()
            && (self.form.all || self.form.rights.folder.is_some());
        let replacing = self.form.needs_replacement();
        let (title, hint, icon) = match self.form.initial.as_ref() {
            None => (s.mcp_create, s.mcp_secret, Some(c::Icon::Copy)),
            Some(_) if replacing => (s.mcp_replace, s.mcp_replace_confirm, Some(c::Icon::Refresh)),
            Some(_) => (s.mcp_save_edit, s.mcp_edit_note, Some(c::Icon::Check)),
        };
        let clicked = split(
            ui,
            measure(ui, title, true) + 42.,
            |ui| {
                c::animated_inline(ui, "edit-hint", hint, |ui| {
                    c::wrap_caption(ui, hint, palette(ui.ctx()).subtext)
                });
            },
            |ui| {
                if enabled && ui.is_enabled() && matches!(self.focus, Focus::Submit) {
                    nav.focus_next();
                    self.focus = Focus::None;
                }
                let response = c::animated_inline(ui, "submit-enabled", (enabled, title), |ui| {
                    c::button(
                        ui,
                        title,
                        c::ButtonSpec {
                            variant: if replacing {
                                c::Variant::Danger
                            } else {
                                c::Variant::Primary
                            },
                            icon,
                            enabled,
                            ..Default::default()
                        },
                    )
                });
                enabled && nav.click_res(ui, &response, Radius::CONTROL)
            },
        );
        if clicked {
            self.submitting = true;
            edits.push(Edit::Mcp(McpEdit::Submit));
        }
    }
}

fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    nav: &mut PrefsNav,
    label: &str,
    current: &mut T,
    values: &[(T, &str)],
) -> bool {
    let options_width = values
        .iter()
        .map(|(_, v)| measure(ui, v, true) + 24.)
        .sum::<f32>()
        + 2.;
    if measure(ui, label, false) + options_width + Space::LG <= ui.available_width()
        && ui.available_width() >= 260.
    {
        c::setting_row(ui, label, |ui| nav.responsive_segments(ui, current, values))
    } else {
        c::wrap_caption(ui, label, palette(ui.ctx()).subtext);
        nav.responsive_segments(ui, current, values)
    }
}

fn permission(ui: &mut Ui, label: &str, on: &mut bool, nav: &mut PrefsNav, target: Target) -> bool {
    nav.spot_row(ui, target, |ui, nav| {
        split(
            ui,
            34.,
            |ui| {
                c::wrap_label(ui, label, palette(ui.ctx()).text);
            },
            |ui| nav.switch_slot(ui, on, label),
        )
    })
}

fn split<R>(
    ui: &mut Ui,
    trailing: f32,
    left: impl FnOnce(&mut Ui),
    right: impl FnOnce(&mut Ui) -> R,
) -> R {
    let width = ui.available_width();
    let leading = width - trailing - Space::MD;
    if leading < 108. {
        left(ui);
        return right(ui);
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::MD;
        ui.allocate_ui_with_layout(
            vec2(leading, theme::BUTTON),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(leading);
                left(ui);
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), right)
            .inner
    })
    .inner
}
