use super::{Connection, Focus, PrefsNav, Settings, Strings, permissions, summary};
use egui::{Align, Layout, Ui, vec2};
use ui_kit::{
    components as c,
    theme::{self, Radius, Space, Tone, palette},
};

#[derive(Default)]
pub(super) struct Rows {
    entries: Vec<Row>,
    pub(super) copied: Option<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Panel {
    #[default]
    Closed,
    Details,
    Confirm,
    Replace,
}

struct Row {
    grant: Connection,
    live: bool,
    duplicate: bool,
    panel: Panel,
    focus_cancel: bool,
    last_confirm: Panel,
}

pub(super) enum Action {
    Details(String),
    Copy(String),
    Edit(String),
    Ask(String),
    Replace(String),
    Cancel(String),
    Revoke(String),
}

impl Rows {
    fn sync(&mut self, grants: &[Connection]) {
        if self
            .entries
            .iter()
            .filter(|r| r.live)
            .map(|r| &r.grant)
            .eq(grants.iter().rev())
        {
            return;
        }
        // Keep a departing card at its old position. Its visual snapshot has no
        // access token and stops participating in navigation immediately.
        let mut prior: Vec<_> = self.entries.drain(..).enumerate().collect();
        for grant in grants.iter().rev() {
            let duplicate = grants.iter().any(|other| {
                other.id() != grant.id() && other.name.eq_ignore_ascii_case(&grant.name)
            });
            let row = if let Some(i) = prior
                .iter()
                .position(|(_, r)| r.grant.row_id() == grant.row_id())
            {
                let (_, mut row) = prior.remove(i);
                row.live = true;
                row.duplicate = duplicate;
                row.grant.clone_from(grant);
                row
            } else {
                Row {
                    grant: grant.clone(),
                    live: true,
                    duplicate,
                    panel: Panel::Closed,
                    focus_cancel: false,
                    last_confirm: Panel::Closed,
                }
            };
            self.entries.push(row);
        }
        for (i, mut row) in prior {
            row.live = false;
            self.entries.insert(i.min(self.entries.len()), row);
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        state: &Settings,
        nav: &mut PrefsNav,
        animate: bool,
        composing: bool,
        focus: &mut Focus,
    ) -> Option<Action> {
        let s = state.locale.strings();
        self.sync(&state.mcp.connections);
        c::animated_section(
            ui,
            "existing-title",
            composing && !state.mcp.connections.is_empty(),
            animate,
            |ui| {
                ui.add_space(Space::XS);
                c::strong(ui, s.mcp_connections);
            },
        );
        let mut action = None;
        self.entries.retain_mut(|row| {
            let key = egui::Id::new(("mcp-client", row.grant.row_id()));
            c::animated_section(ui, key, row.live, animate, |ui| {
                c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = Space::SM;
                    let copied = self.copied.as_deref() == Some(row.grant.id());
                    if let Some(event) = row.show(ui, s, nav, animate, focus, copied) {
                        action = Some(event);
                    }
                });
            })
        });
        action
    }

    pub(super) fn open(&mut self, id: &str, want: Panel) {
        for entry in self.entries.iter_mut().filter(|r| r.live) {
            entry.panel = if entry.grant.id() == id && entry.panel != want {
                want
            } else {
                Panel::Closed
            };
            entry.focus_cancel = matches!(entry.panel, Panel::Confirm | Panel::Replace);
            if entry.focus_cancel {
                entry.last_confirm = entry.panel;
            }
        }
    }

    pub(super) fn showing(&self, id: &str, panel: Panel) -> bool {
        self.entries
            .iter()
            .any(|e| e.live && e.panel == panel && e.grant.id() == id)
    }

    pub(super) fn has_open(&self) -> bool {
        self.entries
            .iter()
            .any(|e| e.live && e.panel != Panel::Closed)
    }

    pub(super) fn collapse(&mut self) -> Option<String> {
        let open = self
            .entries
            .iter_mut()
            .find(|e| e.live && e.panel != Panel::Closed)?;
        open.panel = Panel::Closed;
        open.focus_cancel = false;
        Some(open.grant.id().to_owned())
    }
}

