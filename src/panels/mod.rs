mod context_menu;
mod disk_tree;
pub mod events;
mod extensions;
mod http_panel;
mod inspector;
mod list_exit;
mod marquee;
pub(crate) mod search;
pub(crate) mod search_lint;
mod tooltip;
pub(crate) mod treemap;
mod volumes;

use crate::{
    browser::{Model, Op},
    commands::{Command, Panel, Spec},
    engine::Catalog,
    i18n::Strings,
};
use context_menu::{OpenContextTarget, record_context_menu, show_context_popup};
use egui::{Context, Id, Rect, Response, Ui};
use fs_index::GlobalEntryId as Key;
use std::sync::atomic::Ordering::Relaxed;
use ui_kit::components as c;

pub(super) fn is_disk_mount(path: &std::path::Path) -> bool {
    path == std::path::Path::new("/")
        || path.parent() == Some(std::path::Path::new("/Volumes"))
        || path.starts_with("/System/Volumes")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AccessState {
    #[default]
    FullDisk,
    ScopedActive(usize),
    PausedNeedsSetup,
    PausedUpdateReauth,
}

impl AccessState {
    #[must_use]
    pub const fn is_paused(self) -> bool {
        matches!(self, Self::PausedNeedsSetup | Self::PausedUpdateReauth)
    }
}

pub struct View<'a> {
    pub sharing: &'a crate::app::sharing::Sharing,
    pub events: events::View<'a>,
    pub model: &'a Model,
    pub widths: [f32; 6],
    pub created_width: f32,
    pub show_created_column: bool,
    pub tree_name_width: Option<crate::preferences::TreeNameWidth>,
    pub catalog: Option<&'a Catalog>,
    pub strings: &'static Strings,
    pub table: &'a [Spec],
    pub access: AccessState,
    pub focus: crate::app::navigation::PanelFocus,
    pub drag: crate::preferences::DragConfig,
    pub can_paste_files: bool,
    pub library: Option<&'a crate::unified::Library>,
}

pub(super) fn control_slot_with(
    ui: &Ui,
    focus: crate::app::navigation::PanelFocus,
    panel: Panel,
    slots: &mut crate::app::navigation::ControlSlots,
    rect: Rect,
    radius: f32,
) -> bool {
    let slot = slots.rects.len();
    slots.rects.push(rect);
    let focused = focus.active_panel == Some(panel)
        && match panel {
            Panel::Inspector => focus.inspector == slot,
            Panel::Volumes => focus.volumes == slot,
            Panel::Server => focus.server == slot,
            Panel::Events => focus.events == crate::app::navigation::EventsFocus::Control(slot),
            _ => false,
        };
    c::paint_focus_ring_if(ui, rect, radius, focused);
    if focused && focus.scroll_to_control && c::keyboard_focus_visible(ui.ctx()) {
        ui.scroll_to_rect(rect.expand(8.), None);
    }
    focused && focus.activate
}

pub(super) fn control_text_slot_with(
    ui: &Ui,
    focus: crate::app::navigation::PanelFocus,
    panel: Panel,
    slots: &mut crate::app::navigation::ControlSlots,
    res: &Response,
) {
    let slot = slots.rects.len();
    let frame_rect = c::text_input_frame_rect(ui.ctx(), res.id).unwrap_or(res.rect);
    slots.rects.push(frame_rect);
    slots.text_inputs.push((slot, res.id));
    let focused = focus.active_panel == Some(panel)
        && match panel {
            Panel::Server => focus.server == slot,
            Panel::Events => focus.events == crate::app::navigation::EventsFocus::Control(slot),
            _ => false,
        };
    if focused && !res.has_focus() {
        c::paint_focus_ring_if(ui, frame_rect, ui_kit::theme::Radius::CONTROL, true);
    }
    if focused && focus.scroll_to_control && c::keyboard_focus_visible(ui.ctx()) {
        ui.scroll_to_rect(frame_rect.expand(8.), None);
    }
    if focused && focus.activate {
        res.request_focus();
    }
}

