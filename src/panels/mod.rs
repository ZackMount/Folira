mod disk_tree;
pub mod events;
mod extensions;
mod http_panel;
mod inspector;
mod search;
pub(crate) mod treemap;
mod volumes;
use crate::{
    browser::{Model, Op},
    commands::{Command, Panel, Spec},
    engine::Catalog,
    i18n::Strings,
};
use egui::{Id, Rect, Response, Ui};
use fs_index::GlobalEntryId as Key;
use std::sync::atomic::Ordering::Relaxed;
use ui_kit::components as c;

pub struct View<'a> {
    pub sharing: &'a crate::app::sharing::Sharing,
    pub events: events::View<'a>,
    pub model: &'a Model,
    pub widths: [f32; 6],
    pub catalog: Option<&'a Catalog>,
    pub strings: &'static Strings,
    pub table: &'a [Spec],
    pub fda: bool,
}
impl View<'_> {
    pub fn scanning_count(&self) -> Option<usize> {
        let mut active = false;
        let mut total = 0usize;
        for card in self.model.cards.values() {
            if let Some(progress) = &card.progress {
                active = true;
                total += progress.files_scanned.load(Relaxed) as usize;
            }
        }
        active.then_some(total)
    }

    pub fn show(&self, panel: Panel, ui: &mut Ui, out: &mut Vec<Op>) {
        match panel {
            Panel::Search => search::show(self, ui, out),
            Panel::Server => http_panel::server(self, ui, out),
            Panel::Transfers => http_panel::log(self, ui, out),
            Panel::Events => {
                ui_kit::layers::retained(ui, panel, self.events.store.is_some(), |ui| {
                    self.events.show(ui, out);
                });
            }
            Panel::Inspector => ui_kit::layers::retained(ui, panel, self.catalog.is_some(), |ui| {
                inspector::show(self, ui, out);
            }),
            Panel::Volumes => ui_kit::layers::retained(ui, panel, self.catalog.is_some(), |ui| {
                volumes::show(self, ui, out);
            }),
            Panel::Tree | Panel::Extensions | Panel::Map => self.disk_panel(panel, ui, out),
        }
    }
    fn disk_panel(&self, panel: Panel, ui: &mut Ui, out: &mut Vec<Op>) {
        if let Some(request) = &self.model.disk {
            if panel == Panel::Map {
                let size = ui.available_size();
                if size.min_elem() >= 2. && size != request.size {
                    out.push(Op::MapSize(size));
                }
            }
        } else if self.scanning_count().is_some() {
            c::empty_state(
                ui,
                c::Icon::HardDrive,
                self.strings.indexing_title,
                self.strings.indexing_hint,
                None,
            );
            return;
        } else if self.catalog.is_some() {
            c::empty_state(ui, c::Icon::HardDrive, self.strings.no_volume, "", None);
            return;
        }
        let ready = self.disk_ready();
        ui_kit::layers::retained(ui, panel, ready, |ui| {
            if !ready {
                let hint = if self.scanning_count().is_some() {
                    self.strings.indexing_hint
                } else {
                    self.strings.updating
                };
                c::empty_state(
                    ui,
                    c::Icon::HardDrive,
                    self.strings.indexing_title,
                    hint,
                    None,
                );
                return;
            }
            match panel {
                Panel::Tree => disk_tree::show(self, ui, out),
                Panel::Extensions => extensions::show(self, ui, out),
                Panel::Map => treemap::show(self, ui, out),
                _ => unreachable!("disk panels only"),
            }
        });
    }
    fn menu(&self, res: &Response, key: Key, out: &mut Vec<Op>) {
        res.context_menu(|ui| {
            ui.set_width(228.);
            ui.spacing_mut().item_spacing.y = 2.;
            for cmd in Command::FILE {
                let spec = self
                    .table
                    .iter()
                    .find(|s| s.command == cmd)
                    .expect("file command");
                if cmd == Command::Trash {
                    c::menu_divider(ui);
                }
                let glyph = match cmd {
                    Command::OpenItem => Some(c::Icon::ExternalLink),
                    Command::QuickLook => Some(c::Icon::Search),
                    Command::Reveal => Some(c::Icon::Folder),
                    Command::CopyFiles | Command::CopyPaths => Some(c::Icon::Copy),
                    Command::Analyze => Some(c::Icon::Grid),
                    Command::ShareFolder => Some(c::Icon::Share),
                    Command::Trash => Some(c::Icon::Trash),
                    _ => None,
                };
                let hint = spec.hint("");
                if c::menu_item(
                    ui,
                    &spec.label,
                    c::MenuItemSpec {
                        icon: glyph,
                        shortcut: (!hint.is_empty()).then_some(hint.as_str()),
                        danger: cmd == Command::Trash,
                        enabled: true,
                    },
                )
                .clicked()
                {
                    out.push(Op::Context(key, cmd));
                    ui.close();
                }
            }
        });
    }
    fn select(
        &self,
        ui: &Ui,
        res: &Response,
        key: Key,
        row: Option<usize>,
        reveal_in_tree: bool,
        out: &mut Vec<Op>,
    ) {
        if res.secondary_clicked() && !self.model.selected.items.contains_key(&key) {
            out.push(Op::Select(key, row, egui::Modifiers::NONE, reveal_in_tree));
        }
        if res.clicked() {
            out.push(Op::Select(
                key,
                row,
                ui.input(|i| i.modifiers),
                reveal_in_tree,
            ));
        }
        self.menu(res, key, out);
    }
}
use c::table_cell as cell;
fn row_bg(ui: &Ui, r: Rect, i: usize, selected: bool, hovered: bool) {
    c::table_row(ui, r, i, hovered, selected);
}
fn percentage(ui: &Ui, id: Id, rect: Rect, ratio: f32) {
    let p = ui_kit::tokens::palette(ui.ctx());
    let text = if ratio >= 1. {
        "100%".to_owned()
    } else {
        format!("{:.1}%", ratio * 100.)
    };
    let (track, value) = rect.split_left_right_at_x((rect.right() - 52.).max(rect.left()));
    if track.width() > 16. {
        c::share_at_animated(
            ui,
            id,
            track.shrink2(egui::vec2(4., (track.height() - 8.) / 2.)),
            ratio,
            None,
        );
    }
    c::compact_cell(ui, value, &text, p.text, true);
}
impl View<'_> {
    fn disk_ready(&self) -> bool {
        let (Some(c), Some(d)) = (self.catalog, &self.model.disk) else {
            return false;
        };
        c.index(d.volume).is_some_and(|v| c.disk.matches(v, d))
    }
}
