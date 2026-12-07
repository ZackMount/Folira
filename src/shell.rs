mod bar;

use crate::{
    browser::{Op, bytes, chain, grouped, name, path},
    commands::{Command, Panel, Spec},
    i18n::Strings,
    panels,
    preferences::Settings,
};
use egui::{Align, Context, Layout, Ui, vec2};
use ui_kit::{
    components::{self as c, Icon},
    theme::{self, look},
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
        if model.selected.len() == 1
            && let Some(key) = model.selected.primary
            && let Some(index) = catalog.index(key.volume)
            && catalog.live(key)
        {
            self.selected_path_bar(ui, index, key, out);
            return;
        }
        if !model.selected.is_empty() {
            c::caption(
                ui,
                format!(
                    "{} {} · {}",
                    grouped(model.selected.len()),
                    s.selected,
                    bytes(model.selected.allocated_bytes())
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
        } else if let Some(disk) = &model.disk
            && disk.root.id != fs_index::EntryId::ROOT
            && let Some(index) = catalog.index(disk.volume)
            && disk.root.current(index)
        {
            self.selected_path_bar(
                ui,
                index,
                fs_index::GlobalEntryId {
                    volume: disk.volume,
                    entry: disk.root.id,
                },
                out,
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
        c::status_trailing_mono(ui, format!("· {}", bytes(index.allocated(key.entry))));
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
