use crate::{browser::Op, i18n::Strings, panels::View};
use egui::{Align, Context, Id, Key, Modifiers, Rect, Sense, Ui, pos2, vec2};
use fs_query::complete::{
    CompletionItem, CompletionKind, CompletionMenu, DescKey, apply_completion, complete,
};
use ui_kit::{
    components as c, layers,
    motion::ScalarTrack,
    text,
    theme::{Radius, Space, TextRole, mix, palette},
};

const STATE_KEY: &str = "folira-search-autocomplete";
const POPOVER_KEY: &str = "folira-search-autocomplete-popover";

#[derive(Clone, Default)]
struct AutocompleteState {
    open: bool,
    selected: usize,
    user_selected: bool,
    dismissed_for: Option<(String, usize)>,
    last_query: String,
    last_menu: Option<CompletionMenu>,
    last_anchor: Option<Rect>,
    pending_cursor: Option<(String, usize)>,
}

#[must_use]
pub(crate) fn is_open(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<AutocompleteState>(Id::new(STATE_KEY)))
        .is_some_and(|s| s.open)
}

#[must_use]
pub(crate) fn user_selected(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<AutocompleteState>(Id::new(STATE_KEY)))
        .is_some_and(|s| s.open && s.user_selected)
}

pub(crate) fn dismiss(ctx: &Context) {
    ctx.data_mut(|d| {
        let st = d.get_temp_mut_or_default::<AutocompleteState>(Id::new(STATE_KEY));
        st.open = false;
        st.user_selected = false;
        st.dismissed_for = Some((st.last_query.clone(), st.last_query.len()));
    });
}

fn char_to_byte(text_str: &str, char_idx: usize) -> usize {
    text_str
        .char_indices()
        .nth(char_idx)
        .map_or(text_str.len(), |(byte, _)| byte)
}

fn byte_to_char(text_str: &str, byte_idx: usize) -> usize {
    let clamped = byte_idx.min(text_str.len());
    text_str[..clamped].chars().count()
}

fn desc_text(key: DescKey, s: &Strings) -> &'static str {
    match key {
        DescKey::Ext => s.ac_ext,
        DescKey::Dm => s.ac_dm,
        DescKey::Dc => s.ac_dc,
        DescKey::Size => s.ac_size,
        DescKey::Alloc => s.ac_alloc,
        DescKey::Path => s.ac_path,
        DescKey::Parent => s.ac_parent,
        DescKey::File => s.ac_file,
        DescKey::Folder => s.ac_folder,
        DescKey::Empty => s.ac_empty,
        DescKey::Dataless => s.ac_dataless,
        DescKey::Hidden => s.ac_hidden,
        DescKey::Symlink => s.ac_symlink,
        DescKey::Trashed => s.ac_trashed,
        DescKey::Depth => s.ac_depth,
        DescKey::Dup => s.ac_dup,
        DescKey::Regex => s.ac_regex,
        DescKey::Case => s.ac_case,
        DescKey::WholeWord => s.ac_ww,
        DescKey::Typo => s.ac_typo,
        DescKey::DateToday => s.ac_today,
        DescKey::DateYesterday => s.ac_yesterday,
        DescKey::DateLast24h => s.ac_24h,
        DescKey::DateLast7d => s.ac_7d,
        DescKey::DateLast30d => s.ac_30d,
        DescKey::DateThisWeek => s.ac_thisweek,
        DescKey::DateThisMonth => s.ac_thismonth,
        DescKey::DateThisYear => s.ac_thisyear,
        DescKey::DateRange => s.ac_date_range,
        DescKey::DateUnknown => s.ac_date_unknown,
        DescKey::SizeGt100mb => s.ac_size_100mb,
        DescKey::SizeGt1gb => s.ac_size_1gb,
        DescKey::SizeGt10mb => s.ac_size_10mb,
        DescKey::SizeLt1mb => s.ac_size_lt_1mb,
        DescKey::SizeRange => s.ac_size_range,
        DescKey::SizeEmpty => s.ac_size_empty,
        DescKey::SizeUnit => s.ac_size_unit,
        DescKey::DupName => s.ac_dup_name,
        DescKey::DupSize => s.ac_dup_size,
        DescKey::DepthLevel => s.ac_depth_level,
        DescKey::Extension => s.ac_extension,
        DescKey::PathExample => s.ac_path_example,
    }
}

