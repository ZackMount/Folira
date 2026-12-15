use super::{
    super::{View, search_lint},
    autocomplete,
};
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

fn trailing_filter_width(ctx: &egui::Context, strings: &crate::i18n::Strings) -> f32 {
    // Measure each control's maximum (regular vs. active bold) width across all states so
    // cycling filters or typing into the search box never shifts input width or wraps `?`.
    let pill_max_w = |text: &str, role: theme::TextRole| {
        let reg = ui_kit::text::measure_line(ctx, text, role, false).width_pt;
        let bold = ui_kit::text::measure_line(ctx, text, role, true).width_pt;
        reg.max(bold).ceil() + 18.
    };
    let mode_w = [
        strings.filter_show_all,
        strings.filter_show_files,
        strings.filter_show_folders,
    ]
    .into_iter()
    .map(|lbl| {
        let reg = ui_kit::text::measure_line(ctx, lbl, theme::TextRole::Body, false).width_pt;
        let bold = ui_kit::text::measure_line(ctx, lbl, theme::TextRole::Body, true).width_pt;
        reg.max(bold).ceil() + 20.
    })
    .fold(0.0_f32, f32::max);
    let rel_w = {
        let reg =
            ui_kit::text::measure_line(ctx, strings.sort_relevance, theme::TextRole::Body, false)
                .width_pt;
        let bold =
            ui_kit::text::measure_line(ctx, strings.sort_relevance, theme::TextRole::Body, true)
                .width_pt;
        reg.max(bold).ceil() + 20.
    };
    pill_max_w("Aa", theme::TextRole::Mono)
        + pill_max_w(".*", theme::TextRole::Mono)
        + mode_w
        + rel_w
        + theme::BUTTON
        + theme::Space::XS * 5.
        + 4.
}

pub(super) fn input(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let mut text = model.filter.state.text.clone();
    let report = search_lint::cached_lint(ui.ctx(), &text, model.filter.state.options);
    let highlights = search_lint::input_highlights(&report);
    let border_tone = search_lint::border_tone(&report);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = theme::Space::XS;
        let ctrl_h = (ui_kit::text::line_height(ui.ctx(), theme::TextRole::Body, true).ceil() + 8.)
            .max(theme::BUTTON);
        ui.spacing_mut().interact_size.y = ctrl_h;
        let avail = ui.available_width();
        let trailing_w = trailing_filter_width(ui.ctx(), strings);
        let width = (avail - trailing_w).max(avail.min(120.)).max(1.);
        let key = autocomplete::before_input(ui.ctx());
        let edit = c::text_input(
            ui,
            &mut text,
            c::TextInputSpec {
                width,
                placeholder: strings.search_placeholder,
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
            out.push(Op::Text(text.clone()));
        }
        autocomplete::show(view, ui, &edit, &text, key, out);
        filter_pills(view, ui, out);
        let help = icon_button(ui, Icon::Help, "", false);
        let help = c::tooltip_card(help, 1, || {
            (
                strings.help_title.to_owned(),
                None,
                vec![
                    (strings.help_glob_v.into(), strings.help_glob_k.into()),
                    (strings.help_logic_v.into(), strings.help_logic_k.into()),
                    (strings.help_ext_v.into(), strings.help_ext_k.into()),
                    (strings.help_size_v.into(), strings.help_size_k.into()),
                    (strings.help_created_v.into(), strings.help_created_k.into()),
                    (strings.help_path_v.into(), strings.help_path_k.into()),
                    (strings.help_flags_v.into(), strings.help_flags_k.into()),
                    (strings.help_typo_v.into(), strings.help_typo_k.into()),
                ],
            )
        });
        let help_focused = view.focus.active_panel == Some(Panel::Search)
            && view.focus.search == SearchFocus::Filter(4);
        c::paint_focus_ring_if(ui, help.rect, theme::Radius::CONTROL, help_focused);
    });
    search_lint::diagnostic_strip(
        ui,
        &model.filter.state.text,
        model.filter.state.options,
        &report,
        strings,
        out,
    );
}

