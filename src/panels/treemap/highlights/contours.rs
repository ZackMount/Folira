use super::{CanvasChrome, append_wash_quad};
use crate::{map::Block, panels::treemap::union};
use egui::{Mesh, Pos2, Rect, Shape, Stroke, Ui, Vec2};
use fs_index::{GlobalEntryId as Key, VolumeId, VolumeIndex as Index};
use std::sync::Arc;
use ui_kit::{
    motion::{
        DurationPreset, Easing, ScalarTrack, Spring, WaveClock, request_repaint_if_visible,
        wave_ease,
    },
    theme::{self, Palette, palette},
};

#[derive(Clone)]
pub(super) struct TrashContourCache {
    blocks: Arc<Vec<Block>>,
    index_rev: (u64, u64),
    trash_epoch: u64,
    bounds_size: Vec2,
    bottom_radius_bits: u32,
    pub leaf_rects: Arc<Vec<Rect>>,
    pub contours: Arc<Vec<Vec<Pos2>>>,
    fade_leaf_rects: Arc<Vec<Rect>>,
    fade_contours: Arc<Vec<Vec<Pos2>>>,
}

#[derive(Clone)]
struct MultiSelectCache {
    blocks: Arc<Vec<Block>>,
    bounds_size: Vec2,
    bottom_radius_bits: u32,
    selection_rev: u64,
    contours: Arc<Vec<Vec<Pos2>>>,
}

#[derive(Clone)]
struct DepartingContour {
    contours: Arc<Vec<Vec<Pos2>>>,
    clock: WaveClock,
}

#[derive(Clone, Default)]
struct MultiContourState {
    last_rev: u64,
    sample_keys: Vec<Key>,
    active_contours: Option<Arc<Vec<Vec<Pos2>>>>,
    bounds_size: Vec2,
    departing: Vec<DepartingContour>,
}

pub(super) fn forget_contours(ui: &Ui) {
    let ctx = ui.ctx();
    let id = ui.id();
    ScalarTrack::forget(ctx, id.with("map-multi-contour-alpha"));
    ScalarTrack::forget(ctx, id.with("map-trash-contour-alpha"));
    ctx.data_mut(|d| {
        d.remove::<MultiContourState>(id.with("map-multi-contour-state"));
        d.remove::<MultiSelectCache>(id.with("multi-select-contours"));
        d.remove::<TrashContourCache>(id.with("trash-contours"));
    });
}

pub(super) fn trash_overlay_cached(
    ui: &Ui,
    blocks: &Arc<Vec<Block>>,
    index: &Index,
    bounds: Rect,
    bottom_radius: f32,
) -> TrashContourCache {
    let key = ui.id().with("trash-contours");
    let index_rev = index.revision();
    let trash_epoch = index.trash_epoch();
    let size = bounds.size();
    let bottom_radius_bits = bottom_radius.to_bits();
    let prev = ui.ctx().data(|d| d.get_temp::<TrashContourCache>(key));
    if let Some(hit) = &prev
        && Arc::ptr_eq(&hit.blocks, blocks)
        && hit.index_rev == index_rev
        && hit.trash_epoch == trash_epoch
        && hit.bounds_size == size
        && hit.bottom_radius_bits == bottom_radius_bits
    {
        return hit.clone();
    }
    let same_layout = prev.as_ref().is_some_and(|hit| {
        Arc::ptr_eq(&hit.blocks, blocks)
            && hit.index_rev == index_rev
            && hit.bounds_size == size
            && hit.bottom_radius_bits == bottom_radius_bits
    });
    let local_bounds = Rect::from_min_size(Pos2::ZERO, size);
    let rects = union::trash_block_rects(blocks, index);
    let contours = Arc::new(union::union_contours(
        &rects,
        Vec2::ZERO,
        local_bounds,
        bottom_radius,
    ));
    let leaf_rects = if contours.is_empty() {
        Arc::new(Vec::new())
    } else {
        Arc::new(
            blocks
                .iter()
                .filter(|b| {
                    (b.aggregate || !index.is_dir(b.id) || !b.expanded)
                        && crate::browser::is_in_trash(index, b.id)
                })
                .map(|b| b.rect)
                .collect(),
        )
    };
    let (fade_leaf_rects, fade_contours) = if !contours.is_empty() {
        (leaf_rects.clone(), contours.clone())
    } else if same_layout && let Some(hit) = prev {
        (hit.fade_leaf_rects, hit.fade_contours)
    } else {
        (Arc::new(Vec::new()), Arc::new(Vec::new()))
    };
    let entry = TrashContourCache {
        blocks: blocks.clone(),
        index_rev,
        trash_epoch,
        bounds_size: size,
        bottom_radius_bits,
        leaf_rects,
        contours,
        fade_leaf_rects,
        fade_contours,
    };
    ui.ctx().data_mut(|d| {
        d.insert_temp(key, entry.clone());
    });
    entry
}

