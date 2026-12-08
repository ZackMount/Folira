use super::{
    AnimatedLabel, BlendKind, CLEAR_ALL_DURATION, DepartingBlock, DepartingLabelFrame,
    INITIAL_LOAD_DURATION, MeshBlend, REFLOW_DURATION, ReflowData, RelocatedOld, RootKey,
    SceneFrame, SceneInput, SceneOverlay, SceneTransition, TreemapScene, block_key,
    build_transition, collect_departing_blocks, lerp_rect, multiply_colors, scale_rect_around,
    snapshot_colors, transform_mesh_scale,
};
use crate::{
    disk::Request,
    panels::treemap::{geometry, labels},
};
use egui::{Color32, Mesh, Pos2, Rect, Shape, Ui, Vec2};
use std::sync::Arc;
use ui_kit::{
    motion::{Easing, WaveClock, request_repaint_if_visible, wave_ease},
    theme::palette,
};

fn collect_scaled_labels(
    input: &SceneInput<'_>,
    colors: &[[Color32; 4]],
    containers: &[bool],
    scale: f32,
    alpha: f32,
) -> Vec<AnimatedLabel> {
    if alpha <= 0.005 {
        return Vec::new();
    }
    let bounds = input.bounds;
    let origin = bounds.min.to_vec2();
    let pivot = bounds.center();
    let mut out = Vec::new();
    for (idx, &b) in input.blocks.iter().enumerate() {
        if containers.get(idx).copied().unwrap_or(false) {
            continue;
        }
        let base = b.rect.translate(origin);
        let screen = if (scale - 1.0).abs() <= 1e-4 {
            base
        } else {
            scale_rect_around(base, pivot, scale)
        };
        if screen.width() >= 34. && screen.height() >= 14. && screen.intersects(bounds) {
            out.push(AnimatedLabel {
                block_index: idx,
                screen_rect: screen,
                body_fill: colors[idx][1],
                alpha,
            });
        }
    }
    out
}

/// Paint collapsing departing blocks smoothly down to `0` scale (`1.0 -> 0.0`) with strict
/// fade-out (`1.0 -> 0.0`) pinned at each block's own center (zero translation).
fn paint_collapsing_blocks(
    ctx: &egui::Context,
    departing: &[DepartingBlock],
    duration: f32,
    bounds: Rect,
    bottom_radius: f32,
) -> (Option<Shape>, Vec<DepartingLabelFrame>) {
    const MAX_DEPARTING_LABELS: usize = 24;
    let origin = bounds.min.to_vec2();
    let corner_r = bottom_radius.clamp(0., bounds.width().min(bounds.height()) * 0.5);
    let mut mesh = Mesh::default();
    let mut out_labels = Vec::new();
    mesh.reserve_vertices(departing.len() * 4);
    mesh.reserve_triangles(departing.len() * 2);
    for dep in departing {
        let Some(elapsed) = dep.clock.elapsed(ctx) else {
            continue;
        };
        let t_scale = wave_ease(elapsed, 0., duration, Easing::EaseOutCubic);
        let t_fade = wave_ease(elapsed, 0., duration, Easing::EaseInOut);
        let scale = (1. - t_scale).powf(1.2);
        let remain = 1. - t_fade;
        if t_fade >= 1. || scale <= 0.01 || remain <= 0.005 {
            continue;
        }
        let screen = scale_rect_around(dep.rect, dep.rect.center(), scale).translate(origin);
        if !screen.is_positive() || !screen.intersects(bounds) {
            continue;
        }
        let seam = if dep.is_container || screen.width() < 6. || screen.height() < 6. {
            0.
        } else {
            0.35
        };
        geometry::append_block_to_mesh(
            &mut mesh,
            screen,
            bounds,
            corner_r,
            seam,
            multiply_colors(dep.colors, remain),
        );
        if out_labels.len() < MAX_DEPARTING_LABELS
            && remain > 0.04
            && screen.width() >= 28.
            && screen.height() >= 12.
            && let Some(label) = &dep.label
        {
            out_labels.push(DepartingLabelFrame {
                screen_rect: screen,
                layout_rect: dep.rect.translate(origin),
                body_fill: dep.colors[1],
                alpha: remain,
                label: label.clone(),
            });
        }
    }
    let shape = (!mesh.vertices.is_empty()).then(|| Shape::Mesh(Arc::new(mesh)));
    (shape, out_labels)
}

