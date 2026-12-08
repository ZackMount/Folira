use super::super::{View, search_lint};
use crate::{
    app::navigation::{SEARCH_INPUT_ID_KEY, SearchFocus},
    browser::Op,
    commands::Panel,
};
use egui::Ui;
use ui_kit::{
    components::{self as c, Icon, icon_button},
    theme,
};

fn trailing_filter_width(
    ctx: &egui::Context,
    model: &crate::browser::Model,
    strings: &crate::i18n::Strings,
) -> f32 {
    let pill_w = |text: &str, role: theme::TextRole, bold: bool| {
        ui_kit::text::measure_line(ctx, text, role, bold)
            .width_pt
            .ceil()
            + 18.
    };
    pill_w("Aa", theme::TextRole::Mono, model.filter.options.case)
        + pill_w(".*", theme::TextRole::Mono, model.filter.options.regex)
        + pill_w(
            strings.hide_folders,
            theme::TextRole::Body,
            model.filter.options.directories == Some(false),
        )
        + pill_w(
            strings.folders,
            theme::TextRole::Body,
            model.filter.options.directories == Some(true),
        )
        + theme::BUTTON
        + theme::Space::XS * 5.
        + 4.
}

pub(super) fn input(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let mut text = model.filter.text.clone();
    let report = search_lint::cached_lint(ui.ctx(), &text, model.filter.options);
    let highlights = search_lint::input_highlights(&report);
    let border_tone = search_lint::border_tone(&report);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = theme::Space::XS;
        let ctrl_h = (ui_kit::text::line_height(ui.ctx(), theme::TextRole::Body, true).ceil() + 8.)
            .max(theme::BUTTON);
        ui.spacing_mut().interact_size.y = ctrl_h;
        let avail = ui.available_width();
        let trailing_w = trailing_filter_width(ui.ctx(), model, strings);
        let width = (avail - trailing_w).max(avail.min(120.)).max(1.);
        let edit = c::text_input(
            ui,
            &mut text,
            c::TextInputSpec {
                width,
                placeholder: "",
                leading_icon: Some(Icon::Search),
                clearable: true,
                border_tone,
                highlights: &highlights,
                ..c::TextInputSpec::new("query")
            },
        );
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(SEARCH_INPUT_ID_KEY), edit.id));
        match model.input_focus {
            crate::browser::InputFocus::Blur => {
                edit.surrender_focus();
                out.push(Op::InputBlurred);
            }
            crate::browser::InputFocus::Focus => {
                edit.request_focus();
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit.id) {
                    let range = egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(text.chars().count()),
                    );
                    state.cursor.set_char_range(Some(range));
                    state.store(ui.ctx(), edit.id);
                }
                out.push(Op::Focused);
            }
            crate::browser::InputFocus::FocusEnd => {
                edit.request_focus();
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit.id) {
                    let end = egui::text::CCursor::new(text.chars().count());
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(end)));
                    state.store(ui.ctx(), edit.id);
                }
                out.push(Op::Focused);
            }
            crate::browser::InputFocus::Idle => {}
        }
        if edit.changed() {
            out.push(Op::Text(text));
        }
        filter_pills(view, ui, out);
        let help = icon_button(ui, Icon::Help, "", false);
        c::tooltip_card(help, 1, || {
            (
                strings.help_title.to_owned(),
                None,
                vec![
                    (strings.help_glob_v.into(), strings.help_glob_k.into()),
                    (strings.help_logic_v.into(), strings.help_logic_k.into()),
                    (strings.help_ext_v.into(), strings.help_ext_k.into()),
                    (strings.help_size_v.into(), strings.help_size_k.into()),
                    (strings.help_path_v.into(), strings.help_path_k.into()),
                ],
            )
        });
    });
    search_lint::diagnostic_strip(
        ui,
        &model.filter.text,
        model.filter.options,
        &report,
        strings,
        out,
    );
}

fn filter_pills(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let mut options = model.filter.options;
    let filter_slot = |slot: u8| {
        view.focus.active_panel == Some(Panel::Search)
            && view.focus.search == SearchFocus::Filter(slot)
    };
    let case_res = c::tooltip(c::mono_pill(ui, "Aa", options.case), strings.case_sensitive);
    let case_f = filter_slot(0);
    c::paint_focus_ring_if(ui, case_res.rect, case_res.rect.height() * 0.5, case_f);
    if case_res.clicked() || (case_f && view.focus.activate) {
        options.case = !options.case;
    }
    let rx_res = c::tooltip(c::mono_pill(ui, ".*", options.regex), strings.regex);
    let rx_f = filter_slot(1);
    c::paint_focus_ring_if(ui, rx_res.rect, rx_res.rect.height() * 0.5, rx_f);
    if rx_res.clicked() || (rx_f && view.focus.activate) {
        options.regex = !options.regex;
    }
    for (slot, (dir, label, tip)) in [
        (false, strings.hide_folders, Some(strings.hide_folders_tip)),
        (true, strings.folders, None),
    ]
    .into_iter()
    .enumerate()
    {
        let active = options.directories == Some(dir);
        let res = c::pill(ui, label, active);
        let res = if let Some(tip) = tip {
            c::tooltip(res, tip)
        } else {
            res
        };
        let focused = filter_slot(2 + slot as u8);
        c::paint_focus_ring_if(ui, res.rect, res.rect.height() * 0.5, focused);
        if res.clicked() || (focused && view.focus.activate) {
            options.directories = (!active).then_some(dir);
        }
    }
    if options != model.filter.options {
        out.push(Op::Options(options));
    }
}