impl Row {
    fn show(
        &mut self,
        ui: &mut Ui,
        s: &Strings,
        nav: &mut PrefsNav,
        animate: bool,
        focus: &mut Focus,
        copied: bool,
    ) -> Option<Action> {
        let mut event = None;
        let grant = &self.grant;
        let can_act = ui.is_enabled() && self.live;
        if can_act && matches!(focus,Focus::Row(id) if id==grant.id()) {
            nav.focus_next();
            *focus = Focus::None;
        }
        let extra = permissions(s, &grant.access);
        let label = summary(s, extra.len());
        let scope = grant.access.folder.as_ref().map_or_else(
            || std::borrow::Cow::Borrowed(s.mcp_all),
            |folder| folder.display_path().to_string_lossy(),
        );
        let subtitle = if self.duplicate {
            format!("{}  ·  {scope}", grant.short_id()).into()
        } else {
            scope.clone()
        };
        let glyph = if grant.access.folder.is_some() {
            c::Icon::Folder
        } else {
            c::Icon::HardDrive
        };
        let tone = if extra.is_empty() {
            Tone::Neutral
        } else {
            Tone::Info
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = Space::XS;
            let width = (ui.available_width() - (theme::BUTTON + Space::XS) * 3.).max(1.);
            let header = ui
                .allocate_ui_with_layout(
                    vec2(width, theme::BUTTON),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(width);
                        c::animated_inline(
                            ui,
                            "connection-label",
                            (&grant.name, &subtitle, &label),
                            |ui| {
                                c::disclosure_row(
                                    ui,
                                    glyph,
                                    &grant.name,
                                    c::DisclosureCaption::Truncate(&subtitle),
                                    Some((&label, tone)),
                                    self.panel == Panel::Details,
                                )
                            },
                        )
                    },
                )
                .inner;
            if nav.click_res(ui, &header, Radius::CONTROL) && can_act {
                event = Some(Action::Details(grant.id().to_owned()));
            }
            let copy = c::animated_inline(ui, "copied", copied, |ui| {
                if copied {
                    c::icon_button(ui, c::Icon::Check, s.mcp_copied_again, false)
                } else {
                    c::icon_button(ui, c::Icon::Copy, s.mcp_copy, false)
                }
            });
            if nav.click_res(ui, &copy, Radius::CONTROL) && can_act {
                event = Some(Action::Copy(grant.id().to_owned()));
            }
            let edit = c::icon_button(ui, c::Icon::Edit, s.mcp_edit, false);
            if nav.click_res(ui, &edit, Radius::CONTROL) && can_act {
                event = Some(Action::Edit(grant.id().to_owned()));
            }
            let remove =
                c::animated_inline(ui, "revoke-state", self.panel == Panel::Confirm, |ui| {
                    if self.panel == Panel::Confirm {
                        c::icon_button(ui, c::Icon::Close, s.cancel, false)
                    } else {
                        c::icon_button_danger(ui, c::Icon::Trash, s.mcp_revoke)
                    }
                });
            if nav.click_res(ui, &remove, Radius::CONTROL) && can_act {
                event = Some(Action::Ask(grant.id().to_owned()));
            }
        });
        c::animated_section(
            ui,
            "grant-details",
            self.panel == Panel::Details,
            animate,
            |ui| {
                details(ui, s, grant, &scope, &extra);
            },
        );
        self.confirm(ui, s, nav, animate, focus).or(event)
    }

    fn confirm(
        &mut self,
        ui: &mut Ui,
        s: &Strings,
        nav: &mut PrefsNav,
        animate: bool,
        focus: &mut Focus,
    ) -> Option<Action> {
        let grant = &self.grant;
        let can_act = self.live && matches!(self.panel, Panel::Confirm | Panel::Replace);
        let mut event = None;
        c::animated_section(
            ui,
            "grant-confirm",
            matches!(self.panel, Panel::Confirm | Panel::Replace),
            animate,
            |ui| {
                if can_act && ui.is_enabled() && self.focus_cancel {
                    nav.focus_next();
                    self.focus_cancel = false;
                }
                ui.separator();
                c::wrap_caption(
                    ui,
                    format!("{}  ·  ID {}", grant.issued, grant.short_id()),
                    palette(ui.ctx()).subtext,
                );
                let (note, action) = if self.last_confirm == Panel::Replace {
                    (s.mcp_replace_confirm, s.mcp_replace)
                } else {
                    (s.mcp_confirm, s.mcp_revoke)
                };
                c::animated_inline(ui, "confirm-text", note, |ui| {
                    c::wrap_label(ui, note, palette(ui.ctx()).text)
                });
                ui.horizontal_wrapped(|ui| {
                    let cancel = c::secondary(ui, s.cancel);
                    if nav.click_res(ui, &cancel, Radius::CONTROL) && can_act {
                        event = Some(Action::Cancel(grant.id().to_owned()));
                        *focus = Focus::Row(grant.id().to_owned());
                    }
                    let revoke = c::button(ui, action, c::ButtonSpec::variant(c::Variant::Danger));
                    if nav.click_res(ui, &revoke, Radius::CONTROL) && can_act && ui.is_enabled() {
                        event = Some(if self.last_confirm == Panel::Replace {
                            Action::Replace(grant.id().to_owned())
                        } else {
                            Action::Revoke(grant.id().to_owned())
                        });
                    }
                });
            },
        );
        event
    }
}

fn details(ui: &mut Ui, s: &Strings, grant: &Connection, scope: &str, extra: &[&str]) {
    let p = palette(ui.ctx());
    ui.separator();
    egui::Frame::NONE.inner_margin(Space::SM).show(ui, |ui| {
        ui.set_width(ui.available_width());
        c::wrap_caption(
            ui,
            format!(
                "{}  ·  {}  {}  ·  ID {}",
                match grant.format() {
                    super::Configuration::Json => s.mcp_json,
                    super::Configuration::Codex => s.mcp_codex,
                },
                s.created,
                grant.issued,
                grant.short_id()
            ),
            p.subtext,
        );
        if grant.access.folder.is_some() {
            c::wrap_label(ui, scope, p.text);
        }
        c::wrap_caption(ui, s.mcp_metadata, p.subtext);
        for label in extra {
            ui.horizontal(|ui| {
                c::glyph(ui, c::Icon::Check, p.tone(Tone::Success).fg);
                c::wrap_label(ui, label, p.text);
            });
        }
    });
}
