use super::{
    AnimatedLabel, DepartingLabelFrame, RootKey, SceneFrame, SceneInput, TreemapScene,
    body::{Body, Cell},
    zoom::{self, Direction, View},
};
use crate::{
    disk::Request,
    panels::treemap::{geometry, labels},
};
use egui::{Color32, Mesh, Pos2, Rect, Shape, Ui, pos2, vec2};
use std::sync::Arc;
use ui_kit::{
    motion::{SoftClock, request_repaint_if_visible},
    theme::{Palette, palette},
};

const MAX_DEPARTING_LABELS: usize = 24;

fn scene_id(ui: &Ui) -> egui::Id {
    ui.id().with("treemap-scene")
}

fn take_scene(ui: &Ui) -> TreemapScene {
    ui.ctx()
        .data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<TreemapScene>(scene_id(ui))))
}

fn store_scene(ui: &Ui, scene: TreemapScene) {
    ui.ctx().data_mut(|d| d.insert_temp(scene_id(ui), scene));
}

/// Scaled frame step while motion is allowed, `None` under reduced motion, disabled Treemap
/// motion, or live resize.
fn frame_step(ui: &Ui, animate: bool) -> Option<f32> {
    let l = ui_kit::theme::look(ui.ctx());
    SoftClock::tick(ui.ctx(), scene_id(ui).with("clock"))
        .filter(|_| animate && l.motion.treemap.enabled)
}

pub(in crate::panels::treemap) fn step_and_paint_scene(
    ui: &Ui,
    input: &SceneInput<'_>,
) -> SceneFrame {
    let mut scene = take_scene(ui);
    let was_active = scene.active;
    let l = ui_kit::theme::look(ui.ctx());
    let dt = frame_step(ui, input.animate);
    let root_changed = scene.sync(
        input,
        palette(ui.ctx()),
        dt.is_some(),
        l.motion.treemap.stagger,
    );
    match dt {
        Some(dt) if scene.active => {
            // Waking from idle shouldn't launch an animation with a 33 ms step jump.
            let step = if was_active { dt } else { dt.min(1. / 60.) };
            scene.active = !scene.step(step, l);
        }
        None if scene.active || !scene.departing.is_empty() => scene.snap(),
        _ => {}
    }
    let labels = if scene.active {
        request_repaint_if_visible(ui.ctx());
        Some(paint_scene(ui, &mut scene, input))
    } else if input.camera.is_identity() {
        ui.painter().add(Shape::Mesh(input.static_mesh.clone()));
        if let Some(lod) = input.lod
            && !lod.departing.is_empty()
        {
            let departing = geometry::mesh_departing_lod(&geometry::ZoomMeshCtx {
                index: input.index,
                lod,
                palette: palette(ui.ctx()),
                colors: input.color_table,
                blend: input.ext_blend,
                cam: input.camera,
                bottom_radius: input.bottom_radius,
            });
            if !departing.vertices.is_empty() {
                ui.painter()
                    .with_clip_rect(input.bounds)
                    .add(Shape::Mesh(Arc::new(departing)));
            }
        }
        None
    } else if let Some(lod) = input.lod {
        let pal = palette(ui.ctx());
        let painter = ui.painter().with_clip_rect(input.bounds);
        geometry::fill_concentric_block(
            &painter,
            input.bounds,
            input.bounds,
            input.bottom_radius,
            pal.gutter(),
        );
        let transformed = geometry::mesh_transformed(&geometry::ZoomMeshCtx {
            index: input.index,
            lod,
            palette: pal,
            colors: input.color_table,
            blend: input.ext_blend,
            cam: input.camera,
            bottom_radius: input.bottom_radius,
        });
        if !transformed.vertices.is_empty() {
            painter.add(Shape::Mesh(Arc::new(transformed)));
        }
        None
    } else {
        ui.painter().add(Shape::Mesh(input.static_mesh.clone()));
        None
    };
    store_scene(ui, scene);
    SceneFrame {
        root_changed,
        labels,
    }
}

