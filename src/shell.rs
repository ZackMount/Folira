use crate::{
    browser::{Op, bytes, chain, grouped, name, path},
    commands::{Command, Panel, Spec, workspace_name},
    i18n::Strings,
    panels,
    preferences::Settings,
};
use egui::{Align, Context, Layout, Sense, Ui, vec2};
use ui_kit::{
    components::{self as c, Icon, icon_button},
    theme::{self, look, palette},
    tiles::{Intent, Labels, Tiles},
    tokens::Tone,
};

pub enum WorkspaceOp {
    Add,
    Duplicate(usize),
    Delete(usize),
    Rename(usize, String),
}

pub enum Action {
    Browse(Op),
    Run(Command),
    Tile(Intent<Panel>),
    Workspace(WorkspaceOp),
    FocusPanel(Panel),
    CopyText(String),
}

pub struct View<'a> {
    pub s: &'static Strings,
    pub table: &'a [Spec],
    pub panels: panels::View<'a>,
    pub unread: bool,
    pub workspace: usize,
    pub modal_open: bool,
    pub split_path_bar: bool,
}

impl View<'_> {
    fn hint(&self, c: Command) -> String {
        self.table
            .iter()
            .find(|x| x.command == c)
            .and_then(|x| x.binding)
            .map_or_else(String::new, super::commands::Binding::text)
    }

    fn bar(&self, ui: &mut Ui, inset: f32, tiles: &Tiles<Panel>, out: &mut Vec<Action>) {
        let p = palette(ui.ctx());
        let s = self.s;
        self.pills(ui, inset, tiles, out);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            for (glyph, label, cmd) in [
                (Icon::Settings, s.prefs, Command::Preferences),
                (Icon::Bell, s.notifications, Command::Notifications),
            ] {
                let res = icon_button(
                    ui,
                    glyph,
                    &format!("{label}  {}", self.hint(cmd)),
                    cmd == Command::Notifications && self.unread,
                );
                if res.clicked() {
                    out.push(Action::Run(cmd));
                }
            }
            if c::morph_icon_button(
                ui,
                "theme-toggle-morph",
                p.dark,
                Icon::Moon,
                Icon::Sun,
                &format!("{}  {}", s.theme, self.hint(Command::Theme)),
                false,
            )
            .clicked()
            {
                out.push(Action::Run(Command::Theme));
            }
            if ui.available_width() > 80.
                && icon_button(
                    ui,
                    Icon::Refresh,
                    &format!("{}  {}", s.rescan, self.hint(Command::Rescan)),
                    false,
                )
                .clicked()
            {
                out.push(Action::Run(Command::Rescan));
            }
            let drag = ui.allocate_response(ui.available_size(), Sense::click_and_drag());
            if drag.drag_started() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if drag.double_clicked() {
                let max = ui.ctx().input(|i| i.viewport().maximized == Some(true));
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
            }
        });
    }

    fn pills(&self, ui: &mut Ui, inset: f32, tiles: &Tiles<Panel>, out: &mut Vec<Action>) {
        let s = self.s;
        ui.add_space(inset);
        for i in 0..tiles.len() {
            let name = workspace_name(tiles, i, s);
            let res = c::workspace_pill(ui, i, &name, self.workspace == i);
            let cmd = Command::Workspace(i);
            let hint = self.hint(cmd);
            let tip = if hint.is_empty() {
                name.clone()
            } else {
                format!("{name}  {hint}")
            };
            let res = c::tooltip(res, tip);
            if res.clicked() {
                out.push(Action::Run(cmd));
            }
            let can_delete = tiles.len() > 1;
            res.context_menu(|ui| {
                self.workspace_menu(ui, i, &name, can_delete, out);
            });
        }
        if icon_button(ui, Icon::Plus, s.new_workspace, false).clicked() {
            out.push(Action::Workspace(WorkspaceOp::Add));
        }
    }

    fn workspace_menu(
        &self,
        ui: &mut Ui,
        i: usize,
        name: &str,
        can_delete: bool,
        out: &mut Vec<Action>,
    ) {
        const MENU_W: f32 = 212.;
        let s = self.s;
        ui.set_width(MENU_W);
        ui.set_max_width(MENU_W);
        ui.spacing_mut().item_spacing.y = 2.;
        let draft_id = ui.id().with(("ws-rename-draft", i));
        let mut draft = ui
            .data_mut(|d| d.get_temp::<(String, String)>(draft_id))
            .filter(|(origin, _)| origin == name)
            .map_or_else(|| name.to_owned(), |(_, value)| value);
        let changed = !draft.trim().is_empty() && draft.trim() != name;
        let apply_w = 20.
            + ui_kit::text::measure_line(
                ui.ctx(),
                s.apply,
                ui_kit::tokens::TextRole::Body,
                changed,
            )
            .width_pt
            .ceil();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            let input_w = (MENU_W - apply_w - 6.).max(96.);
            let edit = c::text_input(
                ui,
                &mut draft,
                c::TextInputSpec {
                    width: input_w,
                    placeholder: s.rename_workspace,
                    ..c::TextInputSpec::new(("ws-rename-input", i))
                },
            );
            let enter = edit.lost_focus() && ui.input(|inp| inp.key_pressed(egui::Key::Enter));
            let ok = c::button(
                ui,
                s.apply,
                c::ButtonSpec {
                    enabled: !draft.trim().is_empty(),
                    ..c::ButtonSpec::variant(if changed {
                        c::Variant::Primary
                    } else {
                        c::Variant::Secondary
                    })
                },
            );
            if (ok.clicked() || enter) && !draft.trim().is_empty() {
                out.push(Action::Workspace(WorkspaceOp::Rename(
                    i,
                    draft.trim().to_owned(),
                )));
                ui.data_mut(|d| d.remove::<(String, String)>(draft_id));
                ui.close();
            } else {
                ui.data_mut(|d| d.insert_temp(draft_id, (name.to_owned(), draft)));
            }
        });
        c::menu_divider(ui);
        if c::menu_item(
            ui,
            s.duplicate_workspace,
            c::MenuItemSpec {
                icon: Some(Icon::Copy),
                ..Default::default()
            },
        )
        .clicked()
        {
            out.push(Action::Workspace(WorkspaceOp::Duplicate(i)));
            ui.close();
        }
        if can_delete
            && c::menu_item(
                ui,
                s.delete_workspace,
                c::MenuItemSpec {
                    icon: Some(Icon::Trash),
                    danger: true,
                    ..Default::default()
                },
            )
            .clicked()
        {
            out.push(Action::Workspace(WorkspaceOp::Delete(i)));
            ui.close();
        }
    }

    fn status(&self, ui: &mut Ui, tiles: &Tiles<Panel>, out: &mut Vec<Action>) {
        let s = self.s;
        ui.add_space(theme::PAD);
        self.status_left(ui, tiles, out);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(theme::PAD);
            if !self.panels.fda {
                let chip = c::status_chip(
                    ui,
                    Some(Tone::Warning),
                    s.fda_status_action,
                    Tone::Warning,
                    false,
                );
                if c::tooltip(chip, s.fda_status_tip).clicked() {
                    out.push(Action::Run(Command::PermissionGuide));
                }
            }
            let events = &self.panels.events;
            if events.monitor.active() {
                let label = if events.monitor.running() {
                    s.io_on
                } else if events.monitor.stopping {
                    s.stopping
                } else {
                    s.authorizing
                };
                if c::status_chip(ui, Some(Tone::Warning), label, Tone::Warning, false).clicked() {
                    out.push(Action::FocusPanel(Panel::Events));
                }
            }
        });
    }

    fn status_left(&self, ui: &mut Ui, tiles: &Tiles<Panel>, out: &mut Vec<Action>) {
        let s = self.s;
        let model = self.panels.model;
        let Some(catalog) = self.panels.catalog else {
            c::caption(ui, s.updating, false);
            return;
        };
        if model.selected.items.len() == 1
            && let Some(key) = model.selected.primary
            && let Some(index) = catalog.index(key.volume)
            && catalog.live(key)
        {
            self.selected_path_bar(ui, index, key, out);
            return;
        }
        if !model.selected.items.is_empty() {
            let total: u64 = model
                .selected
                .items
                .keys()
                .filter_map(|&k| {
                    catalog
                        .live(k)
                        .then(|| catalog.index(k.volume).map(|v| v.allocated(k.entry)))
                        .flatten()
                })
                .sum();
            c::caption(
                ui,
                format!(
                    "{} {} · {}",
                    grouped(model.selected.items.len()),
                    s.selected,
                    bytes(total)
                ),
                true,
            );
            return;
        }
        if tiles.is_open(Panel::Search) {
            c::caption(
                ui,
                format!("{} {}", grouped(catalog.rows.len()), s.results),
                true,
            );
        } else {
            let indexed: usize = catalog.volumes.values().map(|v| v.index().count()).sum();
            let summary = if let Some(disk) = &model.disk
                && let Some(index) = catalog.index(disk.volume)
            {
                format!(
                    "{} {} · {}",
                    grouped(indexed),
                    s.indexed_items,
                    bytes(index.allocated(fs_index::EntryId::ROOT))
                )
            } else {
                format!("{} {}", grouped(indexed), s.indexed_items)
            };
            c::caption(ui, summary, true);
        }
    }

    fn selected_path_bar(
        &self,
        ui: &mut Ui,
        index: &fs_index::VolumeIndex,
        key: fs_index::GlobalEntryId,
        out: &mut Vec<Action>,
    ) {
        let s = self.s;
        let right_reserve = if self.panels.fda { 110. } else { 290. };
        let max_w = (ui.available_width() - right_reserve).max(140.);
        if self.split_path_bar {
            let ancestors = chain(index, key.entry);
            let labels: Vec<(String, bool)> = ancestors
                .iter()
                .enumerate()
                .map(|(idx, &id)| {
                    let label = if idx == 0 {
                        index.volume.mount.display().to_string()
                    } else {
                        name(index, id).into_owned()
                    };
                    (label, index.is_dir(id))
                })
                .collect();
            let refs: Vec<(&str, bool)> = labels
                .iter()
                .map(|(label, is_dir)| (label.as_str(), *is_dir))
                .collect();
            if let Some(clicked) = c::path_breadcrumbs(ui, &refs, max_w, s.jump_folder_tip) {
                out.push(Action::Browse(Op::JumpFolder(
                    key.volume,
                    ancestors[clicked],
                )));
            }
        } else {
            let full = path(index, key.entry).display().to_string();
            let kind = if index.is_dir(key.entry) {
                Icon::Folder
            } else {
                Icon::File
            };
            let btn = c::status_path_button(ui, kind, &full, max_w);
            if c::tooltip(btn, format!("{full}\n{}", s.copy_path_tip)).clicked() {
                out.push(Action::CopyText(full));
            }
        }
        c::caption(ui, format!("· {}", bytes(index.allocated(key.entry))), true);
    }

    pub fn draw(&self, ctx: &Context, inset: f32, state: &mut Settings) -> Vec<Action> {
        let l = look(ctx);
        let s = self.s;
        let mut out = vec![];
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                ui_kit::layers::backdrop(ui);
                let bounds = ui.max_rect().shrink(l.margin);
                if !bounds.is_positive() {
                    return;
                }
                let (top, rest) = bounds.split_top_bottom_at_y(bounds.top() + theme::BAR);
                let (middle, bottom) = rest.split_top_bottom_at_y(bounds.bottom() - theme::STATUS);
                let r = middle.shrink2(vec2(0., l.gap));
                if !r.is_positive() {
                    return;
                }
                let mut tiles = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(r)
                        .layout(Layout::top_down(Align::Min)),
                );
                if self.modal_open {
                    let opacity = tiles.opacity();
                    tiles.disable();
                    tiles.set_opacity(opacity);
                }
                let labels = Labels {
                    application: crate::NAME,
                    maximize: s.maximize,
                    restore: s.restore,
                    detach: s.detach,
                    dock: s.dock,
                    close: s.close,
                    empty: s.empty,
                };
                let intents = state.tiles.show(
                    &mut tiles,
                    labels,
                    |panel| panel.describe(s),
                    |panel| match panel {
                        Panel::Volumes | Panel::Inspector | Panel::Server => {
                            ui_kit::tokens::TilePadding::Panel
                        }
                        _ => ui_kit::tokens::TilePadding::Flush,
                    },
                    |panel, ui| {
                        if ui.ctx().viewport_id() != egui::ViewportId::ROOT {
                            out.extend(
                                crate::commands::pressed(ui.ctx(), self.table, false)
                                    .into_iter()
                                    .map(Action::Run),
                            );
                        }
                        let mut actions = vec![];
                        self.panels.show(panel, ui, &mut actions);
                        out.extend(actions.into_iter().map(Action::Browse));
                    },
                );
                out.extend(intents.into_iter().map(Action::Tile));
                for (id, r) in [("top", top), ("bottom", bottom)] {
                    ui_kit::layers::chrome(ctx, egui::Id::new(id), r, |ui| {
                        let mut strip = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt(id)
                                .max_rect(r)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        strip.set_clip_rect(r);
                        if self.modal_open {
                            let opacity = strip.opacity();
                            strip.disable();
                            strip.set_opacity(opacity);
                        }
                        if id == "top" {
                            self.bar(
                                &mut strip,
                                (inset - l.margin + theme::PAD).max(0.),
                                &state.tiles,
                                &mut out,
                            );
                        } else {
                            ui_kit::layers::retained(
                                &mut strip,
                                "status",
                                self.panels.catalog.is_some(),
                                |ui| self.status(ui, &state.tiles, &mut out),
                            );
                        }
                    });
                }
            });
        out
    }
}
