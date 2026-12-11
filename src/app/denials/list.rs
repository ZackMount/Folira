use super::{DenialsAction, DenialsWindow, format, nav::DenialsZone};
use crate::{
    app::navigation::list::accel_step,
    browser::grouped,
    i18n::Strings,
    panels::{ScrollMetrics, cancel_scroll_on_manual_input, chase_row_scroll, step_row_scroll},
};
use egui::{Align, Event, Id, Key, Rect, ScrollArea, Sense, Ui, pos2, vec2};
use format::{compact_path, permission_label, permission_tone};
use fs_macos::denials::DeniedEntry;
use ui_kit::{
    components as c,
    motion::ScalarTrack,
    text,
    theme::{Space, TextRole, palette},
};

pub(super) const LIST_ID_SALT: &str = "denials-list-backdrop";
pub(super) const SCROLL_ID_SALT: &str = "denials-list-scroll";

pub(super) fn list_row_height(ctx: &egui::Context) -> f32 {
    (text::line_height(ctx, TextRole::MonoSmall, false).ceil() + 12.).max(30.)
}

pub(super) fn handle_list_keys(
    ui: &Ui,
    win: &mut DenialsWindow,
    filtered: &[&DeniedEntry],
    selected_idx: &mut Option<usize>,
) {
    let ctx = ui.ctx();
    let now = ctx.input(|i| i.time);
    if let Some(dir) = win.hold_dir {
        let released = ctx.input(|i| !i.key_down(dir) || (now - win.hold_last) > 1.2);
        if released {
            win.clear_hold();
        }
    }
    if win.nav.zone != DenialsZone::List || ctx.wants_keyboard_input() {
        return;
    }

    let row_h = list_row_height(ctx);
    let metrics = ScrollMetrics::load(ctx, Id::new(SCROLL_ID_SALT).with("metrics"), 200.);
    let page = (metrics.viewport / row_h).floor().max(1.) as usize;
    let cur = selected_idx.unwrap_or(0);
    let max_idx = filtered.len() - 1;
    let target = consume_nav_keys(ctx, win, cur, max_idx, page, now);

    if let Some(next) = target {
        *selected_idx = Some(next);
        win.selected = Some(filtered[next].path.clone());
        win.scroll_to_row = Some(next);
        c::set_keyboard_focus_visible(ctx, true);
    }
}

fn consume_nav_keys(
    ctx: &egui::Context,
    win: &mut DenialsWindow,
    cur: usize,
    max_idx: usize,
    page: usize,
    now: f64,
) -> Option<usize> {
    let mut target: Option<usize> = None;
    ctx.input_mut(|input| {
        input.events.retain(|ev| {
            let Event::Key {
                key,
                modifiers,
                pressed: true,
                repeat,
                ..
            } = ev
            else {
                return true;
            };
            let plain = !modifiers.command && !modifiers.ctrl && !modifiers.alt && !modifiers.shift;
            match *key {
                Key::ArrowUp if modifiers.command => {
                    win.clear_hold();
                    target = Some(0);
                    false
                }
                Key::ArrowDown if modifiers.command => {
                    win.clear_hold();
                    target = Some(max_idx);
                    false
                }
                Key::Home if plain => {
                    win.clear_hold();
                    target = Some(0);
                    false
                }
                Key::End if plain => {
                    win.clear_hold();
                    target = Some(max_idx);
                    false
                }
                Key::PageUp if plain => {
                    win.clear_hold();
                    target = Some(cur.saturating_sub(page));
                    false
                }
                Key::PageDown if plain => {
                    win.clear_hold();
                    target = Some((cur + page).min(max_idx));
                    false
                }
                Key::ArrowUp | Key::ArrowDown if plain => {
                    let step = advance_hold_step(win, *key, *repeat, now, page, max_idx + 1);
                    let base = target.unwrap_or(cur);
                    target = Some(if *key == Key::ArrowDown {
                        (base + step).min(max_idx)
                    } else {
                        base.saturating_sub(step)
                    });
                    false
                }
                _ => true,
            }
        });
    });
    target
}

fn advance_hold_step(
    win: &mut DenialsWindow,
    key: Key,
    repeat: bool,
    now: f64,
    page: usize,
    len: usize,
) -> usize {
    if repeat && win.hold_dir == Some(key) && now >= win.hold_last && (now - win.hold_last) <= 1.2 {
        let start = *win.hold_start.get_or_insert(now);
        win.hold_last = now;
        win.hold_repeats = win.hold_repeats.saturating_add(1);
        accel_step((now - start).max(0.), win.hold_repeats, false, page, len)
    } else if repeat {
        win.hold_dir = Some(key);
        win.hold_start = Some(now);
        win.hold_last = now;
        win.hold_repeats = 1;
        accel_step(0., 1, false, page, len)
    } else {
        win.hold_dir = Some(key);
        win.hold_start = None;
        win.hold_last = now;
        win.hold_repeats = 0;
        1
    }
}