/// Paint a subtle translucent red wash over blocks in macOS Trash (underneath labels) plus
/// cached merged red outer contours (above labels, below active selection/hover).
pub(in crate::panels::treemap) fn paint_treemap_trash_washes(
    ui: &Ui,
    index: &Index,
    blocks: &Arc<Vec<Block>>,
    bounds: Rect,
    bottom_radius: f32,
    alpha: f32,
) {
    if alpha <= 0.002 {
        return;
    }
    let cache = trash_overlay_cached(ui, blocks, index, bounds, bottom_radius);
    let leaf_rects = if cache.leaf_rects.is_empty() {
        &cache.fade_leaf_rects
    } else {
        &cache.leaf_rects
    };
    if leaf_rects.is_empty() {
        return;
    }
    let p = palette(ui.ctx());
    let origin = bounds.min.to_vec2();
    let corner_r = bottom_radius.clamp(0., bounds.width().min(bounds.height()) * 0.5);
    let wash = p
        .red
        .gamma_multiply((if p.dark { 0.09 } else { 0.065 }) * alpha);
    let mut mesh = Mesh::default();
    for r in leaf_rects.iter() {
        let rect = r.translate(origin);
        if rect.is_positive() {
            append_wash_quad(&mut mesh, rect, bounds, corner_r, wash);
        }
    }
    if !mesh.vertices.is_empty() {
        ui.painter()
            .with_clip_rect(bounds)
            .add(Shape::Mesh(Arc::new(mesh)));
    }
}

pub(in crate::panels::treemap) fn trash_overlay_alpha(
    ui: &Ui,
    index: &Index,
    blocks: &Arc<Vec<Block>>,
    chrome: CanvasChrome,
    scene_settled: bool,
) -> f32 {
    let cache = trash_overlay_cached(ui, blocks, index, chrome.bounds, chrome.bottom_radius);
    let target = f32::from(scene_settled && !cache.contours.is_empty());
    let alpha_id = ui.id().with("map-trash-contour-alpha");
    if chrome.animate {
        ScalarTrack::sample(
            ui.ctx(),
            alpha_id,
            target,
            DurationPreset::Fast,
            Easing::EaseOutCubic,
        )
    } else {
        ScalarTrack::snap(ui.ctx(), alpha_id, target)
    }
}

pub(in crate::panels::treemap) fn paint_treemap_trash_contours(
    ui: &Ui,
    index: &Index,
    blocks: &Arc<Vec<Block>>,
    chrome: CanvasChrome,
    alpha: f32,
) {
    if alpha <= 0.002 {
        return;
    }
    let cache = trash_overlay_cached(ui, blocks, index, chrome.bounds, chrome.bottom_radius);
    let contours = if cache.contours.is_empty() {
        &cache.fade_contours
    } else {
        &cache.contours
    };
    if contours.is_empty() {
        return;
    }
    let p = palette(ui.ctx());
    let origin = chrome.bounds.min.to_vec2();
    let painter = ui.painter().with_clip_rect(chrome.bounds);
    let red = p.red.gamma_multiply(alpha);
    let halo = theme::contrast_ink(p.red).gamma_multiply(0.75 * alpha);
    paint_contour_loops(&painter, contours, origin, 2.75, 1.75, halo, red);
}