pub(in crate::panels::treemap) fn paint_empty_transition(
    ui: &Ui,
    disk: &Request,
    bounds: Rect,
    bottom_radius: f32,
    animate: bool,
) -> bool {
    let mut scene = take_scene(ui);
    let resized = scene
        .size
        .is_some_and(|s| (s - bounds.size()).length_sq() > 0.25);
    if !scene.live.is_empty() {
        scene.clear();
    }
    scene.root = Some(RootKey::from_disk(disk));
    scene.size = Some(bounds.size());
    scene.active = false;
    let l = ui_kit::theme::look(ui.ctx());
    let dt = frame_step(ui, animate).filter(|_| !resized);
    let animating = match dt {
        Some(dt) if !scene.departing.is_empty() => {
            scene.step(dt, l);
            let painter = ui.painter().with_clip_rect(bounds);
            paint_departing(
                ui,
                &painter,
                &scene.departing,
                None,
                1.,
                bounds,
                bottom_radius,
            );
            request_repaint_if_visible(ui.ctx());
            true
        }
        _ => {
            scene.departing.clear();
            false
        }
    };
    store_scene(ui, scene);
    animating
}

fn paint_scene(ui: &Ui, scene: &mut TreemapScene, input: &SceneInput<'_>) -> Vec<AnimatedLabel> {
    let bounds = input.bounds;
    let corner_r = corner_radius(input.bottom_radius, bounds);
    let pal = palette(ui.ctx());
    let ext_anim = input.ext_blend.is_animating();
    let refresh_colors = ext_anim || scene.was_ext_anim || scene.palette_base != pal.base;
    scene.palette_base = pal.base;
    scene.was_ext_anim = ext_anim;
    let style = PaintStyle {
        pal,
        corner_r,
        refresh_colors,
    };
    let painter = ui.painter().with_clip_rect(bounds);
    geometry::fill_concentric_block(&painter, bounds, bounds, input.bottom_radius, pal.gutter());
    if let Some(zoom) = scene.zoom {
        return paint_zoom(ui, &painter, scene, zoom, input, style);
    }
    let cam_view = zoom::View::from_camera(input.camera);
    paint_beds(&painter, scene, bounds, corner_r, pal, cam_view);
    paint_departing(
        ui,
        &painter,
        &scene.departing,
        cam_view,
        1.,
        bounds,
        input.bottom_radius,
    );
    paint_live_layer(
        &painter,
        &mut scene.live,
        input,
        style,
        LivePass {
            view: cam_view,
            fade: 1.,
            occluded: None,
        },
    )
}

#[derive(Clone, Copy)]
struct PaintStyle {
    pal: Palette,
    corner_r: f32,
    refresh_colors: bool,
}

#[derive(Clone, Copy)]
struct LivePass {
    view: Option<View>,
    fade: f32,
    occluded: Option<(Rect, f32)>,
}

fn paint_zoom(
    ui: &Ui,
    painter: &egui::Painter,
    scene: &mut TreemapScene,
    zoom: zoom::Zoom,
    input: &SceneInput<'_>,
    style: PaintStyle,
) -> Vec<AnimatedLabel> {
    let bounds = input.bounds;
    let origin = bounds.min.to_vec2();
    let view = zoom.view();
    let alpha = zoom.top_alpha();
    // Only back the top sheet with gutter once it is nearly opaque so matching blocks don't
    // pick up grey washout mid-dissolve while 1 px seams match the static mesh on landing.
    let gutter_alpha = ((alpha - 0.90) / 0.10).clamp(0., 1.);
    let paint_top_gutter = || {
        if gutter_alpha > 0.004 {
            let sheet = view.map(zoom.top_sheet).translate(origin).intersect(bounds);
            if sheet.is_positive() {
                geometry::fill_concentric_block(
                    painter,
                    sheet,
                    bounds,
                    input.bottom_radius,
                    style.pal.gutter().gamma_multiply(gutter_alpha),
                );
            }
        }
    };
    match zoom.direction {
        Direction::In | Direction::Refit => {
            paint_departing(
                ui,
                painter,
                &scene.ghosts,
                Some(view),
                1.,
                bounds,
                input.bottom_radius,
            );
            paint_top_gutter();
            paint_live_layer(
                painter,
                &mut scene.live,
                input,
                style,
                LivePass {
                    view: Some(view),
                    fade: alpha,
                    occluded: None,
                },
            )
        }
        Direction::Out => {
            let live_labels = paint_live_layer(
                painter,
                &mut scene.live,
                input,
                style,
                LivePass {
                    view: Some(view),
                    fade: 1.,
                    occluded: Some((zoom.top_sheet, alpha)),
                },
            );
            paint_top_gutter();
            paint_departing(
                ui,
                painter,
                &scene.ghosts,
                Some(view),
                alpha,
                bounds,
                input.bottom_radius,
            );
            live_labels
        }
    }
}

