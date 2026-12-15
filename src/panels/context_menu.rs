use super::{View, events};
use crate::{
    browser::Op,
    commands::{Command, Panel},
};
use egui::{Context, Id, LayerId, Response, Ui};
use fs_index::GlobalEntryId as Key;
use std::path::PathBuf;
use ui_kit::components as c;

#[derive(Clone)]
pub(super) enum OpenContextTarget {
    File(Key),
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

pub(super) fn show_context_popup(res: &Response, body: impl FnOnce(&mut Ui)) -> bool {
    let popup_id = egui::Popup::default_response_id(res);
    let mut popup = egui::Popup::context_menu(res);
    if res.secondary_clicked() {
        // Re-right-clicking the same interactive surface (e.g. another Treemap block) should
        // re-anchor and keep the menu open rather than letting CloseOnClick toggle it shut.
        popup = popup.close_behavior(egui::PopupCloseBehavior::IgnoreClicks);
        ui_kit::layers::animate_popup::<()>(&res.ctx, popup_id, None);
    }
    let shown = popup.show(body);
    ui_kit::layers::animate_popup(&res.ctx, popup_id, shown.as_ref());
    shown.is_some() && res.context_menu_opened()
}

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
        ui_kit::layers::animate_popup::<()>(ctx, popup_id, None);
        return false;
    }
    let shown = egui::Popup::new(
        popup_id,
        ctx.clone(),
        egui::PopupAnchor::PointerFixed,
        layer_id,
    )
    .kind(egui::PopupKind::Menu)
    .layout(egui::Layout::top_down_justified(egui::Align::Min))
    .style(egui::containers::menu::menu_style)
    .gap(0.0)
    .open_memory(None)
    .show(body);
    ui_kit::layers::animate_popup(ctx, popup_id, shown.as_ref());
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
        let sample = self.model.selected.collect_keys_limit(c, 256);
        if sample.is_empty() {
            let t = is_trashed(key);
            return (t, t);
        }
        let mut any = false;
        let mut all = true;
        for k in sample {
            if is_trashed(k) {
                any = true;
            } else {
                all = false;
            }
        }
        (any, all)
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
        let open = show_context_popup(res, |ui| self.file_menu_body(ui, key, out));
        record_context_menu(panel, res, open, || OpenContextTarget::File(key));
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
            OpenContextTarget::File(key) => {
                reopen_context_popup(ctx, saved.popup_id, saved.layer_id, |ui| {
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