fn multi_select_local_contours(
    ui: &Ui,
    blocks: &Arc<Vec<Block>>,
    index: &Index,
    volume: VolumeId,
    selected: &crate::browser::Selection,
    bounds: Rect,
    bottom_radius: f32,
) -> Arc<Vec<Vec<Pos2>>> {
    let key = ui.id().with("multi-select-contours");
    let bottom_radius_bits = bottom_radius.to_bits();
    let rev = selected.revision();
    let size = bounds.size();
    if let Some(hit) = ui.ctx().data(|d| d.get_temp::<MultiSelectCache>(key))
        && Arc::ptr_eq(&hit.blocks, blocks)
        && hit.bounds_size == size
        && hit.bottom_radius_bits == bottom_radius_bits
        && hit.selection_rev == rev
    {
        return hit.contours;
    }
    let local_bounds = Rect::from_min_size(Pos2::ZERO, size);
    let rects = union::selected_block_rects(blocks, index, volume, selected);
    let contours = Arc::new(union::union_contours(
        &rects,
        Vec2::ZERO,
        local_bounds,
        bottom_radius,
    ));
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            key,
            MultiSelectCache {
                blocks: blocks.clone(),
                bounds_size: size,
                bottom_radius_bits,
                selection_rev: rev,
                contours: contours.clone(),
            },
        );
    });
    contours
}

fn paint_contour_loops(
    painter: &egui::Painter,
    contours: &[Vec<Pos2>],
    origin: Vec2,
    halo_w: f32,
    core_w: f32,
    halo: egui::Color32,
    accent: egui::Color32,
) {
    for pts in contours {
        let translated: Vec<Pos2> = pts.iter().map(|p| *p + origin).collect();
        painter.add(Shape::closed_line(
            translated.clone(),
            Stroke::new(halo_w, halo),
        ));
        painter.add(Shape::closed_line(translated, Stroke::new(core_w, accent)));
    }
}

fn update_multi_contour_state(
    ui: &Ui,
    state: &mut MultiContourState,
    blocks: &[Block],
    disk_volume: VolumeId,
    model: &crate::browser::Model,
    current_contours: Option<&Arc<Vec<Vec<Pos2>>>>,
    chrome: CanvasChrome,
) -> bool {
    const MAX_GHOSTS: usize = 2;
    let size = chrome.bounds.size();
    let size_same = (state.bounds_size - size).length_sq() <= 0.25;
    if !chrome.animate || !size_same {
        state.departing.clear();
        state.active_contours = None;
        state.sample_keys.clear();
    }

    let rev = model.selected.revision();
    let mut restart_enter = false;
    if let Some(contours) = current_contours {
        if state.last_rev != rev || state.active_contours.is_none() {
            let disjoint = !state.sample_keys.is_empty()
                && !state
                    .sample_keys
                    .iter()
                    .any(|k| model.selected.contains(*k));
            if chrome.animate
                && disjoint
                && size_same
                && let Some(old) = state.active_contours.take()
                && let Some(clock) = WaveClock::start(ui.ctx())
            {
                state.departing.push(DepartingContour {
                    contours: old,
                    clock,
                });
                restart_enter = true;
            }
            state.sample_keys = blocks
                .iter()
                .map(|b| Key {
                    volume: disk_volume,
                    entry: b.id,
                })
                .filter(|k| model.selected.contains(*k))
                .take(64)
                .collect();
            state.last_rev = rev;
        }
        state.active_contours = Some(contours.clone());
    } else {
        if let Some(old) = state.active_contours.take() {
            if chrome.animate
                && size_same
                && let Some(clock) = WaveClock::start(ui.ctx())
            {
                state.departing.push(DepartingContour {
                    contours: old,
                    clock,
                });
            }
            state.sample_keys.clear();
            state.last_rev = rev;
        }
        restart_enter = true;
    }
    state.bounds_size = size;
    while state.departing.len() > MAX_GHOSTS {
        state.departing.remove(0);
    }
    restart_enter
}

