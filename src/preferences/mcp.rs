mod editor;
mod grants;
#[cfg(test)]
mod tests;
mod workflow;

use super::{Edit, Settings, nav::PrefsNav, spotlight::SettingTarget as Target};
use crate::{
    i18n::Strings,
    mcp::{Configuration, Connection, MAX_CLIENTS, Permissions},
    unified::Location,
};
use editor::Form;
use egui::{Align, Layout, Ui, vec2};
use grants::Rows;
use ui_kit::{
    components as c, text,
    theme::{self, Radius, Space, TextRole, Tone, palette},
};

pub(crate) enum McpEdit {
    Setup,
    Enabled(bool),
    Choose(u64),
    Submit,
    Copy(String),
    Replace(String),
    Revoke(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Feedback {
    Created,
    Copied,
    Updated,
    Authenticating,
    Unavailable,
    Denied,
    Waiting,
    Keychain,
    CopyFailed,
    Folder,
    Failed,
    Host,
}

#[derive(Default)]
enum Focus {
    #[default]
    None,
    Add,
    Name,
    Submit,
    Row(String),
}

#[derive(Default)]
pub(crate) struct Draft {
    form: Form,
    composing: bool,
    picker: Option<u64>,
    serial: u64,
    submitting: bool,
    working: Option<u64>,
    feedback: Option<Feedback>,
    last_feedback: Option<Feedback>,
    rows: Rows,
    focus: Focus,
    jump: Option<Target>,
    dimensions: Option<egui::Vec2>,
}

impl Draft {
    pub fn creation(&self) -> Option<(Permissions, Configuration, &str)> {
        if !self.composing || !self.submitting || self.picker.is_some() {
            return None;
        }
        Some((
            self.form.permissions()?,
            self.form.format,
            self.form.name.trim(),
        ))
    }

    pub fn accepts_picker(&self, ticket: u64) -> bool {
        self.picker == Some(ticket) && self.composing && !self.form.all
    }

    pub fn picked(&mut self, ticket: u64, path: Option<Location>) {
        if self.accepts_picker(ticket) {
            self.picker = None;
            if let Some(location) = path {
                if self
                    .form
                    .rights
                    .folder
                    .as_ref()
                    .is_some_and(|old| old != &location)
                {
                    self.form.reset_access();
                }
                self.form.rights.folder = Some(location);
                self.feedback = None;
            }
        }
    }

    pub fn failed(&mut self, why: Feedback) {
        if why == Feedback::Host {
            self.service_changed();
        }
        self.picker = None;
        self.submitting = false;
        self.working = None;
        self.feedback = Some(why);
        if why == Feedback::Folder {
            self.form.rights.folder = None;
        }
    }

    pub fn finished(&mut self, grant: &Connection, feedback: Feedback) {
        self.rows.collapse();
        self.finish_form();
        self.serial += 1;
        self.feedback = Some(feedback);
        self.rows.copied =
            matches!(feedback, Feedback::Copied | Feedback::Created).then(|| grant.id().to_owned());
        self.focus = Focus::Row(grant.id().to_owned());
    }

    pub fn revoked(&mut self, next: Option<&Connection>) {
        self.feedback = None;
        self.focus = next.map_or(Focus::Add, |g| Focus::Row(g.id().to_owned()));
    }

    pub fn confirming(&self, id: &str) -> bool {
        self.rows.showing(id, grants::Panel::Confirm)
    }

    pub fn service_changed(&mut self) {
        self.finish_form();
        self.rows.collapse();
        self.feedback = None;
        self.focus = Focus::None;
    }

    fn finish_form(&mut self) {
        self.working = None;
        self.composing = false;
        self.picker = None;
        self.submitting = false;
    }

    pub fn start(&mut self) {
        self.serial += 1;
        self.form = Form::default();
        self.form.session = self.serial;
        self.composing = true;
        self.feedback = None;
        self.rows.collapse();
        self.focus = Focus::Name;
    }

    pub(super) fn has_subpanel(&self) -> bool {
        self.composing || self.working.is_some() || self.rows.has_open()
    }

    pub(super) fn dismiss(&mut self) {
        if let Some(ticket) = self.working {
            self.complete_work(ticket);
            return;
        }
        self.feedback = None;
        if let Some(id) = self.rows.collapse() {
            self.focus = Focus::Row(id);
        } else if self.composing {
            self.cancel_form();
        }
    }

    pub fn leave(&mut self) {
        self.service_changed();
        self.form = Form::default();
        self.last_feedback = None;
        self.jump = None;
        self.dimensions = None;
    }

    pub(super) fn jump(&mut self, target: Target) {
        self.jump = Some(target);
    }

    fn follow_jump(&mut self, ui: &Ui, nav: &mut PrefsNav, enabled: bool, full: bool) {
        let Some(mut target) = self.jump.take() else {
            return;
        };
        match target {
            Target::McpAccess => (),
            Target::McpConnections => self.service_changed(),
            _ if !enabled => target = Target::McpAccess,
            _ if full => target = Target::McpConnections,
            _ => {
                if !self.composing {
                    self.start();
                }
                self.focus = Focus::None;
                self.form.expanded = matches!(
                    target,
                    Target::McpExtra | Target::McpContent | Target::McpActions | Target::McpEvents
                );
            }
        }
        nav.spotlight.trigger(target, ui.ctx());
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        state: &Settings,
        nav: &mut PrefsNav,
        edits: &mut Vec<Edit>,
    ) {
        let s = state.locale.strings();
        let settings = &state.mcp;
        let look = theme::look(ui.ctx());
        let size = vec2(ui.available_width(), look.text_size);
        let animate = self.dimensions.replace(size) == Some(size);
        let full = settings.connections.len() >= MAX_CLIENTS;
        // The editor drops out of keyboard traversal while the native prompt
        // is open. A second Return must not land on Cancel or the service switch.
        if self.working.is_some() {
            nav.clear_activation();
        }
        self.follow_jump(ui, nav, settings.enabled, full);
        if self.composing
            && self.form.initial.as_ref().map_or(
                full || (!settings.enabled && !settings.connections.is_empty()),
                |initial| !settings.connections.contains(initial),
            )
        {
            self.service_changed();
        }
        ui.spacing_mut().item_spacing.y = Space::MD;
        let top = ui.make_persistent_id("mcp-service-height");
        c::animated_flow_height(ui, top, animate, |ui| self.service(ui, state, nav, edits));
        let toolbar = ui.make_persistent_id("mcp-toolbar-height");
        nav.spot_row(ui, Target::McpConnections, |ui, nav| {
            c::animated_flow_height(ui, toolbar, animate, |ui| {
                self.toolbar(ui, state, nav, full, edits);
            });
        });
        c::animated_editor(ui, "mcp-editor", self.composing, animate, |ui, ready| {
            self.editor(ui, s, nav, edits, animate, ready);
        });
        self.message(ui, s, animate);
        if !matches!(self.feedback, Some(Feedback::Copied | Feedback::Created)) {
            self.rows.copied = None;
        }
        c::animated_section(ui, "mcp-limit", full, animate, |ui| {
            c::wrap_caption(ui, s.mcp_limit, palette(ui.ctx()).subtext);
        });
        let empty = settings.connections.is_empty() && !self.composing;
        c::animated_section(ui, "mcp-empty", empty, animate, |ui| empty_state(ui, s));
        let list_motion = animate && look.motion.lists.selection_glide;
        let result = ui
            .scope(|ui| {
                if self.working.is_some() || self.composing {
                    ui.disable();
                }
                self.rows
                    .show(ui, state, nav, list_motion, self.composing, &mut self.focus)
            })
            .inner;
        if let Some(action) = result {
            self.row_action(ui.ctx(), state, action, edits);
        }
    }

    fn service(&self, ui: &mut Ui, state: &Settings, nav: &mut PrefsNav, edits: &mut Vec<Edit>) {
        let s = state.locale.strings();
        let mut on = state.mcp.enabled;
        let paused = !on && !state.mcp.connections.is_empty();
        nav.spot_row(ui, Target::McpAccess, |ui, nav| {
            c::surface(ui, c::SurfaceKind::Inset, theme::PAD, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = Space::XS;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = Space::SM;
                    c::strong(ui, s.mcp_enable);
                    let width = ui.available_width();
                    if width
                        >= 50.
                            + c::badge_size(ui.ctx(), s.mcp_on)
                                .x
                                .max(c::badge_size(ui.ctx(), s.mcp_off).x)
                    {
                        c::animated_inline(ui, "mcp-enabled", on, |ui| {
                            if on {
                                c::badge(ui, s.mcp_on, Tone::Success)
                            } else {
                                c::badge(ui, s.mcp_off, Tone::Neutral)
                            }
                        });
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let enabled = on || self.working.is_none();
                        if !enabled {
                            ui.disable();
                        }
                        if nav.switch_slot(ui, &mut on, s.mcp_enable) && enabled {
                            edits.push(Edit::Mcp(McpEdit::Enabled(on)));
                        }
                    });
                });
                c::animated_inline(ui, "mcp-description", paused, |ui| {
                    c::wrap_caption(
                        ui,
                        if paused { s.mcp_paused } else { s.mcp_intro },
                        palette(ui.ctx()).subtext,
                    );
                });
            });
        });
    }

    fn toolbar(
        &mut self,
        ui: &mut Ui,
        state: &Settings,
        nav: &mut PrefsNav,
        full: bool,
        edits: &mut Vec<Edit>,
    ) {
        let s = state.locale.strings();
        let current = self.composing;
        let editing = current && self.form.initial.is_some();
        let count = state.mcp.connections.len();
        let setup = !state.mcp.enabled && count == 0;
        let can_start = setup || (state.mcp.enabled && !full);
        let title = if editing {
            s.mcp_edit
        } else if current {
            s.mcp_new
        } else {
            s.mcp_connections
        };
        let button = if current {
            s.cancel
        } else if setup {
            s.mcp_setup
        } else {
            s.mcp_new
        };
        let counter = format!("{count} / {MAX_CLIENTS}");
        let required = measure(ui, title, true)
            + if current {
                0.
            } else {
                c::badge_size(ui.ctx(), &counter).x
            }
            + measure(ui, button, !current)
            + 70.;
        let mut activated = false;
        ui.vertical(|ui| {
            let stack = ui.available_width() < required;
            let bar = |ui: &mut Ui| {
                c::animated_inline(ui, "mcp-heading", (current, editing, count), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        c::strong(ui, title);
                        if !current {
                            c::badge(ui, &counter, Tone::Neutral);
                        }
                    });
                });
            };
            let mut action = |ui: &mut Ui| {
                let enabled = current || (can_start && self.working.is_none());
                if matches!(self.focus, Focus::Add) && ui.is_enabled() {
                    if enabled {
                        nav.focus_next();
                    }
                    self.focus = Focus::None;
                }
                let res =
                    c::animated_inline(ui, "mcp-new-button", (current, enabled, setup), |ui| {
                        c::button(
                            ui,
                            button,
                            c::ButtonSpec {
                                icon: (!current).then_some(c::Icon::Plus),
                                variant: if current {
                                    c::Variant::Ghost
                                } else {
                                    c::Variant::Primary
                                },
                                enabled,
                                ..Default::default()
                            },
                        )
                    });
                activated = enabled && nav.click_res(ui, &res, Radius::CONTROL);
            };
            if stack {
                bar(ui);
                action(ui);
            } else {
                let w = ui.available_width();
                ui.horizontal(|ui| {
                    let head = w - measure(ui, button, !current) - 54.;
                    ui.allocate_ui_with_layout(
                        vec2(head, theme::BUTTON),
                        Layout::left_to_right(Align::Center),
                        bar,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), &mut action);
                });
            }
        });
        if activated {
            if current {
                self.cancel_form();
            } else if setup {
                edits.push(Edit::Mcp(McpEdit::Setup));
            } else {
                self.start();
            }
            ui.ctx().request_repaint();
        }
    }

    fn message(&mut self, ui: &mut Ui, s: &Strings, animate: bool) {
        if ui_kit::motion::Presence::feedback_expired(
            ui.ctx(),
            ui.make_persistent_id("mcp-created"),
            matches!(
                self.feedback,
                Some(Feedback::Created | Feedback::Copied | Feedback::Updated)
            )
            .then_some(self.serial),
        ) {
            self.feedback = None;
        }
        if self.feedback.is_some() {
            self.last_feedback = self.feedback;
        }
        let feedback = self.last_feedback;
        let visible = self.feedback.is_some();
        if !c::animated_section(ui, "mcp-feedback", visible, animate, |ui| {
            if let Some(kind) = feedback {
                let (label, tone, icon) = match kind {
                    Feedback::Created => (s.mcp_copied, Tone::Success, c::Icon::Check),
                    Feedback::Copied => (s.mcp_copied_again, Tone::Success, c::Icon::Check),
                    Feedback::Updated => (s.mcp_updated, Tone::Success, c::Icon::Check),
                    Feedback::Authenticating => (s.auth_waiting, Tone::Neutral, c::Icon::Shield),
                    Feedback::Unavailable => {
                        (s.auth_unavailable, Tone::Warning, c::Icon::AlertTriangle)
                    }
                    Feedback::Denied => (s.auth_failed, Tone::Warning, c::Icon::AlertTriangle),
                    Feedback::Waiting => (s.mcp_working, Tone::Neutral, c::Icon::Refresh),
                    Feedback::CopyFailed => (s.mcp_clipboard_error, Tone::Warning, c::Icon::Copy),
                    Feedback::Keychain => (s.mcp_key_error, Tone::Danger, c::Icon::AlertTriangle),
                    Feedback::Folder => (s.mcp_unavailable, Tone::Warning, c::Icon::Folder),
                    Feedback::Failed => (s.mcp_apply_failed, Tone::Danger, c::Icon::AlertTriangle),
                    Feedback::Host => (s.mcp_failed, Tone::Danger, c::Icon::AlertTriangle),
                };
                c::animated_inline(ui, "mcp-notice", kind, |ui| {
                    c::surface(ui, c::SurfaceKind::Tinted(tone), Space::SM, |ui| {
                        ui.set_width(ui.available_width());
                        let color = palette(ui.ctx()).tone(tone).fg;
                        ui.horizontal(|ui| {
                            c::glyph(ui, icon, color);
                            c::wrap_caption(ui, label, color);
                        });
                    });
                });
            }
        }) {
            self.last_feedback = None;
        }
    }
}