pub(super) fn render_denied_list(
    ui: &mut Ui,
    filtered: &[&DeniedEntry],
    selected_idx: &mut Option<usize>,
    win: &mut DenialsWindow,
    box_h: f32,
    s: &Strings,
) -> Option<DenialsAction> {
    let ctx = ui.ctx().clone();
    let row_h = list_row_height(&ctx);
    let list_id = Id::new(LIST_ID_SALT);
    let scroll_id = Id::new(SCROLL_ID_SALT);
    let spring_id = scroll_id.with("v-spring");
    let metrics_key = scroll_id.with("metrics");
    let active_focus = win.nav.zone == DenialsZone::List;
    let mut reveal_action = None;

    c::surface(ui, c::SurfaceKind::Card, Space::XS, |ui| {
        let inner_w = ui.available_width().max(200.);
        let v_height = (box_h - Space::XS * 2. - 2.).max(row_h);
        ui.set_width(inner_w);
        ui.set_height(v_height);
        // Zero spacing BEFORE `show_virtual_rows` so virtual pitch matches `list_backdrop` 1:1.
        ui.spacing_mut().item_spacing.y = 0.;

        let metrics = ScrollMetrics::load(&ctx, metrics_key, v_height);
        let max_scroll =
            (filtered.len() as f64 * f64::from(row_h) - f64::from(metrics.viewport)).max(0.);
        cancel_scroll_on_manual_input(
            &ctx,
            spring_id,
            metrics.rect,
            win.reset_scroll || win.scroll_to_row.is_some(),
        );

        let explicit_offset = if win.reset_scroll {
            win.reset_scroll = false;
            win.scroll_to_row = None;
            ScalarTrack::cancel_scroll_spring(&ctx, spring_id);
            c::forget_list_selection(&ctx, list_id);
            Some(0.)
        } else {
            if let Some(target_row) = win.scroll_to_row.take() {
                chase_row_scroll(&ctx, list_id, spring_id, metrics, target_row, row_h);
            }
            step_row_scroll(
                &ctx,
                list_id,
                spring_id,
                *selected_idx,
                row_h,
                metrics.viewport,
                max_scroll,
            )
        };

        let scroll = ScrollArea::vertical()
            .id_salt(scroll_id)
            .max_height(v_height)
            .auto_shrink([false, false]);
        let out = c::show_virtual_rows(
            scroll,
            ui,
            Id::new("denials-virtual-rows"),
            row_h,
            filtered.len(),
            explicit_offset,
            |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.;
                let row_w = ui.available_width().max(160.);
                let first_top = ui.cursor().top();
                let backdrop_stroke = c::list_backdrop(
                    ui,
                    list_id,
                    &c::ListBackdrop {
                        left: ui.cursor().left(),
                        first_row_top: first_top,
                        first_row_index: range.start,
                        width: row_w,
                        row_h,
                        visible: range.clone(),
                        primary: *selected_idx,
                        active_focus,
                    },
                );
                for idx in range {
                    let entry = filtered[idx];
                    let res =
                        render_denied_row(ui, entry, row_w, row_h, *selected_idx == Some(idx), s);
                    if res.clicked() || res.double_clicked() {
                        win.nav.zone = DenialsZone::List;
                        *selected_idx = Some(idx);
                        win.selected = Some(entry.path.clone());
                        win.scroll_to_row = Some(idx);
                    }
                    if res.double_clicked() {
                        reveal_action = Some(DenialsAction::RevealPath(entry.path.clone()));
                    }
                }
                if let Some(stroke) = backdrop_stroke {
                    stroke.paint(ui.painter());
                }
            },
        );
        ScrollMetrics {
            offset: out.offset,
            viewport: out.inner_rect.height().max(row_h),
            rect: out.inner_rect,
        }
        .store(&ctx, metrics_key);
    });
    reveal_action
}

fn render_denied_row(
    ui: &mut Ui,
    entry: &DeniedEntry,
    row_w: f32,
    row_h: f32,
    is_sel: bool,
    s: &Strings,
) -> egui::Response {
    let p = palette(ui.ctx());
    let (rect, res) = ui.allocate_exact_size(vec2(row_w, row_h), Sense::click());
    let res = res.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !is_sel {
        c::table_row_hover(ui, rect, res.hovered());
    }

    let perm_text = permission_label(entry.missing, s);
    let perm_w = (text::measure_line(ui.ctx(), perm_text, TextRole::MonoSmall, false)
        .width_pt
        .ceil()
        + 16.)
        .min(row_w * 0.42);
    let badge_cell = Rect::from_min_max(
        pos2(
            (rect.right() - perm_w - 8.).max(rect.left() + 80.),
            rect.top(),
        ),
        pos2(rect.right() - 4., rect.bottom()),
    );
    c::badge_compact_at(ui, badge_cell, perm_text, permission_tone(entry.missing));

    let mut path_right = badge_cell.left() - 6.;
    if entry.occurrences > 1 {
        let hits = format!("×{}", grouped(entry.occurrences as usize));
        let hits_w = text::measure_line(ui.ctx(), &hits, TextRole::MonoSmall, false)
            .width_pt
            .ceil()
            + 6.;
        let hits_rect = Rect::from_min_max(
            pos2((path_right - hits_w).max(rect.left() + 60.), rect.top()),
            pos2(path_right, rect.bottom()),
        );
        text::paint_line(
            ui.painter(),
            hits_rect,
            Align::Max,
            &hits,
            TextRole::MonoSmall,
            false,
            p.overlay,
        );
        path_right = hits_rect.left() - 6.;
    }

    let path_rect = Rect::from_min_max(
        pos2(rect.left() + 10., rect.top()),
        pos2(path_right.max(rect.left() + 24.), rect.bottom()),
    );
    let display = compact_path(&entry.path, 58);
    let clipped = ui
        .painter()
        .with_clip_rect(path_rect.intersect(ui.clip_rect()));
    text::paint_truncated(
        &clipped,
        path_rect,
        Align::Min,
        &display,
        TextRole::MonoSmall,
        is_sel,
        if is_sel { p.text } else { p.subtext },
    );
    res
}