fn collect_top_extensions(view: &View<'_>, text_str: &str) -> Vec<String> {
    let lower = text_str.to_ascii_lowercase();
    if !lower.contains("ext:") && !lower.contains("type:") {
        return Vec::new();
    }
    let Some(catalog) = view.catalog else {
        return Vec::new();
    };
    let mut ranked: Vec<(u32, String)> = Vec::new();
    for loaded in catalog.volumes.values() {
        let index = loaded.index();
        for (id, totals) in index.extension_stats().iter().enumerate().skip(1) {
            if totals.files == 0 {
                continue;
            }
            if let Ok(ext) = std::str::from_utf8(index.extension(id as u16))
                && !ext.is_empty()
            {
                ranked.push((totals.files, ext.to_owned()));
            }
        }
    }
    ranked.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut out = Vec::with_capacity(12);
    for (_, ext) in ranked {
        if !out.contains(&ext) {
            out.push(ext);
            if out.len() == 12 {
                break;
            }
        }
    }
    out
}

fn set_edit_cursor(ctx: &Context, edit_id: Id, char_pos: usize) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, edit_id) {
        let cur = egui::text::CCursor::new(char_pos);
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(cur)));
        state.store(ctx, edit_id);
    }
}

fn accept_item(
    ctx: &Context,
    edit_res: &egui::Response,
    text_str: &str,
    menu: &CompletionMenu,
    idx: usize,
    state: &mut AutocompleteState,
    out: &mut Vec<Op>,
) {
    let item = &menu.items[idx.min(menu.items.len() - 1)];
    let (next_text, next_byte) = apply_completion(text_str, menu.replace_range.clone(), item);
    let next_char = byte_to_char(&next_text, next_byte);
    set_edit_cursor(ctx, edit_res.id, next_char);
    edit_res.request_focus();
    state.pending_cursor = Some((next_text.clone(), next_char));
    state.selected = 0;
    state.user_selected = false;
    state.dismissed_for = None;
    out.push(Op::Text(next_text));
    ctx.request_repaint();
}

fn paint_row(
    ui: &mut Ui,
    item: &CompletionItem,
    desc: &str,
    selected: bool,
    row_w: f32,
) -> egui::Response {
    let p = palette(ui.ctx());
    let row_h = (text::line_height(ui.ctx(), TextRole::Body, false).ceil() + 8.).max(26.);
    let (rect, res) = ui.allocate_exact_size(vec2(row_w, row_h), Sense::click());
    let res = res.on_hover_cursor(egui::CursorIcon::PointingHand);
    let hot = ScalarTrack::hover(ui.ctx(), res.id.with("ac-hot"), selected || res.hovered());
    if hot > 0.01 {
        let fill = if selected {
            mix(p.surface0, p.accent[0], 0.14)
        } else {
            p.surface0
        };
        ui.painter()
            .rect_filled(rect, Radius::CONTROL, fill.gamma_multiply(hot));
    }
    let left_pad = 8.;
    let right_pad = 8.;
    let tab_hint_w = if selected {
        let hw = text::measure_line(ui.ctx(), "Tab", TextRole::MonoSmall, false)
            .width_pt
            .ceil()
            + 12.;
        let badge = Rect::from_center_size(
            pos2(rect.right() - right_pad - hw * 0.5, rect.center().y),
            vec2(hw, (row_h - 8.).max(16.)),
        );
        ui.painter().rect_filled(badge, 4., p.surface1);
        text::paint_line(
            ui.painter(),
            badge,
            Align::Center,
            "Tab",
            TextRole::MonoSmall,
            false,
            p.subtext,
        );
        hw + Space::SM
    } else {
        0.
    };
    let label_color = match item.kind {
        CompletionKind::Modifier => p.accent[0],
        CompletionKind::Value => p.text,
    };
    let label_w = text::measure_line(ui.ctx(), &item.label, TextRole::Mono, true)
        .width_pt
        .ceil()
        .min((row_w * 0.55).max(80.));
    let label_rect = Rect::from_min_max(
        pos2(rect.left() + left_pad, rect.top()),
        pos2(rect.left() + left_pad + label_w, rect.bottom()),
    );
    text::paint_truncated(
        ui.painter(),
        label_rect,
        Align::Min,
        &item.label,
        TextRole::Mono,
        true,
        label_color,
    );
    let desc_left = label_rect.right() + Space::MD;
    let desc_right = (rect.right() - right_pad - tab_hint_w).max(desc_left + 1.);
    if desc_right > desc_left + 8. {
        let desc_rect =
            Rect::from_min_max(pos2(desc_left, rect.top()), pos2(desc_right, rect.bottom()));
        text::paint_truncated(
            ui.painter(),
            desc_rect,
            Align::Max,
            desc,
            TextRole::Caption,
            false,
            p.subtext,
        );
    }
    res
}

