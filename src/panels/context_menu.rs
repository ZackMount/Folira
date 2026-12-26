use super::{View, events};
use crate::{
    browser::{Op, Stamp},
    commands::{Command, Panel},
};
use egui::{Context, Id, LayerId, Response, Ui};
use fs_index::GlobalEntryId as Key;
use std::path::PathBuf;
use ui_kit::components as c;

#[derive(Clone)]
pub(super) enum OpenContextTarget {
    File(Key, Stamp),
    Extension(Vec<u8>),
    Event(PathBuf),
}

#[derive(Clone)]
struct OpenContextMenu {
    popup_id: Id,
    layer_id: LayerId,
    last_pass: u64,
    target: OpenContextTarget,
}

fn open_menu_slot(ctx: &Context, panel: Panel) -> Id {
    Id::new(("panel-open-context-menu", ctx.viewport_id(), panel))
}

pub(super) use ui_kit::layers::context_menu as show_context_popup;

pub(super) fn record_context_menu(
    panel: Panel,
    res: &Response,
    open: bool,
    target: impl FnOnce() -> OpenContextTarget,
) {
    let ctx = &res.ctx;
    let slot = open_menu_slot(ctx, panel);
    let popup_id = egui::Popup::default_response_id(res);
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        if open {
            d.insert_temp(
                slot,
                OpenContextMenu {
                    popup_id,
                    layer_id: res.layer_id,
                    last_pass: pass,
                    target: target(),
                },
            );
        } else if d
            .get_temp::<OpenContextMenu>(slot)
            .is_some_and(|saved| saved.popup_id == popup_id)
        {
            d.remove::<OpenContextMenu>(slot);
        }
    });
}

fn reopen_context_popup(
    ctx: &Context,
    popup_id: Id,
    layer_id: LayerId,
    body: impl FnOnce(&mut Ui),
) -> bool {
    if !egui::Popup::is_id_open(ctx, popup_id) {
        return false;
    }
    let shown = ui_kit::layers::show_popup(
        egui::Popup::new(
            popup_id,
            ctx.clone(),
            egui::PopupAnchor::PointerFixed,
            layer_id,
        )
        .kind(egui::PopupKind::Menu)
        .layout(egui::Layout::top_down_justified(egui::Align::Min))
        .style(egui::containers::menu::menu_style)
        .gap(0.0)
        .open_memory(None),
        body,
    );
    shown.is_some() && egui::Popup::is_id_open(ctx, popup_id)
}

