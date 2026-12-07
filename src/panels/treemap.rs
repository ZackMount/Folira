use super::{
    View,
    marquee::{self, TreemapMarqueeEvent},
};
use crate::{
    app::navigation::TREEMAP_BLOCKS_KEY,
    browser::{Op, bytes, color, ext, fraction, name, path},
    commands::Panel,
    map::{self, Block},
};
use egui::{Mesh, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use fs_index::{GlobalEntryId as Key, VolumeIndex as Index};
use std::sync::Arc;
use ui_kit::{
    components as c,
    motion::{RectTrack, Spring},
    text,
    theme::{self, Palette, palette},
};

fn shades(index: &Index, b: Block, p: Palette, extension: Option<u16>) -> [egui::Color32; 4] {
    if b.aggregate {
        return p.cushion(p.no_extension, extension.is_some());
    }
    if index.is_dir(b.id) {
        if b.expanded {
            return [p.gutter(); 4];
        }
        // Unexpanded leaf directory (children below 2 px or budget reached): fill softly
        // instead of painting an empty dark gutter hole.
        return p.cushion(p.no_extension, extension.is_some());
    }
    let ext = index.ext(b.id);
    p.cushion(
        color(p, index.extension(ext)),
        extension.is_some_and(|selected| selected != ext),
    )
}
fn clip_half_plane(poly: &[(Pos2, [f32; 4])], p0: Pos2, normal: Vec2) -> Vec<(Pos2, [f32; 4])> {
    if poly.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(poly.len() + 1);
    let mut prev = poly[poly.len() - 1];
    let mut prev_d = (prev.0 - p0).dot(normal);
    for &curr in poly {
        let curr_d = (curr.0 - p0).dot(normal);
        if curr_d >= 0. {
            if prev_d < 0. {
                let t = prev_d / (prev_d - curr_d);
                out.push(lerp_vertex(prev, curr, t));
            }
            out.push(curr);
        } else if prev_d >= 0. {
            let t = prev_d / (prev_d - curr_d);
            out.push(lerp_vertex(prev, curr, t));
        }
        prev = curr;
        prev_d = curr_d;
    }
    out
}

fn lerp_vertex(a: (Pos2, [f32; 4]), b: (Pos2, [f32; 4]), t: f32) -> (Pos2, [f32; 4]) {
    let pos = pos2(a.0.x + (b.0.x - a.0.x) * t, a.0.y + (b.0.y - a.0.y) * t);
    let col = [
        a.1[0] + (b.1[0] - a.1[0]) * t,
        a.1[1] + (b.1[1] - a.1[1]) * t,
        a.1[2] + (b.1[2] - a.1[2]) * t,
        a.1[3] + (b.1[3] - a.1[3]) * t,
    ];
    (pos, col)
}

fn clip_corner_arc(
    mut poly: Vec<(Pos2, [f32; 4])>,
    center: Pos2,
    radius: f32,
    start_angle: f32,
) -> Vec<(Pos2, [f32; 4])> {
    const STEPS: usize = 16;
    for step in 0..STEPS {
        let a0 = start_angle + step as f32 / STEPS as f32 * std::f32::consts::FRAC_PI_2;
        let a1 = start_angle + (step + 1) as f32 / STEPS as f32 * std::f32::consts::FRAC_PI_2;
        let p0 = center + vec2(a0.cos(), a0.sin()) * radius;
        let mid = f32::midpoint(a0, a1);
        // Point inward toward the corner center so the exterior corner triangle is trimmed cleanly.
        let inward = vec2(-mid.cos(), -mid.sin());
        poly = clip_half_plane(&poly, p0, inward);
        if poly.len() < 3 {
            break;
        }
    }
    poly
}

fn to_color32(c: [f32; 4]) -> egui::Color32 {
    egui::Color32::from_rgba_premultiplied(
        c[0].clamp(0., 255.).round() as u8,
        c[1].clamp(0., 255.).round() as u8,
        c[2].clamp(0., 255.).round() as u8,
        c[3].clamp(0., 255.).round() as u8,
    )
}

/// Clip a block polygon concentrically against the treemap tile's bottom-left and bottom-right
/// inner arcs so corner blocks adapt smoothly all the way to `20 pt` rounding regardless of
/// individual block height or nested directory gutters (`<= 1.5 pt`).
fn clip_concentric_bottom_corners(
    mut poly: Vec<(Pos2, [f32; 4])>,
    block_rect: Rect,
    bounds: Rect,
    corner_r: f32,
    extra_inset: f32,
) -> Vec<(Pos2, [f32; 4])> {
    const MAX_GUTTER: f32 = 1.5;
    if corner_r <= 0.5 || poly.len() < 3 {
        return poly;
    }
    let dy_bottom = (bounds.bottom() - block_rect.bottom()).max(0.);
    if block_rect.left() < bounds.left() + corner_r
        && block_rect.bottom() > bounds.bottom() - corner_r
    {
        let dx_left = (block_rect.left() - bounds.left()).max(0.);
        let gutter = dx_left.min(dy_bottom).min(MAX_GUTTER);
        let r_left = (corner_r - gutter - extra_inset).max(0.);
        if r_left > 0.5 {
            poly = clip_corner_arc(
                poly,
                bounds.left_bottom() + vec2(corner_r, -corner_r),
                r_left,
                std::f32::consts::FRAC_PI_2,
            );
        }
    }
    if poly.len() >= 3
        && block_rect.right() > bounds.right() - corner_r
        && block_rect.bottom() > bounds.bottom() - corner_r
    {
        let dx_right = (bounds.right() - block_rect.right()).max(0.);
        let gutter = dx_right.min(dy_bottom).min(MAX_GUTTER);
        let r_right = (corner_r - gutter - extra_inset).max(0.);
        if r_right > 0.5 {
            poly = clip_corner_arc(
                poly,
                bounds.right_bottom() - vec2(corner_r, corner_r),
                r_right,
                0.0,
            );
        }
    }
    poly
}

pub(crate) fn mesh(
    index: &Index,
    blocks: &[Block],
    palette_values: Palette,
    extension: Option<u16>,
    bounds: Rect,
    bottom_radius: f32,
) -> Mesh {
    let origin = bounds.min.to_vec2();
    let corner_r = bottom_radius.clamp(0., bounds.width().min(bounds.height()) * 0.5);
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(blocks.len() * 4);
    mesh.reserve_triangles(blocks.len() * 2);
    for &block in blocks {
        let container = index.is_dir(block.id) && !block.aggregate && block.expanded;
        let seam = if container || block.rect.width() < 6. || block.rect.height() < 6. {
            0.
        } else {
            0.35
        };
        let block_rect = block.rect.translate(origin);
        let r = block_rect.shrink(seam);
        let colors = shades(index, block, palette_values, extension);
        let touches_left_corner = corner_r > 0.5
            && block_rect.left() < bounds.left() + corner_r
            && block_rect.bottom() > bounds.bottom() - corner_r;
        let touches_right_corner = corner_r > 0.5
            && block_rect.right() > bounds.right() - corner_r
            && block_rect.bottom() > bounds.bottom() - corner_r;
        if !touches_left_corner && !touches_right_corner {
            let start = mesh.vertices.len() as u32;
            for (point, ink) in [
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
            ]
            .into_iter()
            .zip(colors)
            {
                mesh.colored_vertex(point, ink);
            }
            mesh.add_triangle(start, start + 1, start + 2);
            mesh.add_triangle(start, start + 2, start + 3);
            continue;
        }
        let poly: Vec<(Pos2, [f32; 4])> = [
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
        ]
        .into_iter()
        .zip(colors)
        .map(|(pt, c)| {
            let [cr, cg, cb, ca] = c.to_array();
            (
                pt,
                [f32::from(cr), f32::from(cg), f32::from(cb), f32::from(ca)],
            )
        })
        .collect();
        let poly = clip_concentric_bottom_corners(poly, block_rect, bounds, corner_r, seam);
        if poly.len() >= 3 {
            let start = mesh.vertices.len() as u32;
            for (pt, col) in &poly {
                mesh.colored_vertex(*pt, to_color32(*col));
            }
            for i in 1..(poly.len() as u32 - 1) {
                mesh.add_triangle(start, start + i, start + i + 1);
            }
        }
    }
    mesh
}
#[derive(Clone)]
struct PaintCache {
    blocks: Arc<Vec<Block>>,
    palette: Palette,
    extension: Option<u16>,
    bounds: Rect,
    bottom_radius_bits: u32,
    mesh: Arc<Mesh>,
}
pub fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    c::surface(ui, c::SurfaceKind::Canvas, 0., |ui| canvas(view, ui, out));
}
fn canvas(view: &View, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let (rect, res) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    let disk = model.disk.as_ref().expect("published request");
    let catalog = view.catalog.expect("ready");
    let index = catalog.volumes[&disk.volume].index();
    let blocks = visible(ui, &catalog.disk, index, rect.size());
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(TREEMAP_BLOCKS_KEY), blocks.clone()));
    if blocks.is_empty() {
        c::empty_state(ui, c::Icon::Grid, strings.map, strings.empty_disk, None);
        return;
    }
    let origin = rect.min.to_vec2();
    let menu_target_id = res.id.with("context-target");
    let own_menu_open = res.context_menu_opened();
    let any_popup_open = egui::Popup::is_any_open(ui.ctx());
    let marquee_active = marquee::is_treemap_marquee_active(ui.ctx(), res.id);
    let pointer_pos = if res.secondary_clicked()
        || res.clicked()
        || res.double_clicked()
        || res.middle_clicked()
        || res.drag_started()
    {
        res.interact_pointer_pos().or_else(|| res.hover_pos())
    } else {
        res.hover_pos()
    };
    let hit = pointer_pos.and_then(|pos| map::hit(&blocks, pos - origin));
    // Freeze live hover focus and tooltips while a popup/context menu or marquee is active so
    // moving the cursor never hijacks the target or pops up a competing tooltip card.
    let hovered = if any_popup_open || res.secondary_clicked() || marquee_active {
        None
    } else {
        hit
    };
    draw_blocks(
        ui,
        index,
        &blocks,
        rect,
        model,
        hovered,
        view.focus.active_panel == Some(Panel::Map),
    );
    match marquee::update_treemap_marquee(ui, res.id, rect, &blocks, index, view.drag_behavior) {
        Some(TreemapMarqueeEvent::Update {
            entries,
            primary,
            additive,
            begin,
        }) => out.push(Op::SelectEntries {
            volume: disk.volume,
            entries,
            primary,
            additive,
            begin,
        }),
        Some(TreemapMarqueeEvent::End) => out.push(Op::EndMarquee),
        None => {}
    }

    let mut menu_key = if own_menu_open && !res.secondary_clicked() {
        ui.ctx().data(|d| d.get_temp::<Key>(menu_target_id))
    } else {
        None
    };
    if let Some(b) = hit {
        let key = Key {
            volume: disk.volume,
            entry: b.id,
        };
        if res.secondary_clicked() {
            if !model.selected.contains(key) {
                out.push(Op::Select(key, None, egui::Modifiers::NONE, false));
            }
            menu_key = Some(key);
            ui.ctx().data_mut(|d| d.insert_temp(menu_target_id, key));
        } else if !any_popup_open && !marquee_active {
            handle_hit(view, ui, index, disk, &res, b, out);
        }
    }
    if let Some(key) = menu_key.or_else(|| {
        (own_menu_open && !res.secondary_clicked())
            .then_some(model.selected.primary)
            .flatten()
    }) {
        view.menu(crate::commands::Panel::Map, &res, key, out);
    }
    if !res.context_menu_opened() {
        ui.ctx().data_mut(|d| d.remove::<Key>(menu_target_id));
    }
}
fn handle_hit(
    view: &View,
    ui: &Ui,
    index: &Index,
    disk: &crate::disk::Request,
    res: &egui::Response,
    b: Block,
    out: &mut Vec<Op>,
) {
    let strings = view.strings;
    let key = Key {
        volume: disk.volume,
        entry: b.id,
    };
    out.push(Op::Hover(Some(key)));
    if res.clicked() {
        out.push(Op::Select(key, None, ui.input(|i| i.modifiers), true));
    }
    if res.drag_started_by(egui::PointerButton::Primary)
        && view
            .drag_behavior
            .wants_file_drag(ui.input(|i| i.modifiers.ctrl))
    {
        out.push(Op::DragFiles(key));
    }
    if res.middle_clicked() {
        if index.is_dir(b.id) {
            out.push(Op::Drill(b.id));
        } else {
            out.push(Op::MiddleClickFile(key));
        }
    }
    if res.double_clicked() {
        if ui.input(|i| i.modifiers.command) {
            out.push(Op::Context(key, crate::commands::Command::Reveal));
        } else if index.is_dir(b.id) {
            out.push(Op::Drill(b.id));
        } else {
            out.push(Op::Context(key, crate::commands::Command::OpenItem));
        }
    }
    c::tooltip_card(res.clone(), u64::from(b.id.0), || {
        let title = path(index, b.id).display().to_string();
        let subtitle = b
            .aggregate
            .then(|| format!("{} · {}", strings.remainder, bytes(b.weight)));
        let rows = vec![
            (strings.logical.to_owned(), bytes(index.logical(b.id))),
            (strings.allocated.to_owned(), bytes(index.allocated(b.id))),
            (
                strings.disk_share.to_owned(),
                format!(
                    "{:.2}%",
                    100. * fraction(b.weight, disk.metric.bytes(index, fs_index::EntryId::ROOT))
                ),
            ),
            (
                strings.extension.to_owned(),
                ext(index, index.ext(b.id), strings),
            ),
        ];
        (title, subtitle, rows)
    });
}
#[derive(Clone)]
struct Visible {
    source: Arc<Vec<Block>>,
    revision: (u64, u64),
    size: Vec2,
    blocks: Arc<Vec<Block>>,
}
fn visible(ui: &Ui, disk: &crate::disk::Projection, index: &Index, size: Vec2) -> Arc<Vec<Block>> {
    let key = ui.id().with("visible-blocks");
    let revision = index.revision();
    if let Some(hit) = ui.ctx().data(|d| d.get_temp::<Visible>(key))
        && Arc::ptr_eq(&hit.source, &disk.blocks)
        && hit.revision == revision
        && hit.size == size
    {
        return hit.blocks;
    }
    let blocks = disk.visible_blocks(index, size);
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            key,
            Visible {
                source: disk.blocks.clone(),
                revision,
                size,
                blocks: blocks.clone(),
            },
        );
    });
    blocks
}
fn paint(
    ui: &Ui,
    index: &Index,
    blocks: &Arc<Vec<Block>>,
    extension: Option<u16>,
    bounds: Rect,
    bottom_radius: f32,
) {
    let palette_values = palette(ui.ctx());
    let cache_id = ui.id().with("mesh");
    let cached = ui.ctx().data(|data| data.get_temp::<PaintCache>(cache_id));
    let bottom_radius_bits = bottom_radius.to_bits();
    let painted = if let Some(cache) = cached.filter(|x| {
        Arc::ptr_eq(&x.blocks, blocks)
            && x.palette == palette_values
            && x.extension == extension
            && x.bounds == bounds
            && x.bottom_radius_bits == bottom_radius_bits
    }) {
        cache.mesh
    } else {
        let mesh = Arc::new(mesh(
            index,
            blocks,
            palette_values,
            extension,
            bounds,
            bottom_radius,
        ));
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                cache_id,
                PaintCache {
                    blocks: blocks.clone(),
                    palette: palette_values,
                    extension,
                    bounds,
                    bottom_radius_bits,
                    mesh: mesh.clone(),
                },
            );
        });
        mesh
    };
    ui.painter().add(Shape::Mesh(painted));
}
fn stroke_concentric_block(
    painter: &egui::Painter,
    rect: Rect,
    bounds: Rect,
    bottom_radius: f32,
    shrink_in: f32,
    stroke: Stroke,
) {
    let corner_r = bottom_radius.clamp(0., bounds.width().min(bounds.height()) * 0.5);
    let touches_corner = corner_r > 0.5
        && rect.bottom() > bounds.bottom() - corner_r
        && (rect.left() < bounds.left() + corner_r || rect.right() > bounds.right() - corner_r);
    if !touches_corner {
        painter.rect_stroke(rect.shrink(shrink_in), 0., stroke, StrokeKind::Inside);
        return;
    }
    let inset = shrink_in + stroke.width * 0.5;
    let mid = rect.shrink(inset);
    if !mid.is_positive() {
        return;
    }
    let poly = [
        (mid.left_top(), [0.; 4]),
        (mid.right_top(), [0.; 4]),
        (mid.right_bottom(), [0.; 4]),
        (mid.left_bottom(), [0.; 4]),
    ]
    .into_iter()
    .collect();
    let clipped = clip_concentric_bottom_corners(poly, rect, bounds, corner_r, inset);
    if clipped.len() >= 3 {
        let pts = clipped.into_iter().map(|(p, _)| p).collect();
        painter.add(Shape::closed_line(pts, stroke));
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Highlights {
    selected: Option<(Key, Rect)>,
    hover: Option<(Key, Rect)>,
}

/// Resolve the Treemap's two completely independent highlight rectangles:
/// - `selected`: strictly locked to `model.selected` (preferring `primary`), never influenced by hover.
/// - `hover`: strictly follows the direct cursor block (or cross-panel `model.hover` from Disk Tree).
fn resolve_highlight_rects(
    blocks: &[Block],
    volume: fs_index::VolumeId,
    origin: Vec2,
    model: &crate::browser::Model,
    hovered: Option<Block>,
) -> Highlights {
    let mut selected_primary = None;
    let mut selected_fallback = None;
    let mut cross_hovered = None;
    for b in blocks {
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

fn paint_treemap_highlights(
    ui: &Ui,
    bounds: Rect,
    bottom_radius: f32,
    highlights: Highlights,
    panel_focused: bool,
) {
    let palette_values = palette(ui.ctx());
    let origin = bounds.min.to_vec2();
    let size_key = ui.id().with("map-last-size");
    let prev_size = ui.ctx().data_mut(|d| {
        let old = d.get_temp::<Vec2>(size_key);
        d.insert_temp(size_key, bounds.size());
        old
    });
    // Live window or split-divider resizes snap 1:1 immediately; normal hover/selection moves glide.
    let animate = prev_size.is_none_or(|s| (s - bounds.size()).length_sq() <= 0.25);
    let hover_id = ui.id().with("map-hovered");
    let sel_id = ui.id().with("map-selected");
    // Paint hover underneath selection using the secondary accent with its own independent spring.
    if let Some((hover_key, rect)) = highlights.hover {
        let tracked = RectTrack::spring(
            ui.ctx(),
            hover_id,
            rect.translate(-origin),
            animate,
            Spring::Snappy,
        )
        .translate(origin);
        let merged_into_selected = highlights.selected.map(|(k, _)| k) == Some(hover_key)
            && (tracked.center() - rect.center()).length() <= 1.0
            && (tracked.size() - rect.size()).length() <= 1.0;
        if !merged_into_selected {
            let secondary = palette_values.accent[1];
            let halo = theme::contrast_ink(secondary).gamma_multiply(0.78);
            stroke_concentric_block(
                ui.painter(),
                tracked,
                bounds,
                bottom_radius,
                0.,
                Stroke::new(3.0_f32, halo),
            );
            stroke_concentric_block(
                ui.painter(),
                tracked,
                bounds,
                bottom_radius,
                0.75,
                Stroke::new(1.75_f32, secondary),
            );
            stroke_concentric_block(
                ui.painter(),
                tracked,
                bounds,
                bottom_radius,
                2.25,
                Stroke::new(1.5_f32, secondary.gamma_multiply(0.32)),
            );
        }
    } else {
        RectTrack::forget(ui.ctx(), hover_id);
    }
    // Paint the selected box with its own strictly decoupled spring (never driven by hover)
    // using the primary accent and a high-contrast outer halo.
    if let Some((_, rect)) = highlights.selected {
        let tracked = RectTrack::spring(
            ui.ctx(),
            sel_id,
            rect.translate(-origin),
            animate,
            Spring::Snappy,
        )
        .translate(origin);
        let primary = palette_values.accent[0];
        let halo = theme::contrast_ink(primary).gamma_multiply(0.92);
        let width = if panel_focused { 2.5_f32 } else { 2.25_f32 };
        stroke_concentric_block(
            ui.painter(),
            tracked,
            bounds,
            bottom_radius,
            0.,
            Stroke::new(4.0_f32, halo),
        );
        stroke_concentric_block(
            ui.painter(),
            tracked,
            bounds,
            bottom_radius,
            0.75,
            Stroke::new(width, primary),
        );
    } else {
        RectTrack::forget(ui.ctx(), sel_id);
    }
}

pub(crate) fn draw_blocks(
    ui: &Ui,
    index: &Index,
    blocks: &Arc<Vec<Block>>,
    bounds: Rect,
    model: &crate::browser::Model,
    hovered: Option<Block>,
    panel_focused: bool,
) {
    let palette_values = palette(ui.ctx());
    let l = theme::look(ui.ctx());
    let bottom_radius = (l.rounding - l.border - 1.).max(0.);
    let origin = bounds.min.to_vec2();
    let disk = model.disk.as_ref().expect("active disk");
    paint(ui, index, blocks, model.extension, bounds, bottom_radius);
    for b in blocks.iter() {
        let rect = b.rect.translate(origin);
        let is_leaf = b.aggregate || !index.is_dir(b.id) || !b.expanded;
        if rect.width() >= 34. && rect.height() >= 14. && is_leaf {
            let label = name(index, b.id);
            let corners = shades(index, *b, palette_values, model.extension);
            leaf_label(ui, rect, &label, b.weight, corners[1]);
        }
    }
    let highlights = resolve_highlight_rects(blocks, disk.volume, origin, model, hovered);
    if model.selected.len() > 1 {
        let primary_key = highlights.selected.map(|(k, _)| k);
        let accent = palette_values.accent[0];
        let halo = theme::contrast_ink(accent).gamma_multiply(0.75);
        for b in blocks.iter() {
            let is_leaf = b.aggregate || !index.is_dir(b.id) || !b.expanded;
            if !is_leaf {
                continue;
            }
            let key = Key {
                volume: disk.volume,
                entry: b.id,
            };
            if Some(key) == primary_key || !model.selected.contains(key) {
                continue;
            }
            let r = b.rect.translate(origin);
            if r.width() >= 4. && r.height() >= 4. {
                stroke_concentric_block(
                    ui.painter(),
                    r,
                    bounds,
                    bottom_radius,
                    0.,
                    Stroke::new(2.5_f32, halo),
                );
                stroke_concentric_block(
                    ui.painter(),
                    r,
                    bounds,
                    bottom_radius,
                    0.5,
                    Stroke::new(1.5_f32, accent),
                );
            }
        }
    }
    paint_treemap_highlights(ui, bounds, bottom_radius, highlights, panel_focused);
}

fn leaf_label(ui: &Ui, rect: egui::Rect, name_str: &str, weight: u64, body_fill: egui::Color32) {
    let ink = theme::contrast_ink(body_fill);
    let amount = bytes(weight);
    let paint = ui.painter_at(rect.shrink(0.5));
    let two_lines = rect.width() >= 52. && rect.height() >= 28.;
    if !two_lines {
        let inner = rect.shrink2(egui::vec2(3., 1.));
        let size = theme::TextRole::Caption
            .id(ui.ctx())
            .size
            .min((inner.height() - 1.).max(8.5))
            .clamp(8.5, 11.5);
        let text_line = if inner.width() >= 112. {
            format!("{name_str} · {amount}")
        } else {
            name_str.to_owned()
        };
        let line_box = egui::Rect::from_min_size(
            inner.min,
            egui::vec2(inner.width(), (size + 4.).min(inner.height())),
        );
        text::paint_line_sized(
            &paint,
            line_box,
            egui::Align::Min,
            &text_line,
            text::SizedSpec {
                size,
                mono: false,
                strong: true,
                truncate_width: Some(line_box.width()),
            },
            ink,
        );
        return;
    }
    let height = (rect.height() - 5.).min(32.);
    let limit = height * 0.44;
    let title_size = theme::TextRole::Caption
        .id(ui.ctx())
        .size
        .min(limit)
        .max(9.);
    let mono_size = theme::TextRole::MonoSmall
        .id(ui.ctx())
        .size
        .min(limit)
        .max(8.5);
    let inner = rect.shrink2(egui::vec2(4., 2.5));
    let label_box = egui::Rect::from_min_size(inner.min, egui::vec2(inner.width(), height));
    let (first, second) = label_box.split_top_bottom_at_y(label_box.center().y);
    text::paint_line_sized(
        &paint,
        first,
        egui::Align::Min,
        name_str,
        text::SizedSpec {
            size: title_size,
            mono: false,
            strong: true,
            truncate_width: Some(first.width()),
        },
        ink,
    );
    text::paint_line_sized(
        &paint,
        second,
        egui::Align::Min,
        &amount,
        text::SizedSpec {
            size: mono_size,
            mono: true,
            strong: false,
            truncate_width: Some(second.width()),
        },
        ink.gamma_multiply(0.88),
    );
}

#[cfg(test)]
mod tests {
    use super::{Block, Index, mesh};
    use fs_index::{EntryFlags as F, EntryId, Metadata, Volume, VolumeId};
    use ui_kit::tokens::{Accent, Palette};

    #[test]
    fn top_extensions_have_distinct_non_grey_colors() {
        for dark in [true, false] {
            let p = Palette::new(dark, Accent::Aurora);
            let mut seen = std::collections::HashSet::new();
            for ext in [
                "hds", "qcow2", "gguf", "pak", "bin", "mp4", "png", "zip", "rlib",
            ] {
                let color = super::color(p, ext.as_bytes());
                assert!(seen.insert(color), "{ext}");
                assert_ne!(color, p.overlay);
                let [r, g, b, _] = color.to_array();
                assert!(r.max(g).max(b) - r.min(g).min(b) > 24);
            }
            assert_ne!(super::color(p, b""), p.overlay);
            let ring: std::collections::HashSet<_> = (0..256)
                .map(|i| super::color(p, format!("unknown{i}").as_bytes()))
                .collect();
            assert_eq!(ring.len(), 12);
            for tint in ring {
                let fill = p.cushion(tint, false)[1];
                let lum = |color| {
                    let rgb = egui::Rgba::from(color);
                    0.2126 * rgb.r() + 0.7152 * rgb.g() + 0.0722 * rgb.b() + 0.05
                };
                let ratio = lum(fill) / lum(ui_kit::tokens::contrast_ink(fill));
                assert!(ratio.max(1. / ratio) >= 4.5);
            }
        }
    }

    #[test]
    fn unexpanded_leaf_directories_do_not_render_as_gutter_voids() {
        let mut index = Index::new(
            Volume {
                id: VolumeId(0),
                mount: "/".into(),
                uuid: String::new(),
                name: String::new(),
            },
            Metadata::default(),
        )
        .unwrap();
        let dir = index
            .insert(
                EntryId::ROOT,
                b"dense",
                Metadata {
                    inode: 2,
                    flags: F::IS_DIR,
                    ..Metadata::default()
                },
            )
            .unwrap();
        let block = Block {
            id: dir,
            rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(120., 80.)),
            aggregate: false,
            expanded: false,
            weight: 1024,
        };
        for dark in [true, false] {
            let p = Palette::new(dark, Accent::Aurora);
            let colors = super::shades(&index, block, p, None);
            assert_ne!(colors[1], p.gutter());
            assert_ne!(colors[0], colors[2]);
        }
    }

    #[test]
    fn cushion_uses_four_vertices_per_block_in_both_themes() {
        let mut index = Index::new(
            Volume {
                id: VolumeId(0),
                mount: "/".into(),
                uuid: String::new(),
                name: String::new(),
            },
            Metadata::default(),
        )
        .unwrap();
        let id = index
            .insert(EntryId::ROOT, b"photo.png", Metadata::default())
            .unwrap();
        let blocks = [Block {
            id,
            rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(128., 64.)),
            aggregate: false,
            expanded: false,
            weight: 1,
        }];
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(128., 64.));
        for dark in [true, false] {
            let palette = Palette::new(dark, Accent::Aurora);
            let result = mesh(&index, &blocks, palette, None, bounds, 0.);
            assert_eq!(result.vertices.len(), 4);
            assert_eq!(result.indices.len(), 6);
            assert_eq!(result.vertices[1].color, result.vertices[3].color);
            assert_ne!(result.vertices[0].color, result.vertices[1].color);
            assert_ne!(result.vertices[1].color, result.vertices[2].color);
            assert!(
                egui::Rgba::from(result.vertices[0].color).intensity()
                    > egui::Rgba::from(result.vertices[2].color).intensity()
            );
            // With bottom corner rounding enabled, every emitted vertex stays strictly inside
            // both concentric bottom-left and bottom-right circular arcs.
            let radius = 8.0_f32;
            let rounded = mesh(&index, &blocks, palette, None, bounds, radius);
            assert!(rounded.vertices.len() > 4);
            let left_arc_center = bounds.left_bottom() + egui::vec2(radius, -radius);
            let right_arc_center = bounds.right_bottom() - egui::vec2(radius, radius);
            for v in &rounded.vertices {
                if v.pos.x < left_arc_center.x && v.pos.y > left_arc_center.y {
                    assert!(
                        v.pos.distance(left_arc_center) <= radius + 0.15,
                        "vertex poked outside bottom-left arc: {:?}",
                        v.pos
                    );
                }
                if v.pos.x > right_arc_center.x && v.pos.y > right_arc_center.y {
                    assert!(
                        v.pos.distance(right_arc_center) <= radius + 0.15,
                        "vertex poked outside bottom-right arc: {:?}",
                        v.pos
                    );
                }
            }
        }
    }

    #[test]
    fn nested_gutter_corner_block_adapts_past_15pt_and_spares_siblings() {
        let mut index = Index::new(
            Volume {
                id: VolumeId(0),
                mount: "/".into(),
                uuid: String::new(),
                name: String::new(),
            },
            Metadata::default(),
        )
        .unwrap();
        let corner_id = index
            .insert(EntryId::ROOT, b"north.zip", Metadata::default())
            .unwrap();
        let sibling_id = index
            .insert(EntryId::ROOT, b"south.zip", Metadata::default())
            .unwrap();

        let bounds = egui::Rect::from_min_size(egui::pos2(10., 20.), egui::vec2(240., 120.));
        // Rounding = 20 pt, border = 2 pt -> bottom_radius = 17 pt, even on a short 22 pt block!
        let bottom_radius = 17.0_f32;
        let corner_local = egui::Rect::from_min_max(egui::pos2(1.5, 96.5), egui::pos2(80., 118.5));
        let sibling_local =
            egui::Rect::from_min_max(egui::pos2(80.5, 96.5), egui::pos2(160., 118.5));

        let blocks = [Block {
            id: corner_id,
            rect: corner_local,
            aggregate: false,
            expanded: false,
            weight: 100,
        }];
        let built = mesh(
            &index,
            &blocks,
            Palette::new(true, Accent::Aurora),
            None,
            bounds,
            bottom_radius,
        );
        let arc_center = bounds.left_bottom() + egui::vec2(bottom_radius, -bottom_radius);
        let expected_r = bottom_radius - 1.5 - 0.35;
        let mut curved_vertices = 0;
        let mut min_arc_y = f32::INFINITY;
        for v in &built.vertices {
            if v.pos.x < arc_center.x && v.pos.y > arc_center.y {
                curved_vertices += 1;
                min_arc_y = min_arc_y.min(v.pos.y);
                assert!(
                    v.pos.distance(arc_center) <= expected_r + 0.15,
                    "corner vertex {:?} poked outside concentric 17 pt arc (center={arc_center:?}, r={expected_r})",
                    v.pos
                );
            }
        }
        assert!(
            curved_vertices >= 12,
            "expected smooth 16-step arc vertices, got {curved_vertices}"
        );
        // Curve must reach well above the old h/2 = 11 pt cap (within 2 pt of bounds.bottom - 17).
        assert!(
            bounds.bottom() - min_arc_y > 14.5,
            "corner curve plateaued at {} pt above bottom instead of adapting to 17 pt",
            bounds.bottom() - min_arc_y
        );

        let sibling_mesh = mesh(
            &index,
            &[Block {
                id: sibling_id,
                rect: sibling_local,
                aggregate: false,
                expanded: false,
                weight: 100,
            }],
            Palette::new(true, Accent::Aurora),
            None,
            bounds,
            bottom_radius,
        );
        assert_eq!(sibling_mesh.vertices.len(), 4);
    }

    #[test]
    fn selected_and_hover_highlight_rects_stay_strictly_independent() {
        let vol = VolumeId(0);
        let mut index = Index::new(
            Volume {
                id: vol,
                mount: "/".into(),
                uuid: String::new(),
                name: String::new(),
            },
            Metadata::default(),
        )
        .unwrap();
        let id1 = index
            .insert(EntryId::ROOT, b"a.bin", Metadata::default())
            .unwrap();
        let id2 = index
            .insert(EntryId::ROOT, b"b.bin", Metadata::default())
            .unwrap();
        let first = Block {
            id: id1,
            rect: egui::Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(50., 50.)),
            aggregate: false,
            expanded: false,
            weight: 100,
        };
        let second = Block {
            id: id2,
            rect: egui::Rect::from_min_size(egui::pos2(60., 0.), egui::vec2(50., 50.)),
            aggregate: false,
            expanded: false,
            weight: 100,
        };
        let blocks = [first, second];
        let k1 = super::Key {
            volume: vol,
            entry: first.id,
        };
        let k2 = super::Key {
            volume: vol,
            entry: second.id,
        };
        let mut model = crate::browser::Model::default();
        model.selected.select_single_for_test(k1, &index);
        // Even when `model.hover` points to a block later in `blocks`, `selected` must stay locked on `k1`.
        model.hover = Some(k2);
        let h_direct =
            super::resolve_highlight_rects(&blocks, vol, egui::Vec2::ZERO, &model, Some(second));
        assert_eq!(h_direct.selected, Some((k1, first.rect)));
        assert_eq!(h_direct.hover, Some((k2, second.rect)));

        // Cross-panel hover (cursor outside Treemap) drives `hover`, never `selected`.
        let h_cross = super::resolve_highlight_rects(&blocks, vol, egui::Vec2::ZERO, &model, None);
        assert_eq!(h_cross.selected, Some((k1, first.rect)));
        assert_eq!(h_cross.hover, Some((k2, second.rect)));
    }

    #[test]
    fn treemap_hover_glides_independently_without_perturbing_selection() {
        let first = egui::Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(50., 50.));
        let second = egui::Rect::from_min_size(egui::pos2(60., 0.), egui::vec2(50., 50.));
        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look::default();
        ui_kit::tokens::apply(&ctx, look, Palette::new(true, look.accent));
        let sel_id = egui::Id::new("test-map-sel");
        let hov_id = egui::Id::new("test-map-hov");
        ctx.input_mut(|i| i.time = 0.0);
        assert_eq!(
            ui_kit::motion::RectTrack::spring(&ctx, sel_id, first, true, super::Spring::Snappy),
            first
        );
        assert_eq!(
            ui_kit::motion::RectTrack::spring(&ctx, hov_id, first, true, super::Spring::Snappy),
            first
        );
        ctx.input_mut(|i| i.time = 0.04);
        let _ =
            ui_kit::motion::RectTrack::spring(&ctx, hov_id, second, true, super::Spring::Snappy);
        ctx.input_mut(|i| i.time = 0.08);
        let sel_while_hover_moves =
            ui_kit::motion::RectTrack::spring(&ctx, sel_id, first, true, super::Spring::Snappy);
        let mid_hover =
            ui_kit::motion::RectTrack::spring(&ctx, hov_id, second, true, super::Spring::Snappy);
        assert_eq!(sel_while_hover_moves, first);
        assert!(
            mid_hover.left() > first.left() + 5. && mid_hover.left() < second.left() - 5.,
            "expected smooth hover glide, got {mid_hover:?}"
        );
    }
}