fn append_relocated_old(
    mesh: &mut Mesh,
    relocated_old: &[RelocatedOld],
    bounds: Rect,
    corner_r: f32,
) {
    let origin = bounds.min.to_vec2();
    for old in relocated_old {
        if old.is_container {
            continue;
        }
        let screen = old.rect.translate(origin);
        if !screen.is_positive() || !screen.intersects(bounds) {
            continue;
        }
        let seam = if screen.width() < 6. || screen.height() < 6. {
            0.
        } else {
            0.35
        };
        geometry::append_block_to_mesh(mesh, screen, bounds, corner_r, seam, old.colors);
    }
}

struct ReflowMeshes {
    containers: Mesh,
    base_leaves: Mesh,
    fade_leaves: Mesh,
    labels: Vec<AnimatedLabel>,
}

fn build_reflow_meshes(
    data: &ReflowData,
    t_scale: f32,
    t_fade: f32,
    input: &SceneInput<'_>,
    colors: &[[Color32; 4]],
    containers: &[bool],
) -> ReflowMeshes {
    let bounds = input.bounds;
    let origin = bounds.min.to_vec2();
    let local_bounds = Rect::from_min_size(Pos2::ZERO, bounds.size());
    let corner_r = input
        .bottom_radius
        .clamp(0., bounds.width().min(bounds.height()) * 0.5);
    let mut out = ReflowMeshes {
        containers: Mesh::default(),
        base_leaves: Mesh::default(),
        fade_leaves: Mesh::default(),
        labels: Vec::new(),
    };
    out.base_leaves
        .reserve_vertices((input.blocks.len() + data.relocated_old.len()) * 4);
    out.base_leaves
        .reserve_triangles((input.blocks.len() + data.relocated_old.len()) * 2);
    append_relocated_old(&mut out.base_leaves, &data.relocated_old, bounds, corner_r);
    for (idx, &b) in input.blocks.iter().enumerate() {
        let is_container = containers.get(idx).copied().unwrap_or(false);
        let key = block_key(input.index, b);
        let (local_rect, alpha, fading_in) = if let Some(&prev) = data.in_place.get(&key) {
            (lerp_rect(prev, b.rect, t_scale, local_bounds), 1.0, false)
        } else if data.relocated_keys.contains(&key) {
            (b.rect, t_fade, true)
        } else if !is_container && data.newly_added.contains(&key) {
            let scale = 0.88 + 0.12 * t_scale;
            (
                scale_rect_around(b.rect, b.rect.center(), scale),
                t_fade,
                true,
            )
        } else {
            (b.rect, 1.0, false)
        };
        if alpha <= 0.005 {
            continue;
        }
        let screen = local_rect.translate(origin);
        if !screen.is_positive() || !screen.intersects(bounds) {
            continue;
        }
        let seam = if is_container || screen.width() < 6. || screen.height() < 6. {
            0.
        } else {
            0.35
        };
        let target = if is_container {
            &mut out.containers
        } else if fading_in {
            &mut out.fade_leaves
        } else {
            &mut out.base_leaves
        };
        geometry::append_block_to_mesh(
            target,
            screen,
            bounds,
            corner_r,
            seam,
            multiply_colors(colors[idx], alpha),
        );
        if !is_container && alpha > 0.04 && screen.width() >= 34. && screen.height() >= 14. {
            out.labels.push(AnimatedLabel {
                block_index: idx,
                screen_rect: screen,
                body_fill: colors[idx][1],
                alpha,
            });
        }
    }
    out
}

