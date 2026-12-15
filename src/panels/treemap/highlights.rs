mod contours;
#[cfg(test)]
mod tests;

pub(super) use contours::{
    paint_treemap_multi_contours, paint_treemap_trash_contours, paint_treemap_trash_washes,
    trash_overlay_alpha,
};

use super::{
    geometry::{clip_concentric_bottom_corners, fill_concentric_block, stroke_concentric_block},
    viewport::CameraView,
};
use crate::{map::Block, panels::entry_presence_key};
use egui::{Mesh, Rect, Shape, Stroke, Ui, Vec2};
use fs_index::{GlobalEntryId as Key, VolumeId};
use std::sync::Arc;
use ui_kit::{
    motion::{KeyedFade, KeyedFadeSample, RectTrack, ScalarTrack, SelectionPresence, Spring},
    theme::{self, Palette, palette},
};

#[derive(Clone, Copy, Debug)]
pub(super) struct CanvasChrome {
    pub bounds: Rect,
    pub camera: CameraView,
    pub bottom_radius: f32,
    pub panel_focused: bool,
    pub animate: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Highlights {
    pub selected: Option<(Key, Rect)>,
    pub hover: Option<(Key, Rect)>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct TrackedHover {
    pub rect: Rect,
    pub alpha: f32,
}

#[derive(Clone, Copy)]
pub(super) struct HoverStyle {
    pub wash: egui::Color32,
    pub stroke: egui::Color32,
    pub halo: egui::Color32,
    pub monochrome: bool,
}

/// Resolve the Treemap's two completely independent highlight rectangles:
/// - `selected`: strictly locked to `model.selected` (preferring `primary`), never influenced by hover.
/// - `hover`: strictly follows the direct cursor block (or cross-panel `model.hover` from Disk Tree).
pub(super) fn resolve_highlight_rects(
    blocks: &[Block],
    volume: VolumeId,
    origin: Vec2,
    model: &crate::browser::Model,
    hovered: Option<Block>,
) -> Highlights {
    if model.selected.is_empty() && model.hover.is_none() && hovered.is_none() {
        return Highlights {
            selected: None,
            hover: None,
        };
    }
    let mut selected_primary = None;
    let mut selected_fallback = None;
    let mut cross_hovered = None;
    for b in blocks {
        if b.aggregate && b.expanded {
            continue;
        }
        let key = Key {
            volume,
            entry: b.id,
        };
        if model.selected.primary == Some(key) {
            selected_primary = Some((key, b.rect.translate(origin)));
        } else if selected_fallback.is_none() && model.selected.contains(key) {
            selected_fallback = Some((key, b.rect.translate(origin)));
        }
        if hovered.is_none() && model.hover == Some(key) {
            cross_hovered = Some((key, b.rect.translate(origin)));
        }
    }
    let selected = selected_primary.or(selected_fallback);
    let hover = hovered
        .map(|b| {
            (
                Key {
                    volume,
                    entry: b.id,
                },
                b.rect.translate(origin),
            )
        })
        .or(cross_hovered);
    Highlights { selected, hover }
}

pub(super) fn treemap_hover_style(p: Palette) -> HoverStyle {
    let is_gray = |c: egui::Color32| {
        let [r, g, b, _] = c.to_array();
        r.max(g).max(b) - r.min(g).min(b) < 20
    };
    let monochrome = is_gray(p.accent[0]) && is_gray(p.accent[1]);
    if monochrome {
        if p.dark {
            HoverStyle {
                wash: p.switch_knob.gamma_multiply(0.14),
                stroke: p.accent[1].gamma_multiply(0.92),
                halo: p.on_accent.gamma_multiply(0.65),
                monochrome: true,
            }
        } else {
            HoverStyle {
                wash: p.switch_knob.gamma_multiply(0.24),
                stroke: p.switch_knob,
                halo: p.accent[0].gamma_multiply(0.45),
                monochrome: true,
            }
        }
    } else {
        HoverStyle {
            wash: theme::mix(p.switch_knob, p.accent[1], 0.28).gamma_multiply(if p.dark {
                0.14
            } else {
                0.22
            }),
            stroke: p.accent[1],
            halo: theme::contrast_ink(p.accent[1]).gamma_multiply(0.75),
            monochrome: false,
        }
    }
}

/// Returns `true` when the canvas dimensions are stable (animations allowed), or `false` during
/// live window / split-divider resizes so highlights snap 1:1 immediately.
pub(super) fn canvas_size_stable(ui: &Ui, bounds: Rect) -> bool {
    let size_key = ui.id().with("map-last-size");
    let prev_size = ui.ctx().data_mut(|d| {
        let old = d.get_temp::<Vec2>(size_key);
        d.insert_temp(size_key, bounds.size());
        old
    });
    prev_size.is_none_or(|s| (s - bounds.size()).length_sq() <= 0.25)
}

/// Clear all transient hover, single-selection, and multi-selection ghosts when switching to a
/// different directory or volume so outlines from the previous folder never float over new blocks.
pub(super) fn forget_highlights(ui: &Ui) {
    let ctx = ui.ctx();
    let id = ui.id();
    RectTrack::forget(ctx, id.with("map-hovered"));
    ScalarTrack::forget(ctx, id.with("map-hover-alpha"));
    KeyedFade::forget(ctx, id.with("map-single-sel"));
    SelectionPresence::forget(ctx, id.with("map-sel-presence"));
    ctx.data_mut(|d| {
        d.remove::<Rect>(id.with("map-hover-last-local"));
    });
    contours::forget_contours(ui);
}

/// Track Treemap hover with smooth full-perimeter glide plus symmetric fade-in on canvas enter
/// and fade-out on canvas leave. Live window/divider resizes snap 1:1 immediately.
pub(super) fn track_treemap_hover(
    ui: &Ui,
    bounds: Rect,
    highlights: Highlights,
    animate: bool,
) -> Option<TrackedHover> {
    let origin = bounds.min.to_vec2();
    let hover_id = ui.id().with("map-hovered");
    let alpha_id = ui.id().with("map-hover-alpha");
    let last_id = ui.id().with("map-hover-last-local");
    let has_hover = highlights.hover.is_some();
    let prev_local = ui.ctx().data(|d| d.get_temp::<Rect>(last_id));

    let (raw_alpha, _) = ScalarTrack::spring_tracked_if(
        ui.ctx(),
        alpha_id,
        f32::from(has_hover),
        f32::from(has_hover),
        if has_hover {
            Spring::Snappy
        } else {
            Spring::Layout
        },
        animate,
    );
    let alpha = raw_alpha.clamp(0., 1.);

    if let Some((_, rect)) = highlights.hover {
        let local = rect.translate(-origin);
        let glide = animate && prev_local.is_some();
        let tracked_local =
            RectTrack::spring(ui.ctx(), hover_id, local, glide, Spring::ListSelection);
        ui.ctx().data_mut(|d| d.insert_temp(last_id, tracked_local));
        let screen = tracked_local.translate(origin);
        (screen.is_positive() && alpha > 0.002).then_some(TrackedHover {
            rect: screen,
            alpha,
        })
    } else if animate && alpha > 0.002 {
        let local = prev_local?;
        let tracked_local =
            RectTrack::spring(ui.ctx(), hover_id, local, true, Spring::ListSelection);
        ui.ctx().data_mut(|d| d.insert_temp(last_id, tracked_local));
        let screen = tracked_local.translate(origin);
        screen.is_positive().then_some(TrackedHover {
            rect: screen,
            alpha,
        })
    } else {
        RectTrack::forget(ui.ctx(), hover_id);
        ui.ctx().data_mut(|d| d.remove::<Rect>(last_id));
        None
    }
}

/// Step per-key single-selection fade springs so `None <-> Single`, `Single A <-> Single B`,
/// `Single <-> Multi`, and rapid clicks all fade in and fade out cleanly.
pub(super) fn step_single_selection(
    ui: &Ui,
    bounds: Rect,
    selected: Option<(Key, Rect)>,
    animate: bool,
) -> Vec<KeyedFadeSample> {
    let origin = bounds.min.to_vec2();
    let active = selected.map(|(k, r)| (entry_presence_key(k), r.translate(-origin)));
    KeyedFade::step(
        ui.ctx(),
        ui.id().with("map-single-sel"),
        active,
        animate,
        Spring::Bouncy,
        Spring::Layout,
    )
}

pub(super) fn paint_treemap_hover_wash(
    ui: &Ui,
    cam: CameraView,
    bottom_radius: f32,
    tracked_hover: Option<TrackedHover>,
) {
    let Some(tracked) = tracked_hover else {
        return;
    };
    if tracked.alpha <= 0.002 {
        return;
    }
    let bounds = cam.bounds;
    let screen_rect = cam.rect_to_screen(tracked.rect.translate(-bounds.min.to_vec2()));
    if !screen_rect.intersects(bounds) {
        return;
    }
    let style = treemap_hover_style(palette(ui.ctx()));
    let painter = ui.painter().with_clip_rect(bounds);
    fill_concentric_block(
        &painter,
        screen_rect,
        bounds,
        bottom_radius,
        style.wash.gamma_multiply(tracked.alpha),
    );
}

fn append_wash_quad(mesh: &mut Mesh, rect: Rect, bounds: Rect, corner_r: f32, ink: egui::Color32) {
    let touches_corner = corner_r > 0.5
        && rect.bottom() > bounds.bottom() - corner_r
        && (rect.left() < bounds.left() + corner_r || rect.right() > bounds.right() - corner_r);
    if !touches_corner {
        let start = mesh.vertices.len() as u32;
        for pt in [
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            rect.left_bottom(),
        ] {
            mesh.colored_vertex(pt, ink);
        }
        mesh.add_triangle(start, start + 1, start + 2);
        mesh.add_triangle(start, start + 2, start + 3);
        return;
    }
    let poly = [
        (rect.left_top(), [0.; 4]),
        (rect.right_top(), [0.; 4]),
        (rect.right_bottom(), [0.; 4]),
        (rect.left_bottom(), [0.; 4]),
    ]
    .into_iter()
    .collect();
    let clipped = clip_concentric_bottom_corners(poly, rect, bounds, corner_r, 0.);
    if clipped.len() >= 3 {
        let start = mesh.vertices.len() as u32;
        for (pt, _) in &clipped {
            mesh.colored_vertex(*pt, ink);
        }
        for i in 1..(clipped.len() as u32 - 1) {
            mesh.add_triangle(start, start + i, start + i + 1);
        }
    }
}

/// Paint subtle per-block selection washes for both multi-selected blocks (via `SelectionPresence`)
/// and single-selected blocks (via `KeyedFade`) underneath block labels.
pub(super) fn paint_treemap_selection_washes(
    ui: &Ui,
    blocks: &[Block],
    cam: CameraView,
    bottom_radius: f32,
    model: &crate::browser::Model,
    single_samples: &[KeyedFadeSample],
) {
    let bounds = cam.bounds;
    let p = palette(ui.ctx());
    let disk = model.disk.as_ref().expect("active disk");
    let multi_active = model.selected.len() > 1;
    let mut presence = SelectionPresence::begin(
        ui.ctx(),
        ui.id().with("map-sel-presence"),
        model.selected.revision(),
        None,
    );
    let corner_r = bottom_radius.clamp(0., bounds.width().min(bounds.height()) * 0.5);
    let multi_alpha = if p.dark { 0.15 } else { 0.11 };
    let mut wash_mesh = Mesh::default();
    for b in blocks {
        if b.expanded {
            continue;
        }
        let key = Key {
            volume: disk.volume,
            entry: b.id,
        };
        let item_key = entry_presence_key(key) | if b.aggregate { 1_u64 << 63 } else { 0 };
        let selected = multi_active && model.selected.contains(key);
        let sample = presence.sample(item_key, selected);
        if !sample.visible() {
            continue;
        }
        let mut rect = cam.rect_to_screen(b.rect);
        if !rect.intersects(bounds) {
            continue;
        }
        if !sample.entering && rect.width() >= 8. && rect.height() >= 8. {
            rect = rect.shrink((1. - sample.progress) * 1.5);
        }
        if !rect.is_positive() {
            continue;
        }
        let pulse = if sample.entering && sample.progress < 0.995 {
            sample.progress * (1. - sample.progress) * 4. * 0.14
        } else {
            0.
        };
        let ink = p.accent[0].gamma_multiply(multi_alpha * sample.progress + pulse);
        append_wash_quad(&mut wash_mesh, rect, bounds, corner_r, ink);
    }
    presence.finish();

    let single_base = if p.dark { 0.09 } else { 0.065 };
    for s in single_samples {
        if s.alpha <= 0.002 {
            continue;
        }
        let mut rect = cam.rect_to_screen(s.rect);
        if !rect.intersects(bounds) {
            continue;
        }
        if !s.active && rect.width() >= 8. && rect.height() >= 8. {
            rect = rect.shrink((1. - s.alpha) * 1.5);
        }
        if !rect.is_positive() {
            continue;
        }
        let pulse = if s.active && s.alpha < 0.995 {
            s.alpha * (1. - s.alpha) * 4. * 0.10
        } else {
            0.
        };
        let ink = p.accent[0].gamma_multiply(single_base * s.alpha + pulse);
        append_wash_quad(&mut wash_mesh, rect, bounds, corner_r, ink);
    }

    if !wash_mesh.vertices.is_empty() {
        ui.painter()
            .with_clip_rect(bounds)
            .add(Shape::Mesh(Arc::new(wash_mesh)));
    }
}

fn paint_treemap_single_selection(
    ui: &Ui,
    painter: &egui::Painter,
    chrome: CanvasChrome,
    highlights: Highlights,
    samples: &[KeyedFadeSample],
    monochrome: bool,
) {
    let p = palette(ui.ctx());
    let hovered_key = highlights.hover.map(|(k, _)| entry_presence_key(k));
    let (base_halo_w, base_core_w) = if chrome.panel_focused {
        (3.0_f32, 2.0_f32)
    } else {
        (2.75_f32, 1.75_f32)
    };
    for s in samples {
        if s.alpha <= 0.002 {
            continue;
        }
        let base_rect = chrome.camera.rect_to_screen(s.rect);
        if !base_rect.intersects(chrome.bounds) {
            continue;
        }
        let inset = if s.active {
            if base_rect.width() >= 14. && base_rect.height() >= 14. {
                (1. - s.alpha) * 1.8
            } else {
                0.
            }
        } else if base_rect.width() >= 12. && base_rect.height() >= 12. {
            (1. - s.alpha) * 1.5
        } else {
            0.
        };
        let rect = base_rect.shrink(inset);
        if !rect.is_positive() {
            continue;
        }
        let same_target = s.active && hovered_key == Some(s.key);
        let sel_color = if same_target && !monochrome {
            theme::mix(p.accent[0], p.accent[1], 0.25)
        } else {
            p.accent[0]
        };
        let bounce = (s.raw - 1.0).max(0.0);
        let stroke_boost = if s.active { 1.0 + bounce * 1.2 } else { 1.0 };
        let halo = theme::contrast_ink(sel_color).gamma_multiply(0.85 * s.alpha);
        stroke_concentric_block(
            painter,
            rect,
            chrome.bounds,
            chrome.bottom_radius,
            0.,
            Stroke::new(base_halo_w * stroke_boost, halo),
        );
        stroke_concentric_block(
            painter,
            rect,
            chrome.bounds,
            chrome.bottom_radius,
            0.5,
            Stroke::new(
                base_core_w * stroke_boost,
                sel_color.gamma_multiply(s.alpha),
            ),
        );
    }
}

pub(super) fn paint_treemap_highlights(
    ui: &Ui,
    chrome: CanvasChrome,
    highlights: Highlights,
    single_samples: &[KeyedFadeSample],
    tracked_hover: Option<TrackedHover>,
) {
    let p = palette(ui.ctx());
    let style = treemap_hover_style(p);
    let painter = ui.painter().with_clip_rect(chrome.bounds);
    let same_target = highlights
        .selected
        .zip(highlights.hover)
        .is_some_and(|((sel_key, _), (hov_key, _))| sel_key == hov_key);

    paint_treemap_single_selection(
        ui,
        &painter,
        chrome,
        highlights,
        single_samples,
        style.monochrome,
    );

    if let Some(tracked) = tracked_hover {
        let origin = chrome.bounds.min.to_vec2();
        let tracked_screen = chrome
            .camera
            .rect_to_screen(tracked.rect.translate(-origin));
        let active_sel_alpha = single_samples
            .iter()
            .rev()
            .find(|s| s.active)
            .map_or(0., |s| s.alpha);
        let overlap_alpha = if let Some((_, sel_rect)) = highlights.selected.filter(|_| same_target)
        {
            let sel_screen = chrome.camera.rect_to_screen(sel_rect.translate(-origin));
            let dist = (tracked_screen.min - sel_screen.min)
                .length()
                .max((tracked_screen.max - sel_screen.max).length());
            ((dist - 0.5) / 6.).clamp(0., 1.).max(1. - active_sel_alpha)
        } else {
            1.
        };
        let alpha = tracked.alpha * overlap_alpha;
        if alpha > 0.02 && tracked_screen.intersects(chrome.bounds) {
            stroke_concentric_block(
                &painter,
                tracked_screen,
                chrome.bounds,
                chrome.bottom_radius,
                0.,
                Stroke::new(2.5_f32, style.halo.gamma_multiply(alpha)),
            );
            stroke_concentric_block(
                &painter,
                tracked_screen,
                chrome.bounds,
                chrome.bottom_radius,
                0.5,
                Stroke::new(1.5_f32, style.stroke.gamma_multiply(alpha)),
            );
        }
    }
}