fn filter_pills(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let mut options = model.filter.state.options;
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
    let (mode_idx, next_dirs) = match model.filter.state.effective_options().directories {
        None if model.filter.state.filter.as_ref().is_some_and(|f| {
            matches!(
                f.id,
                crate::unified::FilterId::Applications | crate::unified::FilterId::Folders
            )
        }) =>
        {
            (2usize, None)
        }
        None => (0usize, Some(false)),
        Some(false) => (1usize, Some(true)),
        Some(true) => (2usize, None),
    };
    let mode_labels = [
        strings.filter_show_all,
        strings.filter_show_files,
        strings.filter_show_folders,
    ];
    let mode_res = c::tooltip(
        c::cycle_pill(
            ui,
            "search-dir-mode",
            &mode_labels,
            mode_idx,
            options.directories.is_some(),
        ),
        strings.filter_mode_tip,
    );
    let mode_f = filter_slot(2);
    c::paint_focus_ring_if(ui, mode_res.rect, mode_res.rect.height() * 0.5, mode_f);
    if mode_res.clicked() || (mode_f && view.focus.activate) {
        if model.filter.state.filter.as_ref().is_some_and(|f| {
            matches!(
                f.id,
                crate::unified::FilterId::Applications | crate::unified::FilterId::Folders
            )
        }) {
            out.push(crate::app::search::Action::Filter(crate::unified::FilterId::All).op());
        } else {
            options.directories = next_dirs;
        }
    }
    let is_rel = model.filter.state.sort == fs_query::SearchSort::Relevance;
    let rel_res = c::tooltip(
        c::pill(ui, strings.sort_relevance, is_rel),
        strings.sort_relevance_tip,
    );
    let rel_f = filter_slot(3);
    c::paint_focus_ring_if(ui, rel_res.rect, rel_res.rect.height() * 0.5, rel_f);
    if rel_res.clicked() || (rel_f && view.focus.activate) {
        out.push(Op::SortRelevance);
    }
    if options != model.filter.state.options {
        out.push(Op::Options(options));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{events::Monitor, navigation::PanelFocus, sharing::Sharing},
        browser::Model,
        i18n::Locale,
        panels::AccessState,
        preferences::DragConfig,
    };

    fn run_bar_frame(
        ctx: &egui::Context,
        s: &'static crate::i18n::Strings,
        model: &Model,
        sharing: &Sharing,
        monitor: &Monitor,
        time: f64,
        slot: Option<u8>,
    ) -> (f32, egui::Rect, Vec<String>) {
        let mut row_h = 0.0_f32;
        let mut input_rect = egui::Rect::NOTHING;
        let mut focus = PanelFocus::default();
        if let Some(slot) = slot {
            focus.active_panel = Some(Panel::Search);
            focus.search = SearchFocus::Filter(slot);
        }
        ui_kit::text::begin_capture(ctx);
        let _ = ctx.run(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(560., 260.),
                )),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let view = View {
                        sharing,
                        events: crate::panels::events::View {
                            monitor,
                            store: None,
                            drops: 0,
                            exporting: false,
                            strings: s,
                            focused: false,
                        },
                        model,
                        widths: ui_kit::tokens::COLUMNS,
                        created_width: 140.,
                        show_created_column: false,
                        tree_name_width: None,
                        catalog: None,
                        strings: s,
                        table: &[],
                        access: AccessState::FullDisk,
                        focus,
                        drag: DragConfig::default(),
                        library: None,
                        can_paste_files: false,
                    };
                    let mut out = vec![];
                    row_h = ui
                        .scope(|ui| input(&view, ui, &mut out))
                        .response
                        .rect
                        .height();
                    let id = ctx
                        .data(|d| d.get_temp::<egui::Id>(egui::Id::new(SEARCH_INPUT_ID_KEY)))
                        .expect("search input id");
                    input_rect =
                        c::text_input_frame_rect(ctx, id).expect("search input frame rect");
                });
                ui_kit::layers::show_tooltip(ctx);
            },
        );
        (row_h, input_rect, ui_kit::text::take_captured(ctx))
    }

    #[test]
    fn search_bar_keeps_fixed_input_width_single_row_help_and_keyboard_tooltips() {
        for code in ["zh-CN", "en"] {
            let s = Locale::by_code(code).expect("locale").strings();
            let ctx = egui::Context::default();
            let look = theme::Look::default();
            theme::apply(&ctx, look, theme::Palette::new(false, look.accent));
            let sharing = Sharing::new();
            let monitor = Monitor::default();
            let long_query = "ext:zip;dmg alloc:>500mb dm:last7days ".repeat(6);

            let mut model = Model::default();
            let mut baseline_w = None;
            let cases = [
                ("", None, false, false),
                ("ee", Some(false), false, false),
                ("ee", Some(true), true, true),
                (long_query.as_str(), Some(false), true, false),
            ];
            for (idx, &(query, dirs, case, regex)) in cases.iter().enumerate() {
                model.filter.state.text = query.to_owned();
                model.filter.state.options.directories = dirs;
                model.filter.state.options.case = case;
                model.filter.state.options.regex = regex;
                let (row_h, rect, _) =
                    run_bar_frame(&ctx, s, &model, &sharing, &monitor, idx as f64 * 0.1, None);
                let expected = *baseline_w.get_or_insert(rect.width());
                assert!(
                    (rect.width() - expected).abs() < 0.01,
                    "{code} case {idx}: expected width {expected}, got {}",
                    rect.width()
                );
                assert!(
                    row_h <= rect.height() + 6.0,
                    "{code} case {idx} wrapped help button: row_h={row_h}, input_h={}",
                    rect.height()
                );
            }

            // Keyboard focus on Filter(2) (3-state mode), Filter(3) (Relevance), and Filter(4) ("?") must dwell-open tooltips.
            model.filter.state.text.clear();
            c::set_keyboard_focus_visible(&ctx, true);
            for (slot, expected_tip) in [
                (2_u8, s.filter_mode_tip),
                (3_u8, s.sort_relevance_tip),
                (4_u8, s.help_title),
            ] {
                let base = 1.0 + f64::from(slot);
                let _ = run_bar_frame(&ctx, s, &model, &sharing, &monitor, base, Some(slot));
                let _ = run_bar_frame(&ctx, s, &model, &sharing, &monitor, base + 0.02, Some(slot));
                let (_, _, captured) =
                    run_bar_frame(&ctx, s, &model, &sharing, &monitor, base + 0.60, Some(slot));
                assert!(
                    captured.iter().any(|line| line.contains(expected_tip)),
                    "{code} slot {slot}: expected keyboard focus tooltip '{expected_tip}', got {captured:?}"
                );
            }
        }
    }
}
