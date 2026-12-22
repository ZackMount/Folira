use super::{
    super::{View, search_lint},
    autocomplete, focused,
};
use crate::{app::navigation::SEARCH_INPUT_ID_KEY, browser::Op};
use egui::Ui;
use ui_kit::{
    components::{self as c, Icon, icon_button},
    theme,
};

fn modes(s: &crate::i18n::Strings) -> [&str; 3] {
    [
        s.filter_show_all,
        s.filter_show_files,
        s.filter_show_folders,
    ]
}

struct BarLayout {
    input: f32,
    insets: [Option<f32>; 5],
}

impl BarLayout {
    fn new(ctx: &egui::Context, s: &crate::i18n::Strings, width: f32) -> Self {
        let w = [
            c::pill_width(ctx, "Aa", theme::TextRole::Mono),
            c::pill_width(ctx, ".*", theme::TextRole::Mono),
            c::cycle_pill_width(ctx, &modes(s)),
            c::pill_width(ctx, s.sort_relevance, theme::TextRole::Body),
            theme::BUTTON,
        ];
        let gap = theme::Space::XS;
        let input = width - w.iter().sum::<f32>() - gap * w.len() as f32;
        let mut insets = [None; 5];
        if input >= 120. {
            return Self { input, insets };
        }
        // Keep the search field intact and pack complete rows from the
        // help button back. All rows end on the export/more button's edge.
        let mut end = w.len();
        while end > 0 {
            let mut start = end - 1;
            let mut left = (width - w[start]).max(0.);
            while start > 0 && w[start - 1] + gap <= left {
                if start == 2 && w[0] + w[1] + 2. * gap > left {
                    break;
                }
                start -= 1;
                left -= w[start] + gap;
            }
            insets[start] = Some(left);
            end = start;
        }
        Self {
            input: width,
            insets,
        }
    }

    fn begin(&self, ui: &mut Ui, slot: usize) {
        if let Some(inset) = self.insets[slot] {
            super::next_toolbar_row(ui, ui.spacing().interact_size.y);
            ui.add_space(inset);
        }
    }
}

fn lock_query_keys(ui: &Ui, id: egui::Id) {
    // egui otherwise clears focus on Escape before navigation can tell
    // whether the suggestion list or the results have the keyboard.
    ui.memory_mut(|memory| {
        memory.set_focus_lock_filter(
            id,
            egui::EventFilter {
                escape: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                tab: false,
            },
        );
    });
}

fn focus_query(
    ui: &Ui,
    focus: crate::browser::InputFocus,
    edit: &egui::Response,
    text: &str,
    out: &mut Vec<Op>,
) {
    match focus {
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
}

pub(super) fn input(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let mut text = model.filter.state.text.clone();
    let report = search_lint::cached_lint(ui.ctx(), &text, model.filter.state.options);
    let highlights = search_lint::input_highlights(&report);
    let border_tone = search_lint::border_tone(&report);
    let h = [theme::TextRole::Body, theme::TextRole::Mono]
        .into_iter()
        .map(|role| ui_kit::text::line_height(ui.ctx(), role, true).ceil() + 8.)
        .fold(theme::BUTTON, f32::max);
    ui.spacing_mut().interact_size.y = h;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = theme::Space::XS;
        let layout = BarLayout::new(ui.ctx(), strings, ui.available_width());
        let key = autocomplete::before_input(ui.ctx());
        let edit = c::text_input(
            ui,
            &mut text,
            c::TextInputSpec {
                width: layout.input,
                placeholder: strings.search_placeholder,
                compact_placeholder: Some(strings.search),
                leading_icon: Some(Icon::Search),
                clearable: true,
                border_tone,
                highlights: &highlights,
                ..c::TextInputSpec::new("query")
            },
        );
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(SEARCH_INPUT_ID_KEY), edit.id));
        focus_query(ui, model.input_focus, &edit, &text, out);
        if edit.changed() {
            out.push(Op::Text(text.clone()));
        }
        autocomplete::show(view, ui, &edit, &text, key, out);
        lock_query_keys(ui, edit.id);
        filter_pills(view, ui, &layout, out);
        layout.begin(ui, 4);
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
        focused(view, ui, &help, 4);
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

fn filter_pills(view: &View<'_>, ui: &mut Ui, layout: &BarLayout, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let mut options = model.filter.state.options;
    layout.begin(ui, 0);
    let case_res = c::tooltip(c::mono_pill(ui, "Aa", options.case), strings.case_sensitive);
    if focused(view, ui, &case_res, 0) || case_res.clicked() {
        options.case = !options.case;
    }
    layout.begin(ui, 1);
    let rx_res = c::tooltip(c::mono_pill(ui, ".*", options.regex), strings.regex);
    if focused(view, ui, &rx_res, 1) || rx_res.clicked() {
        options.regex = !options.regex;
    }
    let forced = model.filter.state.filter_kind();
    let (mode_idx, next_dirs) = match forced.or(options.directories) {
        None => (0usize, Some(false)),
        Some(false) => (1usize, Some(true)),
        Some(true) => (2usize, None),
    };
    let mode_labels = modes(strings);
    layout.begin(ui, 2);
    let mode_res = c::tooltip(
        c::cycle_pill(
            ui,
            "search-dir-mode",
            &mode_labels,
            mode_idx,
            forced.is_some() || options.directories.is_some(),
        ),
        strings.filter_mode_tip,
    );
    if focused(view, ui, &mode_res, 2) || mode_res.clicked() {
        if forced.is_some() {
            let mut state = model.filter.state.clone();
            state.filter = None;
            state.options.directories = next_dirs;
            out.push(crate::app::search::Action::Apply(state).op());
        } else {
            options.directories = next_dirs;
        }
    }
    let is_rel = model.filter.state.sort == fs_query::SearchSort::Relevance;
    layout.begin(ui, 3);
    let rel_res = c::tooltip(
        c::pill(ui, strings.sort_relevance, is_rel),
        strings.sort_relevance_tip,
    );
    if focused(view, ui, &rel_res, 3) || rel_res.clicked() {
        out.push(Op::SortRelevance);
    }
    if options != model.filter.state.options {
        out.push(Op::Options(options));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app::navigation::SearchFocus, commands::Panel};
    use crate::{
        app::{events::Monitor, navigation::PanelFocus, sharing::Sharing},
        browser::Model,
        i18n::Locale,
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
                        focus,
                        ..View::for_test(model, sharing, monitor, s)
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