fn paint_reflow(
    ui: &Ui,
    painter: &egui::Painter,
    data: &ReflowData,
    elapsed: f32,
    input: &SceneInput<'_>,
    colors: &[[Color32; 4]],
    containers: &[bool],
) -> (Vec<AnimatedLabel>, SceneOverlay) {
    let bounds = input.bounds;
    let t_scale = wave_ease(elapsed, 0., REFLOW_DURATION, Easing::EaseOutCubic);
    let t_fade = wave_ease(elapsed, 0., REFLOW_DURATION, Easing::EaseInOut);
    geometry::fill_concentric_block(
        painter,
        bounds,
        bounds,
        input.bottom_radius,
        palette(ui.ctx()).gutter(),
    );
    let meshes = build_reflow_meshes(data, t_scale, t_fade, input, colors, containers);
    for mesh in [meshes.containers, meshes.base_leaves, meshes.fade_leaves] {
        if !mesh.vertices.is_empty() {
            painter.add(Shape::Mesh(Arc::new(mesh)));
        }
    }
    let (dep_shape, dep_labels) = paint_collapsing_blocks(
        ui.ctx(),
        &data.departing,
        REFLOW_DURATION,
        bounds,
        input.bottom_radius,
    );
    if let Some(shape) = dep_shape {
        painter.add(shape);
    }
    for dl in &dep_labels {
        labels::paint_departing_label(ui, painter, bounds, dl);
    }
    (meshes.labels, SceneOverlay::empty())
}

fn paint_mesh_blend(
    painter: &egui::Painter,
    blend: &MeshBlend,
    elapsed: f32,
    input: &SceneInput<'_>,
    colors: &[[Color32; 4]],
    containers: &[bool],
) -> (Vec<AnimatedLabel>, SceneOverlay) {
    let origin = input.bounds.min.to_vec2();
    let pivot = input.bounds.center();
    let duration = blend.kind.duration();
    let t_scale = wave_ease(elapsed, 0., duration, Easing::EaseOutCubic);
    let t_fade = wave_ease(elapsed, 0., duration, Easing::EaseInOut);
    let dep_offset = origin - blend.departing_origin;
    if matches!(blend.kind, BlendKind::DrillOut) {
        // Incoming stays opaque underneath (1.04 -> 1.00) while outgoing fades out (1.0 -> 0.0)
        // on top so 100% of the canvas remains covered with zero background flash.
        let in_scale = 1.04 - 0.04 * t_scale;
        painter.add(Shape::Mesh(transform_mesh_scale(
            input.static_mesh,
            Vec2::ZERO,
            pivot,
            in_scale,
            1.0,
        )));
        let lbls = collect_scaled_labels(input, colors, containers, in_scale, 1.0);
        let out_alpha = 1.0 - t_fade;
        let mut shapes = Vec::new();
        if out_alpha > 0.005 {
            shapes.push(Shape::Mesh(transform_mesh_scale(
                &blend.departing_mesh,
                dep_offset,
                pivot,
                1.0 - 0.04 * t_scale,
                out_alpha,
            )));
        }
        return (
            lbls,
            SceneOverlay {
                shapes,
                labels: Vec::new(),
            },
        );
    }
    let (out_scale, in_scale) = match blend.kind {
        BlendKind::DrillIn => (1.0 + 0.04 * t_scale, 0.96 + 0.04 * t_scale),
        BlendKind::Lateral => (1.0, 0.98 + 0.02 * t_scale),
        BlendKind::CrossFade => (1.0, 1.0),
        BlendKind::DrillOut => unreachable!(),
    };
    painter.add(Shape::Mesh(transform_mesh_scale(
        &blend.departing_mesh,
        dep_offset,
        pivot,
        out_scale,
        1.0,
    )));
    if t_fade > 0.005 {
        painter.add(Shape::Mesh(transform_mesh_scale(
            input.static_mesh,
            Vec2::ZERO,
            pivot,
            in_scale,
            t_fade,
        )));
    }
    (
        collect_scaled_labels(input, colors, containers, in_scale, t_fade),
        SceneOverlay::empty(),
    )
}