fn paint_live_layer(
    painter: &egui::Painter,
    live: &mut [Body],
    input: &SceneInput<'_>,
    style: PaintStyle,
    pass: LivePass,
) -> Vec<AnimatedLabel> {
    if pass.fade <= 0.004 {
        return Vec::new();
    }
    let bounds = input.bounds;
    let origin = bounds.min.to_vec2();
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(live.len() * 4);
    mesh.reserve_triangles(live.len() * 2);
    let mut poly = Vec::new();
    let mut out = Vec::new();
    for (i, (body, &b)) in live.iter_mut().zip(input.blocks.iter()).enumerate() {
        if body.container {
            continue;
        }
        if style.refresh_colors || body.colors[1].a() == 0 {
            body.colors = geometry::shades_blended(
                input.index,
                b,
                style.pal,
                input.color_table,
                input.ext_blend,
            );
        }
        let Some(mut cell) = body.cell(origin, pass.view) else {
            continue;
        };
        if !cell.rect.intersects(bounds) {
            continue;
        }
        cell.alpha *= pass.fade;
        append_cell(
            &mut mesh,
            &mut poly,
            &cell,
            body.colors,
            bounds,
            style.corner_r,
        );
        let label_alpha = match pass.occluded {
            Some((cover, cover_alpha)) if cover.contains(b.rect.center()) => {
                cell.alpha * (1. - cover_alpha)
            }
            _ => cell.alpha,
        };
        if label_alpha > 0.04
            && cell.rect.width() >= 34.
            && cell.rect.height() >= 14.
            && b.rect.width() >= 34.
            && b.rect.height() >= 14.
        {
            out.push(AnimatedLabel {
                block_index: i,
                screen_rect: cell.rect,
                body_fill: body.colors[1],
                alpha: label_alpha,
            });
        }
    }
    if !mesh.vertices.is_empty() {
        painter.add(Shape::Mesh(Arc::new(mesh)));
    }
    out
}

fn paint_beds(
    painter: &egui::Painter,
    scene: &TreemapScene,
    bounds: Rect,
    corner_r: f32,
    pal: Palette,
    view: Option<View>,
) {
    if scene.beds.is_empty() {
        return;
    }
    let origin = bounds.min.to_vec2();
    let cushion = pal.cushion_muted(pal.no_extension, 0.);
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(scene.beds.len() * 4);
    mesh.reserve_triangles(scene.beds.len() * 2);
    for bed in &scene.beds {
        let alpha = bed.alpha(scene.time);
        let mapped = view.map_or(bed.rect, |v| v.map(bed.rect));
        let rect = mapped.translate(origin);
        if alpha <= 0. || !rect.intersects(bounds) {
            continue;
        }
        let colors = cushion.map(|c| c.gamma_multiply(alpha));
        geometry::append_block_to_mesh(&mut mesh, rect, bounds, corner_r, 0., colors);
    }
    if !mesh.vertices.is_empty() {
        painter.add(Shape::Mesh(Arc::new(mesh)));
    }
}

/// Departing cells sit underneath a reflow/swap, or carry the outgoing zoom sheet (`fade`).
fn paint_departing(
    ui: &Ui,
    painter: &egui::Painter,
    departing: &[Body],
    view: Option<View>,
    fade: f32,
    bounds: Rect,
    bottom_radius: f32,
) {
    if departing.is_empty() || fade <= 0.004 {
        return;
    }
    let origin = bounds.min.to_vec2();
    let corner_r = corner_radius(bottom_radius, bounds);
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(departing.len() * 4);
    mesh.reserve_triangles(departing.len() * 2);
    let mut poly = Vec::new();
    let mut frames = Vec::new();
    for body in departing {
        let Some(mut cell) = body.cell(origin, view) else {
            continue;
        };
        if !cell.rect.intersects(bounds) {
            continue;
        }
        cell.alpha *= fade;
        append_cell(&mut mesh, &mut poly, &cell, body.colors, bounds, corner_r);
        if frames.len() < MAX_DEPARTING_LABELS
            && cell.alpha > 0.04
            && cell.rect.width() >= 28.
            && cell.rect.height() >= 12.
            && let Some(label) = &body.label
        {
            frames.push(DepartingLabelFrame {
                screen_rect: cell.rect,
                layout_rect: body.layout.translate(origin),
                body_fill: body.colors[1],
                alpha: cell.alpha,
                label: label.clone(),
            });
        }
    }
    if !mesh.vertices.is_empty() {
        painter.add(Shape::Mesh(Arc::new(mesh)));
    }
    for frame in &frames {
        labels::paint_departing_label(ui, painter, bounds, frame);
    }
}

