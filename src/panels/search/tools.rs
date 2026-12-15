use super::{Op, View};
use crate::{
    app::{
        navigation::SearchFocus,
        search::{Action, disk_location, extension_label, filter_name, scope_name},
    },
    browser::{bytes, grouped},
    commands::{Command, Panel, SearchTool as Tool},
    unified::{Depth, FilterId, Location, Root, Scope, SearchState},
};
use egui::{Response, Ui};
use ui_kit::{
    components::{self as c, Icon},
    theme::{self, Space, Tone, palette},
};

fn focused(view: &View<'_>, ui: &Ui, res: &Response, slot: u8) -> bool {
    let focus = view.focus.active_panel == Some(Panel::Search)
        && view.focus.search == SearchFocus::Filter(slot);
    c::paint_focus_ring_if(ui, res.rect, theme::Radius::CONTROL, focus);
    focus && view.focus.activate
}
fn popup(ui: &Ui, res: &Response, keyboard: bool, body: impl FnOnce(&mut Ui)) {
    let id = egui::Popup::default_response_id(res);
    if keyboard {
        egui::Popup::open_id(ui.ctx(), id);
    }
    let width = 320_f32.min(ui.ctx().content_rect().width() - 32.).max(120.);
    let shown = egui::Popup::menu(res)
        .width(width)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 2.;
            let height = (ui.ctx().content_rect().height() * 0.58).min(448.);
            egui::ScrollArea::vertical()
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Frame::NONE
                        .inner_margin(egui::Margin::same(theme::FOCUS_RING_BLEED as i8))
                        .show(ui, body);
                });
        });
    ui_kit::layers::animate_popup(ui.ctx(), id, shown.as_ref());
}
fn menu(ui: &mut Ui, icon: Icon, label: &str, checked: Option<bool>) -> bool {
    let res = c::menu_item(
        ui,
        label,
        c::MenuItemSpec {
            icon: Some(icon),
            checked,
            ..Default::default()
        },
    );
    if res.clicked() {
        ui.close();
        true
    } else {
        false
    }
}
pub(super) fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let model = view.model;
    let s = view.strings;
    let state = &model.filter.state;
    let width = ui.available_width();
    let controls = (
        &state.scope,
        &state.filter,
        &state.extension,
        view.library.is_some_and(|l| {
            state
                .filter
                .as_ref()
                .is_some_and(|f| !l.filters().contains(f))
        }),
    );
    c::animated_inline(ui, "search-tools", controls, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::splat(Space::XS);
            let cap = if width < 310. {
                (width * 0.45).clamp(26., 136.)
            } else {
                (width * 0.28).clamp(94., 260.)
            };
            scope_button(view, ui, out, cap);
            let label = state
                .filter
                .as_ref()
                .map_or(s.all_types, |f| filter_name(f, s));
            let res = c::option_button(
                ui,
                Icon::Filter,
                label,
                state.filter.is_some(),
                cap.min(188.),
            );
            let res = c::tooltip(
                res,
                state
                    .filter
                    .as_ref()
                    .map_or(s.filter_library, |f| f.expression.as_str()),
            );
            popup(ui, &res, focused(view, ui, &res, 6), |ui| {
                filters(view, ui, out);
            });
            if let Some(f) = &state.filter {
                if view.library.is_some_and(|l| !l.filters().contains(f)) {
                    c::badge(ui, s.saved_filter, Tone::Warning);
                }
                if c::icon_button(ui, Icon::Close, s.all_types, false).clicked() {
                    out.push(Action::Filter(FilterId::All).op());
                }
                if f.expression.is_empty() {
                    c::badge(ui, s.all, Tone::Neutral);
                }
            }
            if let Some(e) = &state.extension {
                let ext = c::badge_button(
                    ui,
                    extension_label(&e.value, s),
                    Some(Icon::Close),
                    Tone::Info,
                );
                if c::tooltip(ext, s.search_clear).clicked() {
                    out.push(Action::ClearExtension.op());
                }
            }
            action_buttons(view, ui, out);
        });
    });
    if let Some(target) = &model.insights.outside {
        ui.horizontal_wrapped(|ui| {
            c::badge(ui, s.outside_results, Tone::Warning);
            if c::secondary(ui, s.exact_search).clicked() {
                out.push(Action::Apply(SearchState::exact(target.clone())).op());
            }
            if c::icon_button(ui, Icon::Close, s.close_io, false).clicked() {
                out.push(Action::CloseOutside.op());
            }
        });
    }
    if let Some(error) = model.insights.error.as_ref() {
        c::colored_label(
            ui,
            palette(ui.ctx()).red,
            crate::app::search::error_text(error, s),
        );
    }
}
fn scope_button(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>, cap: f32) {
    let s = view.strings;
    let state = &view.model.filter.state;
    let scoped = state.scope != Scope::Global;
    let res = c::option_button(
        ui,
        match state.scope {
            Scope::Global => Icon::Globe,
            Scope::Volumes(_) => Icon::HardDrive,
            Scope::Folder(..) => Icon::Folder,
            Scope::Exact(_) => Icon::Target,
        },
        &scope_name(&state.scope, s, false),
        scoped,
        cap,
    );
    let res = c::tooltip(
        res,
        format!("{} · {}", s.scope_label, scope_name(&state.scope, s, true)),
    );
    popup(ui, &res, focused(view, ui, &res, 5), |ui| {
        scope_menu(view, ui, out);
    });
    if scoped && c::icon_button(ui, Icon::Close, s.everywhere, false).clicked() {
        out.push(Action::Scope(Scope::Global).op());
    }
}
fn filters(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let s = view.strings;
    let current = view
        .model
        .filter
        .state
        .filter
        .as_ref()
        .map_or(FilterId::All, |f| f.id);
    if let Some(library) = view.library {
        for f in library.filters() {
            let icon = match f.id {
                FilterId::Folders => Icon::Folder,
                FilterId::Applications => Icon::Grid,
                _ => Icon::Filter,
            };
            if menu(ui, icon, filter_name(f, s), Some(f.id == current)) {
                out.push(Action::Filter(f.id).op());
            }
        }
        c::menu_divider(ui);
    }
    if menu(ui, Icon::Settings, s.manage_filters, None) {
        out.push(Op::Run(Command::SearchTool(Tool::Filters)));
    }
}
fn scope_menu(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let model = view.model;
    let s = view.strings;
    let scope = &model.filter.state.scope;
    if menu(ui, Icon::Globe, s.everywhere, Some(*scope == Scope::Global)) {
        out.push(Action::Scope(Scope::Global).op());
    }
    if let Some(c) = view.catalog {
        c::menu_divider(ui);
        for (&id, l) in &c.volumes {
            if !model.filter.enabled.contains(&id) {
                continue;
            }
            let v = l.index();
            let root = Root::capture(v);
            let mut roots = if let Scope::Volumes(active) = scope {
                active.clone()
            } else {
                Vec::new()
            };
            let selected = roots.contains(&root);
            let label = &v.volume.name;
            let res = c::menu_item(
                ui,
                label,
                c::MenuItemSpec {
                    checked: Some(selected),
                    icon: Some(Icon::HardDrive),
                    ..Default::default()
                },
            );
            if c::tooltip(res, v.volume.mount.display().to_string()).clicked() {
                if selected {
                    roots.retain(|r| *r != root);
                } else {
                    roots.push(root);
                }
                out.push(
                    Action::Scope(if roots.is_empty() {
                        Scope::Global
                    } else {
                        Scope::Volumes(roots)
                    })
                    .op(),
                );
            }
        }
        c::menu_divider(ui);
        let selected = model
            .selected
            .primary_current(c)
            .filter(|key| c.volumes[&key.volume].index().is_dir(key.entry))
            .map(|k| Location::at(c.volumes[&k.volume].index(), k.entry));
        let active = if let Scope::Folder(l, _) = scope {
            Some(l.clone())
        } else {
            None
        };
        let mut folders = Vec::new();
        for loc in [active, selected, disk_location(model, c)]
            .into_iter()
            .flatten()
        {
            if folders.contains(&loc) {
                continue;
            }
            c::tooltip(
                c::truncate_label(
                    ui,
                    loc.display_path().display().to_string(),
                    palette(ui.ctx()).subtext,
                ),
                loc.display_path().display().to_string(),
            );
            for (depth, label) in [
                (Depth::Recursive, s.recursive),
                (Depth::Children, s.direct_only),
            ] {
                let next = Scope::Folder(loc.clone(), depth);
                if menu(ui, Icon::Folder, label, Some(scope == &next)) {
                    out.push(Action::Scope(next).op());
                }
            }
            folders.push(loc);
        }
    }
    c::menu_divider(ui);
    if menu(ui, Icon::Folder, s.exclusions_choose_folder, None) {
        out.push(Op::Run(Command::SearchTool(Tool::Folder)));
    }
}