fn paint_animated_transition(
    ui: &Ui,
    tr: &SceneTransition,
    elapsed: f32,
    input: &SceneInput<'_>,
    colors: &[[Color32; 4]],
    containers: &[bool],
) -> (Vec<AnimatedLabel>, SceneOverlay) {
    let bounds = input.bounds;
    let pivot = bounds.center();
    let painter = ui.painter().with_clip_rect(bounds);
    match tr {
        SceneTransition::InitialLoad { .. } => {
            let t_scale = wave_ease(elapsed, 0., INITIAL_LOAD_DURATION, Easing::EaseOutCubic);
            let t_fade = wave_ease(elapsed, 0., INITIAL_LOAD_DURATION, Easing::EaseInOut);
            let scale = 0.96 + 0.04 * t_scale;
            if t_fade > 0.005 {
                let moved =
                    transform_mesh_scale(input.static_mesh, Vec2::ZERO, pivot, scale, t_fade);
                painter.add(Shape::Mesh(moved));
            }
            (
                collect_scaled_labels(input, colors, containers, scale, t_fade),
                SceneOverlay::empty(),
            )
        }
        SceneTransition::MeshBlend(blend) => {
            paint_mesh_blend(&painter, blend, elapsed, input, colors, containers)
        }
        SceneTransition::Reflow(data) => {
            paint_reflow(ui, &painter, data, elapsed, input, colors, containers)
        }
        SceneTransition::ClearAll { .. } => (Vec::new(), SceneOverlay::empty()),
    }
}

fn departing_settled(ctx: &egui::Context, departing: &[DepartingBlock], duration: f32) -> bool {
    departing.iter().all(|dep| {
        dep.clock
            .elapsed(ctx)
            .is_none_or(|elapsed| elapsed >= duration)
    })
}

fn transition_settled(ctx: &egui::Context, tr: &SceneTransition, elapsed: f32) -> bool {
    match tr {
        SceneTransition::InitialLoad { .. } => elapsed >= INITIAL_LOAD_DURATION,
        SceneTransition::MeshBlend(blend) => elapsed >= blend.kind.duration(),
        SceneTransition::Reflow(data) => {
            elapsed >= REFLOW_DURATION && departing_settled(ctx, &data.departing, REFLOW_DURATION)
        }
        SceneTransition::ClearAll { departing, .. } => {
            departing_settled(ctx, departing, CLEAR_ALL_DURATION)
        }
    }
}

fn transition_clock(tr: &SceneTransition) -> WaveClock {
    match tr {
        SceneTransition::InitialLoad { clock } | SceneTransition::ClearAll { clock, .. } => *clock,
        SceneTransition::MeshBlend(blend) => blend.clock,
        SceneTransition::Reflow(data) => data.clock,
    }
}