impl View<'_> {
    pub(super) fn control_slot(
        &self,
        ui: &Ui,
        panel: Panel,
        slots: &mut crate::app::navigation::ControlSlots,
        rect: Rect,
        radius: f32,
    ) -> bool {
        control_slot_with(ui, self.focus, panel, slots, rect, radius)
    }

    pub(super) fn control_text_slot(
        &self,
        ui: &Ui,
        panel: Panel,
        slots: &mut crate::app::navigation::ControlSlots,
        res: &Response,
    ) {
        control_text_slot_with(ui, self.focus, panel, slots, res);
    }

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

    pub(super) fn show_paused_permission(&self, ui: &mut Ui, out: &mut Vec<Op>) {
        let s = self.strings;
        let (title, hint) = match self.access {
            AccessState::PausedUpdateReauth => (s.perm_updated_title, s.perm_updated_body),
            _ => (s.perm_paused_title, s.perm_paused_body),
        };
        if c::empty_state(
            ui,
            c::Icon::Shield,
            title,
            hint,
            Some(s.perm_configure_action),
        ) {
            out.push(Op::Run(Command::PermissionGuide));
        }
    }

    pub fn show(&self, panel: Panel, ui: &mut Ui, out: &mut Vec<Op>) {
        match panel {
            Panel::Search => search::show(self, ui, out),
            Panel::Server => http_panel::server(self, ui, out),
            Panel::Transfers => http_panel::log(self, ui, out),
            Panel::Events => {
                ui_kit::layers::retained(ui, panel, self.events.store.is_some(), |ui| {
                    self.events.show(ui, self.focus, out);
                });
                self.keep_open_menu(ui.ctx(), panel, out);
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
        if self.access.is_paused() {
            self.show_paused_permission(ui, out);
            return;
        }
        if let Some(request) = &self.model.disk {
            if panel == Panel::Map {
                emit_debounced_map_size(ui, request.size, out);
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
        self.keep_open_menu(ui.ctx(), panel, out);
    }

    fn disk_ready(&self) -> bool {
        let (Some(c), Some(d)) = (self.catalog, &self.model.disk) else {
            return false;
        };
        c.index(d.volume).is_some_and(|v| c.disk.matches(v, d))
    }
}

use c::table_cell as cell;

pub(super) fn entry_presence_key(key: Key) -> u64 {
    (u64::from(key.volume.0) << 32) | u64::from(key.entry.0)
}

pub(super) fn row_hover(ui: &Ui, r: Rect, hovered: bool) {
    c::table_row_hover(ui, r, hovered);
}

pub(super) fn row_selection_overlay(
    ui: &Ui,
    r: Rect,
    selection: ui_kit::motion::SelectionPresenceSample,
    hovered: bool,
    active_focus: bool,
) -> Option<c::SelectionStroke> {
    c::table_row_selection_overlay(ui, r, hovered, selection, active_focus)
}

#[derive(Clone, Copy)]
struct MapSizeDebounce {
    size: egui::Vec2,
    changed_at: f64,
    emitted: bool,
}

const MAP_SIZE_DEBOUNCE_SECS: f64 = 0.12;

/// Coalesce Treemap re-squarify requests while the window or split pane is actively resizing so
/// intermediate aspect ratios stretch affinely without triggering mid-resize strip flips.
fn emit_debounced_map_size(ui: &Ui, current_request_size: egui::Vec2, out: &mut Vec<Op>) {
    let size = ui.available_size();
    if size.min_elem() < 2. {
        return;
    }
    let key = ui.id().with("map-size-debounce");
    if (size - current_request_size).length_sq() <= 0.25 {
        ui.ctx().data_mut(|d| d.remove::<MapSizeDebounce>(key));
        return;
    }
    if current_request_size.min_elem() < 2. || ui_kit::theme::look(ui.ctx()).reduce_motion {
        ui.ctx().data_mut(|d| d.remove::<MapSizeDebounce>(key));
        out.push(Op::MapSize(size));
        return;
    }
    let now = ui.ctx().input(|i| i.time);
    let pending = ui.ctx().data(|d| d.get_temp::<MapSizeDebounce>(key));
    match pending {
        Some(mut p) if (p.size - size).length_sq() <= 0.25 => {
            if p.emitted {
                return;
            }
            let elapsed = now - p.changed_at;
            if elapsed >= MAP_SIZE_DEBOUNCE_SECS {
                p.emitted = true;
                ui.ctx().data_mut(|d| d.insert_temp(key, p));
                out.push(Op::MapSize(size));
            } else {
                let wait = (MAP_SIZE_DEBOUNCE_SECS - elapsed).max(1. / 60.);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(wait));
            }
        }
        _ => {
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    key,
                    MapSizeDebounce {
                        size,
                        changed_at: now,
                        emitted: false,
                    },
                );
            });
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(MAP_SIZE_DEBOUNCE_SECS));
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ScrollMetrics {
    pub offset: f64,
    pub viewport: f32,
    pub rect: Rect,
}

impl ScrollMetrics {
    pub(crate) fn load(ctx: &Context, key: Id, fallback_viewport: f32) -> Self {
        ctx.data(|d| d.get_temp::<Self>(key)).unwrap_or(Self {
            offset: 0.,
            viewport: fallback_viewport,
            rect: Rect::NOTHING,
        })
    }

    pub(crate) fn store(self, ctx: &Context, key: Id) {
        ctx.data_mut(|d| d.insert_temp(key, self));
    }
}

pub(crate) fn prepare_list_scroll(
    ui: &Ui,
    scroll_id: egui::Id,
    row_h: f32,
    total_rows: usize,
    target: Option<usize>,
    selected_idx: Option<usize>,
) -> (egui::ScrollArea, Option<f64>) {
    let spring_id = scroll_id.with("scroll-spring");
    let metrics = ScrollMetrics::load(
        ui.ctx(),
        scroll_id.with("metrics"),
        ui.available_height().max(row_h),
    );
    cancel_scroll_on_manual_input(ui.ctx(), spring_id, metrics.rect, target.is_some());
    if let Some(target_row) = target {
        chase_row_scroll(ui.ctx(), scroll_id, spring_id, metrics, target_row, row_h);
    }
    let scroll = egui::ScrollArea::vertical()
        .id_salt(scroll_id)
        .auto_shrink([false, false]);
    let max_scroll = (total_rows as f64 * f64::from(row_h) - f64::from(metrics.viewport)).max(0.);
    let explicit = step_row_scroll(
        ui.ctx(),
        scroll_id,
        spring_id,
        target.or(selected_idx),
        row_h,
        metrics.viewport,
        max_scroll,
    );
    (scroll, explicit)
}

/// Cancel an active vertical scroll spring immediately when the user takes over manually
/// with a mouse wheel, trackpad swipe, or scrollbar drag.
pub(crate) fn cancel_scroll_on_manual_input(
    ctx: &Context,
    spring_id: Id,
    scroll_rect: Rect,
    has_new_target: bool,
) {
    let wheel =
        ctx.input(|i| i.smooth_scroll_delta.y.abs() > 0.5 || i.raw_scroll_delta.y.abs() > 0.5);
    let pointer_drag = !has_new_target
        && scroll_rect.is_positive()
        && ctx.input(|i| {
            i.pointer.primary_down()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|pos| scroll_rect.contains(pos))
        });
    if wheel || pointer_drag {
        ui_kit::motion::ScalarTrack::cancel_scroll_spring(ctx, spring_id);
    }
}