fn empty_state(ui: &mut Ui, s: &Strings) {
    c::surface(ui, c::SurfaceKind::Inset, Space::LG, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical_centered(|ui| {
            ui.add_space(Space::MD);
            c::glyph(ui, c::Icon::Shield, palette(ui.ctx()).subtext);
            if measure(ui, s.mcp_empty, true) <= ui.available_width() {
                c::strong(ui, s.mcp_empty);
            } else {
                c::wrap_label(ui, s.mcp_empty, palette(ui.ctx()).text);
            }
            ui.add_space(Space::MD);
        });
    });
}

fn measure(ui: &Ui, label: &str, strong: bool) -> f32 {
    text::measure_line(ui.ctx(), label, TextRole::Body, strong)
        .width_pt
        .ceil()
}

pub(super) fn search_entries(out: &mut Vec<super::search::SearchEntry>, s: &Strings) {
    use super::{Page, search::SearchEntry};
    for (target, title, terms) in [
        (
            Target::McpAccess,
            s.mcp_enable,
            "MCP AI Model Context Protocol stdio".to_owned(),
        ),
        (
            Target::McpConnections,
            s.mcp_connections,
            format!("{} {} {}", s.mcp_copy, s.mcp_edit, s.mcp_revoke),
        ),
        (
            Target::McpFormat,
            s.mcp_new,
            format!(
                "{} {} {} Claude Cursor Gemini {}",
                s.mcp_format, s.mcp_json, s.mcp_codex, s.mcp_create
            ),
        ),
        (
            Target::McpScope,
            s.mcp_scope,
            format!("{} {}", s.mcp_folder, s.mcp_all),
        ),
        (
            Target::McpExtra,
            s.mcp_extra,
            format!(
                "{} {} {} {} {}",
                s.mcp_content, s.mcp_events, s.mcp_library, s.mcp_actions, s.mcp_save
            ),
        ),
    ] {
        out.push(SearchEntry::simple(Page::Mcp, target, title, s.mcp, terms));
    }
}

fn permissions(s: &Strings, access: &Permissions) -> Vec<&'static str> {
    [
        (access.content, s.mcp_content),
        (access.events, s.mcp_events),
        (access.desktop.show, s.mcp_actions),
        (access.desktop.library, s.mcp_library),
        (access.desktop.save, s.mcp_save),
    ]
    .into_iter()
    .filter_map(|(enabled, label)| enabled.then_some(label))
    .collect()
}

fn summary(s: &Strings, count: usize) -> String {
    match count {
        0 => s.mcp_basic.into(),
        1 => s.mcp_one_grant.into(),
        _ => s.mcp_grants_tpl.replace("{count}", &count.to_string()),
    }
}