pub(in crate::panels::treemap) fn step_and_paint_scene(
    ui: &Ui,
    input: &SceneInput<'_>,
) -> SceneFrame {
    let scene_id = ui.id().with("treemap-scene");
    let local_bounds = Rect::from_min_size(Pos2::ZERO, input.bounds.size());
    let mut scene = ui
        .ctx()
        .data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<TreemapScene>(scene_id)));
    let (next_transition, root_changed) =
        build_transition(&mut scene, ui.ctx(), input, local_bounds);
    scene.transition = next_transition;

    let palette_values = palette(ui.ctx());
    let mesh_changed = !scene
        .last_mesh
        .as_ref()
        .is_some_and(|m| Arc::ptr_eq(m, input.static_mesh))
        || scene.last_colors.len() != input.blocks.len();
    if mesh_changed {
        let snap = snapshot_colors(
            input.index,
            input.blocks,
            palette_values,
            input.color_table,
            input.extension,
        );
        scene.last_keys = snap.keys;
        scene.last_colors = snap.colors;
        scene.last_containers = snap.containers;
        scene.last_labels = snap.labels;
        scene.last_blocks = input.blocks.clone();
    }
    scene.last_root = Some(RootKey::from_disk(input.disk));
    scene.last_metric = Some(input.disk.metric);
    scene.last_bounds = Some(input.bounds);
    scene.last_mesh = Some(input.static_mesh.clone());

    let mut frame = SceneFrame {
        root_changed,
        labels: None,
        overlay: SceneOverlay::empty(),
    };
    if let Some(tr) = scene.transition.clone() {
        if let Some(elapsed) = transition_clock(&tr).elapsed(ui.ctx())
            && !transition_settled(ui.ctx(), &tr, elapsed)
        {
            let (anim_labels, overlay) = paint_animated_transition(
                ui,
                &tr,
                elapsed,
                input,
                &scene.last_colors,
                &scene.last_containers,
            );
            frame.labels = Some(anim_labels);
            frame.overlay = overlay;
            request_repaint_if_visible(ui.ctx());
        } else {
            scene.transition = None;
            ui.painter().add(Shape::Mesh(input.static_mesh.clone()));
        }
    } else {
        ui.painter().add(Shape::Mesh(input.static_mesh.clone()));
    }
    ui.ctx().data_mut(|d| d.insert_temp(scene_id, scene));
    frame
}

pub(in crate::panels::treemap) fn paint_empty_transition(
    ui: &Ui,
    disk: &Request,
    bounds: Rect,
    bottom_radius: f32,
    animate: bool,
) -> bool {
    let scene_id = ui.id().with("treemap-scene");
    let mut scene = ui
        .ctx()
        .data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<TreemapScene>(scene_id)));
    let size_same = scene
        .last_bounds
        .is_some_and(|b| (b.size() - bounds.size()).length_sq() <= 0.25);
    if !animate || !size_same {
        scene.transition = None;
    } else if !scene.last_blocks.is_empty()
        && let Some(clock) = WaveClock::start(ui.ctx())
    {
        let departing = collect_departing_blocks(&scene, None, None, clock);
        scene.transition =
            (!departing.is_empty()).then_some(SceneTransition::ClearAll { clock, departing });
    }
    scene.last_root = Some(RootKey::from_disk(disk));
    scene.last_metric = Some(disk.metric);
    scene.last_bounds = Some(bounds);
    scene.awaiting_resize_layout = false;
    if !scene.last_blocks.is_empty() {
        scene.last_blocks = Arc::new(Vec::new());
        scene.last_keys = Arc::new(Vec::new());
        scene.last_colors = Arc::new(Vec::new());
        scene.last_containers = Arc::new(Vec::new());
        scene.last_labels = Arc::new(Vec::new());
        scene.last_mesh = None;
    }
    let mut animating = false;
    if let Some(SceneTransition::ClearAll { departing, .. }) = scene.transition.clone() {
        if departing_settled(ui.ctx(), &departing, CLEAR_ALL_DURATION) {
            scene.transition = None;
        } else {
            let (shape, dep_labels) = paint_collapsing_blocks(
                ui.ctx(),
                &departing,
                CLEAR_ALL_DURATION,
                bounds,
                bottom_radius,
            );
            let painter = ui.painter().with_clip_rect(bounds);
            if let Some(shape) = shape {
                painter.add(shape);
            }
            for dl in &dep_labels {
                labels::paint_departing_label(ui, &painter, bounds, dl);
            }
            animating = true;
            request_repaint_if_visible(ui.ctx());
        }
    }
    ui.ctx().data_mut(|d| d.insert_temp(scene_id, scene));
    animating
}