impl View<'_> {
    pub(super) fn menu_trash_state(&self, key: Key) -> (bool, bool) {
        let Some(c) = self.catalog else {
            return (false, false);
        };
        let is_trashed = |k: Key| {
            c.live(k)
                && c.index(k.volume)
                    .is_some_and(|v| crate::browser::is_in_trash(v, k.entry))
        };
        if !self.model.selected.contains(key) || self.model.selected.len() <= 1 {
            let t = is_trashed(key);
            return (t, t);
        }
        self.model.selected.trash_state(c)
    }

    fn file_menu_body(&self, ui: &mut Ui, key: Key, out: &mut Vec<Op>) {
        let (any_trashed, all_trashed) = self.menu_trash_state(key);
        let menu_w = Command::FILE
            .into_iter()
            .filter(|&cmd| cmd != Command::RestoreFromTrash || any_trashed)
            .filter_map(|cmd| self.table.iter().find(|s| s.command == cmd))
            .map(|spec| {
                let label = if spec.command == Command::Trash && all_trashed {
                    self.strings.delete_permanently
                } else {
                    spec.label.as_str()
                };
                let lw = ui_kit::text::measure_line(
                    ui.ctx(),
                    label,
                    ui_kit::tokens::TextRole::Body,
                    false,
                )
                .width_pt
                .ceil();
                let hint = spec.hint("");
                let sw = if hint.is_empty() {
                    0.
                } else {
                    ui_kit::text::measure_line(
                        ui.ctx(),
                        &hint,
                        ui_kit::tokens::TextRole::MonoSmall,
                        false,
                    )
                    .width_pt
                    .ceil()
                        + 14.
                };
                46. + lw + sw
            })
            .fold(228_f32, f32::max)
            .min(360.);
        ui.set_width(menu_w);
        ui.spacing_mut().item_spacing.y = 2.;
        for cmd in Command::FILE {
            if cmd == Command::Analyze {
                self.navigation_items(ui, key, out);
            }
            if cmd == Command::RestoreFromTrash && !any_trashed {
                continue;
            }
            let spec = self
                .table
                .iter()
                .find(|s| s.command == cmd)
                .expect("file command");
            let trash_divider = if any_trashed {
                cmd == Command::RestoreFromTrash
            } else {
                cmd == Command::Trash
            };
            if matches!(cmd, Command::CopyFiles | Command::Analyze) || trash_divider {
                c::menu_divider(ui);
            }
            let glyph = match cmd {
                Command::OpenItem => Some(c::Icon::ExternalLink),
                Command::QuickLook => Some(c::Icon::Search),
                Command::Reveal => Some(c::Icon::Folder),
                Command::CopyFiles | Command::CopyPaths => Some(c::Icon::Copy),
                Command::CutFiles => Some(c::Icon::Cut),
                Command::PasteFiles => Some(c::Icon::Paste),
                Command::Analyze => Some(c::Icon::Grid),
                Command::ShareFolder => Some(c::Icon::Share),
                Command::Exclude => Some(c::Icon::Exclude),
                Command::RestoreFromTrash => Some(c::Icon::PutBack),
                Command::Trash => Some(c::Icon::Trash),
                _ => None,
            };
            let label = if cmd == Command::Trash && all_trashed {
                self.strings.delete_permanently
            } else {
                spec.label.as_str()
            };
            let hint = spec.hint("");
            let enabled = cmd != Command::PasteFiles || (self.can_paste_files && !all_trashed);
            if c::menu_item(
                ui,
                label,
                c::MenuItemSpec {
                    icon: glyph,
                    shortcut: (!hint.is_empty()).then_some(hint.as_str()),
                    danger: cmd == Command::Trash,
                    enabled,
                    ..c::MenuItemSpec::default()
                },
            )
            .clicked()
            {
                out.push(Op::Context(key, cmd));
                ui.close();
            }
        }
    }

    fn navigation_items(&self, ui: &mut Ui, key: Key, out: &mut Vec<Op>) {
        use crate::commands::SearchTool as T;
        let Some(c) = self.catalog.filter(|c| c.live(key)) else {
            return;
        };
        let dir = c.volumes[&key.volume].index().is_dir(key.entry);
        c::menu_divider(ui);
        for (tool, icon) in [
            (T::Inside, c::Icon::Search),
            (T::Browse, c::Icon::Folder),
            (T::Locate, c::Icon::Target),
            (T::Exact, c::Icon::File),
        ] {
            if !dir && matches!(tool, T::Inside | T::Browse) {
                continue;
            }
            let cmd = Command::SearchTool(tool);
            let Some(spec) = crate::commands::spec_for(self.table, cmd) else {
                continue;
            };
            let hint = spec.hint("");
            if c::menu_item(
                ui,
                &spec.label,
                c::MenuItemSpec {
                    icon: Some(icon),
                    shortcut: Some(&hint),
                    ..Default::default()
                },
            )
            .clicked()
            {
                out.push(Op::Context(key, cmd));
                ui.close();
            }
        }
    }

    fn extension_menu_body(&self, ui: &mut Ui, id: &[u8], out: &mut Vec<Op>) {
        let label_w = ui_kit::text::measure_line(
            ui.ctx(),
            self.strings.find_ext,
            ui_kit::tokens::TextRole::Body,
            false,
        )
        .width_pt
        .ceil();
        ui.set_width((label_w + 48.).clamp(216., 340.));
        ui.spacing_mut().item_spacing.y = 2.;
        if c::menu_item(
            ui,
            self.strings.find_ext,
            c::MenuItemSpec {
                icon: Some(c::Icon::Search),
                ..Default::default()
            },
        )
        .clicked()
        {
            out.push(crate::app::search::Action::FindExtension(id.to_vec()).op());
            ui.close();
        }
    }

    pub(super) fn menu(&self, panel: Panel, res: &Response, key: Key, out: &mut Vec<Op>) {
        let open = show_context_popup(res, |ui| {
            // Repainting a recycled row must not give its new occupant the old popup.
            let slot = open_menu_slot(ui.ctx(), panel);
            if !res.secondary_clicked()
                && let Some(saved) = ui.ctx().data(|d| d.get_temp::<OpenContextMenu>(slot))
                && saved.popup_id == egui::Popup::default_response_id(res)
                && let OpenContextTarget::File(previous, stamp) = saved.target
                && (previous != key || !self.menu_current(previous, stamp))
            {
                ui.close();
                return;
            }
            self.file_menu_body(ui, key, out);
        });
        record_context_menu(panel, res, open, || {
            let index = self.catalog.expect("published row").volumes[&key.volume].index();
            OpenContextTarget::File(key, Stamp::new(index, key.entry))
        });
    }

    fn menu_current(&self, key: Key, stamp: Stamp) -> bool {
        self.catalog
            .and_then(|c| c.index(key.volume))
            .is_some_and(|v| stamp.current(v))
    }

    pub(super) fn extension_menu(&self, res: &Response, id: &[u8], out: &mut Vec<Op>) {
        let open = show_context_popup(res, |ui| self.extension_menu_body(ui, id, out));
        record_context_menu(Panel::Extensions, res, open, || {
            OpenContextTarget::Extension(id.to_vec())
        });
    }

    pub(super) fn keep_open_menu(&self, ctx: &Context, panel: Panel, out: &mut Vec<Op>) {
        let slot = open_menu_slot(ctx, panel);
        let Some(mut saved) = ctx.data(|d| d.get_temp::<OpenContextMenu>(slot)) else {
            return;
        };
        let pass = ctx.cumulative_pass_nr();
        if saved.last_pass == pass {
            return;
        }
        let still_open = match &saved.target {
            OpenContextTarget::File(key, stamp)
                if self.catalog.is_some() && !self.menu_current(*key, *stamp) =>
            {
                egui::Popup::close_id(ctx, saved.popup_id);
                false
            }
            OpenContextTarget::File(key, _) => {
                reopen_context_popup(ctx, saved.popup_id, saved.layer_id, |ui| {
                    // Lock contention is temporary. Keep the popup in place until
                    // we can verify that it still belongs to the same file.
                    if self.catalog.is_none() {
                        ui.disable();
                    }
                    self.file_menu_body(ui, *key, out);
                })
            }
            OpenContextTarget::Extension(id) => {
                reopen_context_popup(ctx, saved.popup_id, saved.layer_id, |ui| {
                    self.extension_menu_body(ui, id, out);
                })
            }
            OpenContextTarget::Event(path) => {
                reopen_context_popup(ctx, saved.popup_id, saved.layer_id, |ui| {
                    events::menu_body(ui, self.events.strings, path, out);
                })
            }
        };
        ctx.data_mut(|d| {
            if still_open {
                saved.last_pass = pass;
                d.insert_temp(slot, saved);
            } else {
                d.remove::<OpenContextMenu>(slot);
            }
        });
    }

    pub(super) fn select(
        &self,
        panel: Panel,
        res: &Response,
        key: Key,
        row: Option<usize>,
        reveal_in_tree: bool,
        out: &mut Vec<Op>,
    ) {
        if res.secondary_clicked() && !self.model.selected.contains(key) {
            // Keep secondary-click selection lightweight (no async Disk Tree reveal/rebuild)
            // so opening a context menu never races with projection updates.
            out.push(Op::Select(key, row, egui::Modifiers::NONE, false));
        }
        if res.clicked() {
            out.push(Op::Select(
                key,
                row,
                res.ctx.input(|i| i.modifiers),
                reveal_in_tree,
            ));
        }
        self.menu(panel, res, key, out);
    }
}
