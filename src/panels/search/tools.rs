use super::{Op, View, focused};
use crate::{
    app::{
        navigation::SearchFocus,
        search::{
            Action,
            advanced::labels::{Chips, chips},
            disk_location, extension_label, filter_name, scope_name,
        },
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

fn popup(ui: &Ui, res: &Response, keyboard: bool, body: impl FnOnce(&mut Ui)) {
    let id = egui::Popup::default_response_id(res);
    if keyboard {
        egui::Popup::open_id(ui.ctx(), id);
    }
    let width = 320_f32.min(ui.ctx().content_rect().width() - 32.).max(120.);
    ui_kit::layers::show_popup(
        egui::Popup::menu(res)
            .width(width)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
        |ui| {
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
        },
    );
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
    let selected = view.library.and_then(|l| l.selected(state));
    let active = state
        .filter
        .as_ref()
        .or(selected)
        .filter(|f| f.id != FilterId::All);
    let saved = state.filter.is_some() && view.library.is_some() && selected.is_none();
    let conditions = (!state.conditions().is_empty()).then(|| chips(state, s));
    let label = active.map_or(s.all_types, |f| filter_name(f, s));
    let count = conditions.as_ref().map(|c| c.count);
    let controls = (&state.scope, active, &state.extension, saved, count);
    let height = (ui_kit::text::line_height(ui.ctx(), theme::TextRole::Body, false).ceil() + 10.)
        .max(theme::BUTTON);
    ui.spacing_mut().interact_size.y = height;
    c::animated_inline(ui, "search-tools", controls, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(Space::XS, Space::SM);
            // Reserve each clear button before capping the two selectors.
            // Narrow tiles collapse labels before breaking a control pair.
            let clears = u8::from(state.scope != Scope::Global) + u8::from(active.is_some());
            let available = width - Space::XS - f32::from(clears) * (theme::BUTTON + Space::XS);
            let cap = (width * 0.28)
                .clamp(110., 260.)
                .min((available * 0.5).floor());
            scope_button(view, ui, out, cap);
            let res = c::option_button(ui, Icon::Filter, label, active.is_some(), cap.min(188.));
            let res = c::tooltip(res, active.map_or(s.presets, |f| f.expression.as_str()));
            filter_menu(ui, &res, view, selected.map(|f| f.id), out);
            if let Some(f) = active {
                if c::icon_button(ui, Icon::Close, s.all_types, false).clicked() {
                    out.push(Action::Filter(FilterId::All).op());
                }
                if saved {
                    c::badge(ui, s.saved_filter, Tone::Warning);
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
            if ui.available_size_before_wrap().x < theme::BUTTON * 2. + Space::XS {
                super::next_toolbar_row(ui, theme::BUTTON);
            }
            advanced_button(view, ui, out, count);
            action_buttons(view, ui, out);
        });
    });
    // The type selector already shows and clears a matching single category.
    let standalone = state.advanced.is_empty() || state.filter.is_none();
    let visible = conditions.as_deref().filter(|values| {
        !(standalone
            && active.is_some()
            && matches!(&values.items[..], [(_, item)] if item == label))
    });
    advanced_chips(view, ui, out, visible);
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
fn filter_menu(
    ui: &mut Ui,
    button: &Response,
    view: &View<'_>,
    active: Option<FilterId>,
    out: &mut Vec<Op>,
) {
    let items = view
        .library
        .map_or(&[][..], crate::unified::Library::filters);
    let s = view.strings;
    let (choice, _) = c::select_popup(
        ui,
        button,
        egui::Popup::default_response_id(button),
        focused(view, ui, button, 6),
        (!items.is_empty()).then_some(items.len()),
        || {
            items
                .iter()
                .map(|f| (Some(f.id), filter_name(f, s), Some(Some(f.id) == active)))
                .chain(std::iter::once((None, s.manage_filters, None)))
                .collect()
        },
    );
    if let Some(chosen) = choice {
        out.push(match chosen {
            Some(id) => Action::Filter(id).op(),
            None => Op::Run(Command::SearchTool(Tool::Filters)),
        });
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

pub(super) fn footer(ui: &mut Ui, s: &crate::i18n::Strings, report: &crate::unified::Stats) {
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

const ADVANCED_SLOT: u8 = 7;
const MORE_SLOT: u8 = 8;
const EXPORT_SLOT: u8 = 11;
const LAST_SLOT: &str = "search-action-last-slot";

pub(crate) fn last_filter_slot(ctx: &egui::Context) -> u8 {
    ctx.data(|d| d.get_temp::<u8>(egui::Id::new(LAST_SLOT)))
        .unwrap_or(EXPORT_SLOT)
}

fn action_spec(icon: Icon) -> c::ButtonSpec<'static> {
    c::ButtonSpec {
        variant: c::Variant::Ghost,
        size: c::Size::Sm,
        icon: Some(icon),
        ..Default::default()
    }
}

fn action_buttons(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let s = view.strings;
    let width = ui.available_size_before_wrap().x;
    let icons = theme::BUTTON * 4. + 3. * Space::XS;
    let compact = width < icons;
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            egui::Id::new(LAST_SLOT),
            if compact { MORE_SLOT } else { EXPORT_SLOT },
        );
    });
    if compact {
        ui.add_space((width - theme::BUTTON).max(0.));
        let more = c::icon_button(ui, Icon::More, s.search_library, false);
        let active = focused(view, ui, &more, MORE_SLOT);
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
    let full = action_spec(Icon::History).width(ui.ctx(), s.recent_searches)
        + action_spec(Icon::Bookmark).width(ui.ctx(), s.bookmarks)
        + 2. * theme::BUTTON
        + 3. * Space::XS;
    let expanded = width >= full;
    ui.add_space(width - if expanded { full } else { icons });
    for (slot, tool, icon) in [
        (8, Tool::History, Icon::History),
        (9, Tool::Bookmarks, Icon::Bookmark),
        (10, Tool::Save, Icon::BookmarkAdd),
    ] {
        let label = tool.label(s);
        let res = if expanded && tool != Tool::Save {
            c::button(ui, label, action_spec(icon))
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

fn advanced_button(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>, count: Option<usize>) {
    let s = view.strings;
    let label = if let Some(count) = count {
        format!("{} · {count}", s.advanced_search)
    } else {
        s.advanced_search.into()
    };
    let full = ui.available_size_before_wrap().x
        >= action_spec(Icon::Sliders).width(ui.ctx(), &label) + Space::XS + theme::BUTTON;
    let res = if full {
        let mut spec = action_spec(Icon::Sliders);
        if count.is_some() {
            spec.variant = c::Variant::Secondary;
        }
        c::button(ui, &label, spec)
    } else {
        c::icon_button(ui, Icon::Sliders, &label, count.is_some())
    };
    if focused(view, ui, &res, ADVANCED_SLOT) || res.clicked() {
        out.push(Op::Run(Command::SearchTool(Tool::Advanced)));
    }
}

fn advanced_chips(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>, values: Option<&Chips>) {
    let Some(values) = values else {
        c::badge_strip(ui, "advanced-strip", &[], true, |_, _, _, _| {});
        return;
    };
    let limit = if ui.available_width() < 400. { 1 } else { 3 };
    let first = last_filter_slot(ui.ctx()) + 1;
    let mut items: Vec<_> = values
        .items
        .iter()
        .take(limit)
        .map(|(_, label)| c::BadgeItem::Removable(label))
        .collect();
    let overflow;
    if values.items.len() > limit {
        overflow = format!("+{}", values.items.len() - limit);
        items.push(c::BadgeItem::More(&overflow));
    }
    if values.items.len() > 1 {
        items.push(c::BadgeItem::Clear(view.strings.adv_discard));
    }
    let last = first - 1 + items.len() as u8;
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(LAST_SLOT), last));
    c::badge_strip(ui, "advanced-strip", &items, true, |ui, i, res, remove| {
        let slot = first + i as u8;
        let activate = focused(view, ui, res, slot) || res.clicked();
        match items[i] {
            c::BadgeItem::Removable(_) => {
                let id = values.items[i].0;
                #[cfg(test)]
                ui.ctx().data_mut(|d| {
                    d.insert_temp(egui::Id::new(("chip-rect", id)), res.rect);
                });
                let delete = view.focus.active_panel == Some(Panel::Search)
                    && view.focus.search == SearchFocus::Filter(slot)
                    && ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
                            || input.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                    });
                if delete || remove {
                    out.push(Action::DeleteAdvanced(id).op());
                } else if activate {
                    out.push(Action::EditAdvanced(id).op());
                }
            }
            c::BadgeItem::More(_) if activate => {
                out.push(Op::Run(Command::SearchTool(Tool::Advanced)));
            }
            c::BadgeItem::Clear(_) if activate => out.push(Action::ClearAdvanced.op()),
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests;