fn handle_popup_keys(
    ctx: &Context,
    edit_res: &egui::Response,
    text_str: &str,
    cursor_byte: usize,
    menu: &CompletionMenu,
    state: &mut AutocompleteState,
    out: &mut Vec<Op>,
) -> bool {
    state.selected = state.selected.min(menu.items.len() - 1);
    let (down, up, tab, enter, esc) = ctx.input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::Tab),
            state.user_selected && i.consume_key(Modifiers::NONE, Key::Enter),
            i.consume_key(Modifiers::NONE, Key::Escape),
        )
    });
    if esc {
        state.dismissed_for = Some((text_str.to_owned(), cursor_byte));
        state.user_selected = false;
        ctx.request_repaint();
        return false;
    }
    if tab || enter {
        accept_item(ctx, edit_res, text_str, menu, state.selected, state, out);
    } else if down {
        state.selected = (state.selected + 1) % menu.items.len();
        state.user_selected = true;
        ctx.request_repaint();
    } else if up {
        state.selected = (state.selected + menu.items.len() - 1) % menu.items.len();
        state.user_selected = true;
        ctx.request_repaint();
    }
    true
}

pub(super) fn show(
    view: &View<'_>,
    ui: &Ui,
    edit_res: &egui::Response,
    text_str: &str,
    out: &mut Vec<Op>,
) {
    let ctx = ui.ctx().clone();
    let mut state = ctx
        .data(|d| d.get_temp::<AutocompleteState>(Id::new(STATE_KEY)))
        .unwrap_or_default();

    if let Some((expected, char_pos)) = state.pending_cursor.clone()
        && expected == text_str
    {
        set_edit_cursor(&ctx, edit_res.id, char_pos);
        edit_res.request_focus();
        state.pending_cursor = None;
    }

    let focused = edit_res.has_focus();
    let cursor_char = egui::TextEdit::load_state(&ctx, edit_res.id)
        .and_then(|s| s.cursor.char_range())
        .map_or_else(|| text_str.chars().count(), |r| r.primary.index);
    let cursor_byte = char_to_byte(text_str, cursor_char);

    if state.last_query != text_str {
        text_str.clone_into(&mut state.last_query);
        state.selected = 0;
        state.user_selected = false;
        state.dismissed_for = None;
    }

    let dismissed = state
        .dismissed_for
        .as_ref()
        .is_some_and(|(t, c)| t == text_str && *c == cursor_byte);

    let top_exts = collect_top_extensions(view, text_str);
    let ext_refs: Vec<&str> = top_exts.iter().map(String::as_str).collect();
    let live_menu = if focused && !dismissed && !egui::Popup::is_any_open(&ctx) {
        complete(
            text_str,
            cursor_byte,
            view.model.filter.state.options,
            &ext_refs,
        )
    } else {
        None
    };

    let anchor = c::text_input_frame_rect(&ctx, edit_res.id).unwrap_or(edit_res.rect);
    let mut visible = live_menu.is_some();
    if let Some(menu) = &live_menu {
        visible = handle_popup_keys(&ctx, edit_res, text_str, cursor_byte, menu, &mut state, out);
        state.last_menu = Some(menu.clone());
        state.last_anchor = Some(anchor);
    }

    state.open = visible;
    let render_menu = live_menu.or_else(|| state.last_menu.clone());
    let render_anchor = state.last_anchor.unwrap_or(anchor);
    let mut clicked_idx = None;
    let mut hovered_idx = None;
    let pointer_pressed = ctx.input(|i| i.pointer.primary_pressed());
    if let Some(menu) = &render_menu {
        let width = render_anchor.width().clamp(260., 420.);
        layers::popover(
            &ctx,
            Id::new(POPOVER_KEY),
            render_anchor,
            width,
            visible,
            |ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                let row_w = ui.available_width();
                for (idx, item) in menu.items.iter().enumerate() {
                    let desc = desc_text(item.desc, view.strings);
                    let res = paint_row(ui, item, desc, idx == state.selected, row_w);
                    if visible && res.hovered() {
                        hovered_idx = Some(idx);
                        if pointer_pressed {
                            clicked_idx = Some(idx);
                        }
                    }
                    if visible && res.clicked() {
                        clicked_idx = Some(idx);
                    }
                }
            },
        );
    }
    if let Some(idx) = hovered_idx
        && state.selected != idx
    {
        state.selected = idx;
        ctx.request_repaint();
    }
    if let Some(idx) = clicked_idx
        && let Some(menu) = &render_menu
    {
        accept_item(&ctx, edit_res, text_str, menu, idx, &mut state, out);
    }
    if !visible && !focused {
        state.selected = 0;
        state.user_selected = false;
    }
    ctx.data_mut(|d| d.insert_temp(Id::new(STATE_KEY), state));
}