/// Chase `target_row` smoothly into view using `Spring::ListSelection`, inheriting live momentum
/// from the gliding selection pill so viewport scrolling and the selection box stay seamlessly in sync.
pub(crate) fn chase_row_scroll(
    ctx: &Context,
    list_id: Id,
    spring_id: Id,
    metrics: ScrollMetrics,
    target_row: usize,
    row_h: f32,
) {
    let anchor =
        ui_kit::motion::ScalarTrack::scroll_spring_target(ctx, spring_id).unwrap_or(metrics.offset);
    let next = keep_row_visible(anchor, metrics.viewport, target_row, row_h);
    if (next - anchor).abs() > 0.5 {
        let max_travel = f64::from((metrics.viewport * 0.85).clamp(row_h * 4., row_h * 14.));
        ui_kit::motion::ScalarTrack::chase_scroll_matched(
            ctx,
            spring_id,
            c::list_selection_glide_id(list_id),
            metrics.offset,
            next,
            max_travel,
        );
    }
}

/// Step the list's scroll spring while keeping the smoothly gliding selection highlight locked
/// inside `[offset, offset + viewport]` even at maximum arrow-hold acceleration.
pub(crate) fn step_row_scroll(
    ctx: &Context,
    list_id: Id,
    spring_id: Id,
    primary_row: Option<usize>,
    row_h: f32,
    viewport: f32,
    max_scroll: f64,
) -> Option<f64> {
    ui_kit::motion::ScalarTrack::step_scroll_spring_synced(
        ctx,
        spring_id,
        c::list_selection_glide_id(list_id),
        primary_row,
        row_h,
        viewport,
        max_scroll,
    )
}