fn paint_departing_contours(
    ui: &Ui,
    painter: &egui::Painter,
    state: &mut MultiContourState,
    origin: Vec2,
    halo_w: f32,
    core_w: f32,
    palette_values: Palette,
) {
    const EXIT_DURATION: f32 = 0.22;
    let mut ghost_animating = false;
    state.departing.retain(|ghost| {
        let Some(elapsed) = ghost.clock.elapsed(ui.ctx()) else {
            return false;
        };
        let t = wave_ease(elapsed, 0., EXIT_DURATION, Easing::EaseOutCubic);
        if t >= 1.0 {
            return false;
        }
        ghost_animating = true;
        let alpha = (1.0 - t).powf(1.2);
        let accent = palette_values.accent[0].gamma_multiply(alpha);
        let halo = theme::contrast_ink(palette_values.accent[0]).gamma_multiply(0.85 * alpha);
        paint_contour_loops(
            painter,
            &ghost.contours,
            origin,
            halo_w,
            core_w,
            halo,
            accent,
        );
        true
    });
    if ghost_animating {
        request_repaint_if_visible(ui.ctx());
    }
}

pub(in crate::panels::treemap) fn paint_treemap_multi_contours(
    ui: &Ui,
    index: &Index,
    blocks: &Arc<Vec<Block>>,
    chrome: CanvasChrome,
    model: &crate::browser::Model,
) {
    let disk = model.disk.as_ref().expect("active disk");
    let multi_active = model.selected.len() > 1;
    let origin = chrome.bounds.min.to_vec2();
    let state_id = ui.id().with("map-multi-contour-state");
    let alpha_id = ui.id().with("map-multi-contour-alpha");

    let current_contours = multi_active.then(|| {
        multi_select_local_contours(
            ui,
            blocks,
            index,
            disk.volume,
            &model.selected,
            chrome.bounds,
            chrome.bottom_radius,
        )
    });

    let mut state = ui
        .ctx()
        .data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<MultiContourState>(state_id)));
    let restart_enter = update_multi_contour_state(
        ui,
        &mut state,
        blocks,
        disk.volume,
        model,
        current_contours.as_ref(),
        chrome,
    );

    let palette_values = palette(ui.ctx());
    let (base_halo_w, base_core_w) = if chrome.panel_focused {
        (3.0_f32, 1.85_f32)
    } else {
        (2.75_f32, 1.6_f32)
    };
    let painter = ui.painter().with_clip_rect(chrome.bounds);
    paint_departing_contours(
        ui,
        &painter,
        &mut state,
        origin,
        base_halo_w,
        base_core_w,
        palette_values,
    );
    ui.ctx().data_mut(|d| d.insert_temp(state_id, state));

    if restart_enter {
        ScalarTrack::clear_spring(ui.ctx(), alpha_id);
    }
    if !multi_active {
        return;
    }
    let (raw_alpha, _) = ScalarTrack::spring_tracked_if(
        ui.ctx(),
        alpha_id,
        0.12,
        1.,
        Spring::Bouncy,
        chrome.animate,
    );
    let alpha = raw_alpha.clamp(0., 1.);
    if alpha > 0.002
        && let Some(contours) = current_contours
    {
        let bounce = (raw_alpha - 1.0).max(0.0);
        let boost = 1.0 + bounce * 1.0;
        let accent = palette_values.accent[0].gamma_multiply(alpha);
        let halo = theme::contrast_ink(palette_values.accent[0]).gamma_multiply(0.85 * alpha);
        paint_contour_loops(
            &painter,
            &contours,
            origin,
            base_halo_w * boost,
            base_core_w * boost,
            halo,
            accent,
        );
    }
}