fn corner_radius(bottom_radius: f32, bounds: Rect) -> f32 {
    bottom_radius.clamp(0., bounds.width().min(bounds.height()) * 0.5)
}

fn touches_bottom_corner(r: Rect, bounds: Rect, corner_r: f32) -> bool {
    corner_r > 0.5
        && r.bottom() > bounds.bottom() - corner_r
        && (r.left() < bounds.left() + corner_r || r.right() > bounds.right() - corner_r)
}

/// Tessellate one cell: a plain cushion quad at rest (identical to the static mesh), a
/// rounded "liquid" cushion while it is still moving.
fn append_cell(
    mesh: &mut Mesh,
    poly: &mut Vec<(Pos2, [f32; 4])>,
    cell: &Cell,
    colors: [Color32; 4],
    bounds: Rect,
    corner_r: f32,
) {
    let colors = if cell.alpha >= 0.999 {
        colors
    } else {
        colors.map(|c| c.gamma_multiply(cell.alpha))
    };
    let r = cell.rect.shrink(cell.inset);
    if !r.is_positive() {
        return;
    }
    let radius = cell.radius.min(r.width().min(r.height()) * 0.5);
    if radius < 0.75 {
        geometry::append_block_to_mesh(mesh, cell.rect, bounds, corner_r, cell.inset, colors);
        return;
    }
    // Corner colours arrive as `[left_top, right_top, right_bottom, left_bottom]`; blend them
    // bilinearly so the rounded cushion keeps exactly the static gradient.
    let [lt, rt, rb, lb] = colors.map(|c| c.to_array().map(f32::from));
    let tint = |p: Pos2| -> [f32; 4] {
        let u = ((p.x - r.min.x) / r.width()).clamp(0., 1.);
        let v = ((p.y - r.min.y) / r.height()).clamp(0., 1.);
        std::array::from_fn(|k| {
            let top = lt[k] + (rt[k] - lt[k]) * u;
            let bottom = lb[k] + (rb[k] - lb[k]) * u;
            top + (bottom - top) * v
        })
    };
    let segments = if radius > 5. { 4 } else { 2 };
    let quarter = std::f32::consts::FRAC_PI_2;
    let corners = [
        (pos2(r.min.x + radius, r.min.y + radius), 2. * quarter),
        (pos2(r.max.x - radius, r.min.y + radius), 3. * quarter),
        (pos2(r.max.x - radius, r.max.y - radius), 0.),
        (pos2(r.min.x + radius, r.max.y - radius), quarter),
    ];
    let mut outline = std::mem::take(poly);
    outline.clear();
    for (centre, start) in corners {
        for s in 0..=segments {
            let a = start + s as f32 / segments as f32 * quarter;
            let p = centre + vec2(a.cos(), a.sin()) * radius;
            outline.push((p, tint(p)));
        }
    }
    if touches_bottom_corner(cell.rect, bounds, corner_r) {
        outline = geometry::clip_concentric_bottom_corners(
            outline, cell.rect, bounds, corner_r, cell.inset,
        );
    }
    if outline.len() >= 3 {
        let start = mesh.vertices.len() as u32;
        for &(p, c) in &outline {
            mesh.colored_vertex(p, geometry::to_color32(c));
        }
        for i in 1..(outline.len() as u32 - 1) {
            mesh.add_triangle(start, start + i, start + i + 1);
        }
    }
    *poly = outline;
}

#[cfg(test)]
pub(super) fn probe(ui: &Ui) -> (Vec<Rect>, usize) {
    let scene = take_scene(ui);
    let out = (
        (0..scene.live.len()).map(|i| scene.shown(i)).collect(),
        scene.departing.len() + scene.ghosts.len(),
    );
    store_scene(ui, scene);
    out
}