pub(super) fn footer(view: &View<'_>, ui: &mut Ui) {
    let s = view.strings;
    let Some(report) = view.model.insights.results() else {
        return;
    };
    let summary = report.summary;
    let n = summary.direct;
    let p = palette(ui.ctx());
    let text = format!(
        "{} {}   ·   {} {}   ·   {} {}   ·   {} {}",
        grouped(n.files as usize),
        s.files,
        grouped(summary.directories as usize),
        s.folders,
        bytes(n.logical),
        s.logical,
        bytes(n.allocated),
        s.allocated
    );
    ui.horizontal(|ui| {
        if report.snapshot.incomplete {
            c::badge(ui, s.partial_index, Tone::Warning);
        }
        c::tooltip(
            c::truncate_label(ui, &text, p.subtext),
            format!("{} · {text}", s.matched_files),
        );
    });
}

const MORE_SLOT: u8 = 7;
const EXPORT_SLOT: u8 = 10;
const LAST_SLOT: &str = "search-action-last-slot";

pub(crate) fn last_filter_slot(ctx: &egui::Context) -> u8 {
    ctx.data(|d| d.get_temp::<u8>(egui::Id::new(LAST_SLOT)))
        .unwrap_or(EXPORT_SLOT)
}

fn action_buttons(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let s = view.strings;
    let width = ui.available_size_before_wrap().x;
    let compact = width < 126.;
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            egui::Id::new(LAST_SLOT),
            if compact { MORE_SLOT } else { EXPORT_SLOT },
        );
    });
    if compact {
        let more = c::icon_button(ui, Icon::More, s.search_library, false);
        let slot = if let SearchFocus::Filter(i @ MORE_SLOT..=EXPORT_SLOT) = view.focus.search {
            i
        } else {
            7
        };
        let active = focused(view, ui, &more, slot);
        popup(ui, &more, active, |ui| {
            for (tool, icon) in [
                (Tool::History, Icon::History),
                (Tool::Bookmarks, Icon::Bookmark),
                (Tool::Save, Icon::BookmarkAdd),
                (Tool::Export, Icon::Export),
            ] {
                if menu(ui, icon, tool.label(s), None) {
                    out.push(Op::Run(Command::SearchTool(tool)));
                }
            }
        });
        return;
    }
    let text_width = [s.recent_searches, s.bookmarks]
        .iter()
        .map(|label| {
            ui_kit::text::measure_line(ui.ctx(), label, theme::TextRole::Body, false)
                .width_pt
                .ceil()
        })
        .sum::<f32>();
    let expanded = width > text_width + 178.;
    let reserve = if expanded { text_width + 172. } else { 126. };
    if width > reserve {
        ui.add_space(width - reserve);
    }
    for (slot, tool, icon) in [
        (7, Tool::History, Icon::History),
        (8, Tool::Bookmarks, Icon::Bookmark),
        (9, Tool::Save, Icon::BookmarkAdd),
    ] {
        let label = tool.label(s);
        let res = if expanded && tool != Tool::Save {
            c::button(
                ui,
                label,
                c::ButtonSpec {
                    variant: c::Variant::Ghost,
                    size: c::Size::Sm,
                    icon: Some(icon),
                    ..Default::default()
                },
            )
        } else {
            c::icon_button(ui, icon, label, false)
        };
        if res.clicked() || focused(view, ui, &res, slot) {
            out.push(Op::Run(Command::SearchTool(tool)));
        }
    }
    let export = c::icon_button(ui, Icon::Export, s.export_list, false);
    if export.clicked() || focused(view, ui, &export, EXPORT_SLOT) {
        out.push(Action::Export(crate::app::search::ExportKind::Results).op());
    }
}