/// Minimal vertical scroll adjustment so `row_idx` stays cleanly inside the visible viewport
/// during keyboard arrow navigation without jarring center jumps.
pub(crate) fn keep_row_visible(offset: f64, viewport: f32, row_idx: usize, row_h: f32) -> f64 {
    let row_h64 = f64::from(row_h);
    let top = row_idx as f64 * row_h64;
    let bottom = top + row_h64;
    let vp = f64::from(viewport);
    if top < offset {
        top
    } else if bottom > offset + vp {
        (bottom - vp).max(0.)
    } else {
        offset
    }
}

/// Convert `Shift + vertical mouse wheel` into horizontal scroll delta for wide tables.
pub(super) fn shift_horiz_delta(ctx: &Context, rect: Option<Rect>) -> f32 {
    let Some(rect) = rect else {
        return 0.;
    };
    ctx.input(|i| {
        if i.modifiers.shift
            && !i.modifiers.command
            && i.pointer.hover_pos().is_some_and(|pos| rect.contains(pos))
            && i.smooth_scroll_delta.y.abs() > 0.1
            && i.smooth_scroll_delta.x.abs() <= 0.1
        {
            -i.smooth_scroll_delta.y
        } else {
            0.
        }
    })
}

pub(super) fn percentage_val_width(ctx: &Context) -> f32 {
    (ui_kit::text::measure_line(ctx, "99.9%", ui_kit::tokens::TextRole::MonoSmall, false)
        .width_pt
        .ceil()
        + 8.)
        .max(52.)
}

pub(super) fn percentage_split(rect: Rect, val_w: f32) -> (Rect, Rect) {
    rect.split_left_right_at_x((rect.right() - val_w).max(rect.left()))
}

pub(super) fn percentage_bar(ui: &Ui, id: Id, track: Rect, ratio: f32) {
    if track.width() > 16. {
        c::share_at_animated(
            ui,
            id,
            track.shrink2(egui::vec2(4., (track.height() - 8.) / 2.)),
            ratio,
            None,
        );
    }
}

pub(super) fn percentage_label(ui: &Ui, value: Rect, ratio: f32) {
    let p = ui_kit::tokens::palette(ui.ctx());
    let text = if ratio >= 1. {
        "100%".to_owned()
    } else {
        format!("{:.1}%", ratio * 100.)
    };
    c::compact_cell(ui, value, &text, p.text, true);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_map_size(
        ctx: &Context,
        t: f64,
        screen: egui::Vec2,
        request_size: egui::Vec2,
    ) -> Vec<Op> {
        let mut out = Vec::new();
        let _ = ctx.run(
            egui::RawInput {
                time: Some(t),
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, screen)),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        emit_debounced_map_size(ui, request_size, &mut out);
                    });
            },
        );
        out
    }

    #[test]
    fn map_size_debounce_coalesces_resize_frames_and_emits_once_settled() {
        let ctx = Context::default();
        ui_kit::tokens::apply(
            &ctx,
            ui_kit::tokens::Look::default(),
            ui_kit::tokens::Palette::new(false, ui_kit::tokens::Accent::Monochrome),
        );

        // Initial layout with zero request size emits immediately.
        let init = run_map_size(&ctx, 0.0, egui::vec2(800., 600.), egui::Vec2::ZERO);
        assert!(matches!(init.as_slice(), [Op::MapSize(s)] if *s == egui::vec2(800., 600.)));

        // Rapid live resize frames hold back intermediate sizes so Squarify doesn't flip mid-drag.
        let mut req = egui::vec2(800., 600.);
        for (i, w) in [760., 700., 620., 540., 480.].into_iter().enumerate() {
            let ops = run_map_size(&ctx, 0.02 * (i as f64 + 1.), egui::vec2(w, 600.), req);
            assert!(
                ops.is_empty(),
                "mid-resize frame {i} (w={w}) must stay debounced"
            );
        }

        // Still before debounce threshold: stays quiet.
        let before = run_map_size(&ctx, 0.18, egui::vec2(480., 600.), req);
        assert!(before.is_empty());

        // After settling >= 120 ms at final size, emits one Op::MapSize.
        let settled = run_map_size(&ctx, 0.25, egui::vec2(480., 600.), req);
        assert!(matches!(settled.as_slice(), [Op::MapSize(s)] if *s == egui::vec2(480., 600.)));
        req = egui::vec2(480., 600.);

        // Once matched, emits nothing more.
        assert!(run_map_size(&ctx, 0.30, egui::vec2(480., 600.), req).is_empty());
    }
}
