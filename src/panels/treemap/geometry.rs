use crate::map::Block;
use egui::{Mesh, Pos2, Rect, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use fs_index::VolumeIndex as Index;
use std::sync::Arc;
use ui_kit::{
    motion::{DurationPreset, Easing, ScalarTrack},
    theme::{Palette, TreemapColorTable, palette},
};

#[derive(Clone, Copy, Debug)]
pub(super) struct ExtBlend {
    from: Option<u16>,
    to: Option<u16>,
    from_blend: Option<(Option<u16>, f32)>,
    seq: u64,
    t: f32,
}

impl ExtBlend {
    pub(super) fn settled(extension: Option<u16>) -> Self {
        Self {
            from: extension,
            to: extension,
            from_blend: None,
            seq: 0,
            t: 1.0,
        }
    }

    fn raw_mute(selected: Option<u16>, block_ext: Option<u16>) -> f32 {
        match (selected, block_ext) {
            (None, _) => 0.0,
            (Some(_), None) => 1.0,
            (Some(sel), Some(ext)) => f32::from(sel != ext),
        }
    }

    pub(super) fn mute_for(self, block_ext: Option<u16>) -> f32 {
        let end = Self::raw_mute(self.to, block_ext);
        if self.t >= 0.999 {
            return end;
        }
        let start = match self.from_blend {
            Some((prev_from, prev_t)) => {
                let a = Self::raw_mute(prev_from, block_ext);
                let b = Self::raw_mute(self.from, block_ext);
                a + (b - a) * prev_t
            }
            None => Self::raw_mute(self.from, block_ext),
        };
        start + (end - start) * self.t
    }

    pub(super) fn is_animating(self) -> bool {
        self.t < 0.999
    }

    pub(super) fn step(ui: &Ui, target: Option<u16>, animate: bool) -> Self {
        let state_id = ui.id().with("map-ext-blend");
        let anim_base = ui.id().with("map-ext-blend-anim");
        let prev = ui.ctx().data(|d| d.get_temp::<Self>(state_id));
        let mut next = match prev {
            None => Self::settled(target),
            Some(mut cur) if !animate => {
                cur.from = target;
                cur.to = target;
                cur.from_blend = None;
                cur.t = 1.0;
                cur
            }
            Some(mut cur) if cur.to != target => {
                ScalarTrack::forget(ui.ctx(), anim_base.with(cur.seq));
                cur.seq = cur.seq.wrapping_add(1);
                cur.from_blend = (cur.t < 0.999).then_some((cur.from, cur.t));
                cur.from = cur.to;
                cur.to = target;
                cur.t = 0.0;
                cur
            }
            Some(cur) => cur,
        };
        if next.t < 0.999 {
            next.t = ScalarTrack::sample_from(
                ui.ctx(),
                anim_base.with(next.seq),
                0.0,
                1.0,
                DurationPreset::Normal,
                Easing::EaseOutCubic,
            )
            .clamp(0.0, 1.0);
            if next.t >= 0.999 {
                next.from = next.to;
                next.from_blend = None;
                next.t = 1.0;
            }
        }
        ui.ctx().data_mut(|d| d.insert_temp(state_id, next));
        next
    }
}

pub(super) fn shades_blended(
    index: &Index,
    b: Block,
    p: Palette,
    colors: &TreemapColorTable,
    blend: ExtBlend,
) -> [egui::Color32; 4] {
    if b.expanded {
        return [p.gutter(); 4];
    }
    if b.aggregate || index.is_dir(b.id) {
        // Unexpanded leaf directory or aggregate tail: fill softly instead of painting a dark
        // gutter hole.
        return p.cushion_muted(p.no_extension, blend.mute_for(None));
    }
    let ext = index.ext(b.id);
    p.cushion_muted(
        colors.color_for(index.extension(ext)),
        blend.mute_for(Some(ext)),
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
        let inward = vec2(-mid.cos(), -mid.sin());
        poly = clip_half_plane(&poly, p0, inward);
        if poly.len() < 3 {
            break;
        }
    }
    poly
}

pub(super) fn to_color32(c: [f32; 4]) -> egui::Color32 {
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
pub(super) fn clip_concentric_bottom_corners(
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

pub(super) fn append_block_to_mesh(
    mesh: &mut Mesh,
    block_rect: Rect,
    bounds: Rect,
    corner_r: f32,
    seam: f32,
    colors: [egui::Color32; 4],
) {
    let r = block_rect.shrink(seam);
    if !r.is_positive() {
        return;
    }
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
        return;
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

pub(crate) fn mesh(
    index: &Index,
    blocks: &[Block],
    palette_values: Palette,
    colors: &TreemapColorTable,
    extension: Option<u16>,
    bounds: Rect,
    bottom_radius: f32,
) -> Mesh {
    mesh_blended(
        index,
        blocks,
        palette_values,
        colors,
        ExtBlend::settled(extension),
        bounds,
        bottom_radius,
    )
}

pub(super) fn mesh_blended(
    index: &Index,
    blocks: &[Block],
    palette_values: Palette,
    colors: &TreemapColorTable,
    blend: ExtBlend,
    bounds: Rect,
    bottom_radius: f32,
) -> Mesh {
    let origin = bounds.min.to_vec2();
    let corner_r = bottom_radius.clamp(0., bounds.width().min(bounds.height()) * 0.5);
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(blocks.len() * 4);
    mesh.reserve_triangles(blocks.len() * 2);
    let gutter = [palette_values.gutter(); 4];
    let collapsed = palette_values.cushion_muted(palette_values.no_extension, blend.mute_for(None));
    for &block in blocks {
        let container = block.expanded;
        let seam = if container || block.rect.width() < 6. || block.rect.height() < 6. {
            0.
        } else {
            0.35
        };
        let block_rect = block.rect.translate(origin);
        let colors = if container {
            gutter
        } else if block.aggregate || index.is_dir(block.id) {
            collapsed
        } else {
            let ext = index.ext(block.id);
            palette_values.cushion_muted(
                colors.color_for(index.extension(ext)),
                blend.mute_for(Some(ext)),
            )
        };
        append_block_to_mesh(&mut mesh, block_rect, bounds, corner_r, seam, colors);
    }
    mesh
}

#[derive(Clone, Copy)]
pub(super) struct ZoomMeshCtx<'a> {
    pub index: &'a Index,
    pub lod: &'a super::lod::LodFrame,
    pub palette: Palette,
    pub colors: &'a TreemapColorTable,
    pub blend: ExtBlend,
    pub cam: super::viewport::CameraView,
    pub bottom_radius: f32,
}

/// Build a viewport-culled Treemap mesh through the active zoom/pan camera using `f64` block
/// coordinates and per-group LOD crossfade opacities so seams stay constant (`0.35 pt`) and
/// newly unfolded or folded-back LOD groups crossfade seamlessly.
pub(super) fn mesh_transformed(ctx: &ZoomMeshCtx<'_>) -> Mesh {
    let bounds = ctx.cam.bounds;
    let corner_r = ctx
        .bottom_radius
        .clamp(0., bounds.width().min(bounds.height()) * 0.5);
    let mut mesh = Mesh::default();
    let neutral_collapsed = ctx
        .palette
        .cushion_muted(ctx.palette.no_extension, ctx.blend.mute_for(None));
    let gutter = [ctx.palette.gutter(); 4];

    for lb in ctx.lod.blocks.iter() {
        let screen_rect = ctx.cam.rect64_to_screen(lb.rect64);
        if !screen_rect.intersects(bounds) {
            continue;
        }
        let child_alpha = ctx.lod.alpha_for(lb.lod_group);
        if child_alpha <= 0.005 {
            continue;
        }
        let container = lb.block.expanded;
        if !container && (screen_rect.width() < 1.2 || screen_rect.height() < 1.2) {
            continue;
        }
        let seam = if container || screen_rect.width() < 6. || screen_rect.height() < 6. {
            0.
        } else {
            0.35
        };
        if container {
            let own_alpha = ctx.lod.alpha_for(lb.own_group);
            if own_alpha < 0.995 {
                // Keep the parent's collapsed neutral cushion visible underneath while its
                // newly unfolded children crossfade in so no dark gutter void flashes.
                let base_cols = if child_alpha < 0.995 {
                    neutral_collapsed.map(|c| c.gamma_multiply(child_alpha))
                } else {
                    neutral_collapsed
                };
                append_block_to_mesh(&mut mesh, screen_rect, bounds, corner_r, 0., base_cols);
                let g_alpha = child_alpha * own_alpha;
                if g_alpha > 0.01 {
                    let gut_cols = gutter.map(|c| c.gamma_multiply(g_alpha));
                    append_block_to_mesh(&mut mesh, screen_rect, bounds, corner_r, 0., gut_cols);
                }
            } else {
                let gut_cols = if child_alpha < 0.995 {
                    gutter.map(|c| c.gamma_multiply(child_alpha))
                } else {
                    gutter
                };
                append_block_to_mesh(&mut mesh, screen_rect, bounds, corner_r, 0., gut_cols);
            }
            continue;
        }
        let mut cell_colors =
            shades_blended(ctx.index, lb.block, ctx.palette, ctx.colors, ctx.blend);
        if child_alpha < 0.995 {
            cell_colors = cell_colors.map(|c| c.gamma_multiply(child_alpha));
        }
        append_block_to_mesh(&mut mesh, screen_rect, bounds, corner_r, seam, cell_colors);
    }

    append_departing_lod(&mut mesh, ctx, corner_r);
    mesh
}

/// Build an overlay mesh for folded-back LOD children dissolving out on top of `1x` `static_mesh`.
pub(super) fn mesh_departing_lod(ctx: &ZoomMeshCtx<'_>) -> Mesh {
    let bounds = ctx.cam.bounds;
    let corner_r = ctx
        .bottom_radius
        .clamp(0., bounds.width().min(bounds.height()) * 0.5);
    let mut mesh = Mesh::default();
    append_departing_lod(&mut mesh, ctx, corner_r);
    mesh
}

fn append_departing_lod(mesh: &mut Mesh, ctx: &ZoomMeshCtx<'_>, corner_r: f32) {
    let bounds = ctx.cam.bounds;
    for &(lb, alpha) in &ctx.lod.departing {
        if lb.block.expanded || alpha <= 0.005 {
            continue;
        }
        let screen_rect = ctx.cam.rect64_to_screen(lb.rect64);
        if !screen_rect.intersects(bounds)
            || screen_rect.width() < 1.2
            || screen_rect.height() < 1.2
        {
            continue;
        }
        let seam = if screen_rect.width() < 6. || screen_rect.height() < 6. {
            0.
        } else {
            0.35
        };
        let cell_colors = shades_blended(ctx.index, lb.block, ctx.palette, ctx.colors, ctx.blend)
            .map(|c| c.gamma_multiply(alpha));
        append_block_to_mesh(mesh, screen_rect, bounds, corner_r, seam, cell_colors);
    }
}

/// Remap a cached `1x` static mesh from `src_bounds` into a minimap `dst_rect` with zero layout
/// or color recomputation.
pub(super) fn remap_mesh_rect(src: &Mesh, src_bounds: Rect, dst_rect: Rect) -> Mesh {
    let mut out = src.clone();
    let sx = dst_rect.width() / src_bounds.width().max(1.);
    let sy = dst_rect.height() / src_bounds.height().max(1.);
    for v in &mut out.vertices {
        v.pos = pos2(
            dst_rect.min.x + (v.pos.x - src_bounds.min.x) * sx,
            dst_rect.min.y + (v.pos.y - src_bounds.min.y) * sy,
        );
    }
    out
}

#[derive(Clone)]
struct PaintCache {
    blocks: Arc<Vec<Block>>,
    palette: Palette,
    color_table: Arc<TreemapColorTable>,
    extension: Option<u16>,
    bounds: Rect,
    bottom_radius_bits: u32,
    mesh: Arc<Mesh>,
}

pub(super) fn cached_static_mesh(
    ui: &Ui,
    index: &Index,
    blocks: &Arc<Vec<Block>>,
    color_table: &Arc<TreemapColorTable>,
    extension: Option<u16>,
    bounds: Rect,
    bottom_radius: f32,
) -> Arc<Mesh> {
    let palette_values = palette(ui.ctx());
    let cache_id = ui.id().with("mesh");
    let cached = ui.ctx().data(|data| data.get_temp::<PaintCache>(cache_id));
    let bottom_radius_bits = bottom_radius.to_bits();
    if let Some(cache) = cached.filter(|x| {
        Arc::ptr_eq(&x.blocks, blocks)
            && Arc::ptr_eq(&x.color_table, color_table)
            && x.palette == palette_values
            && x.extension == extension
            && x.bounds.size() == bounds.size()
            && x.bottom_radius_bits == bottom_radius_bits
    }) {
        if cache.bounds.min == bounds.min {
            return cache.mesh;
        }
        // Workspace transitions translate the treemap horizontally without changing its size:
        // shift cached vertices directly instead of rebuilding 10,000+ clipped polygons per frame.
        let mut shifted = (*cache.mesh).clone();
        shifted.translate(bounds.min - cache.bounds.min);
        Arc::new(shifted)
    } else {
        let built = Arc::new(mesh(
            index,
            blocks,
            palette_values,
            color_table,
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
                    color_table: color_table.clone(),
                    extension,
                    bounds,
                    bottom_radius_bits,
                    mesh: built.clone(),
                },
            );
        });
        built
    }
}

pub(super) fn fill_concentric_block(
    painter: &egui::Painter,
    rect: Rect,
    bounds: Rect,
    bottom_radius: f32,
    color: egui::Color32,
) {
    if !rect.is_positive() {
        return;
    }
    let corner_r = bottom_radius.clamp(0., bounds.width().min(bounds.height()) * 0.5);
    let touches_corner = corner_r > 0.5
        && rect.bottom() > bounds.bottom() - corner_r
        && (rect.left() < bounds.left() + corner_r || rect.right() > bounds.right() - corner_r);
    if !touches_corner {
        painter.rect_filled(rect, 0., color);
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
        let pts = clipped.into_iter().map(|(p, _)| p).collect();
        painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
    }
}

pub(super) fn stroke_concentric_block(
    painter: &egui::Painter,
    rect: Rect,
    bounds: Rect,
    bottom_radius: f32,
    shrink_in: f32,
    mut stroke: Stroke,
) {
    let inner = rect.shrink(shrink_in);
    if !inner.is_positive() {
        return;
    }
    stroke.width = stroke.width.min(inner.width().min(inner.height()));
    let corner_r = bottom_radius.clamp(0., bounds.width().min(bounds.height()) * 0.5);
    let touches_corner = corner_r > 0.5
        && rect.bottom() > bounds.bottom() - corner_r
        && (rect.left() < bounds.left() + corner_r || rect.right() > bounds.right() - corner_r);
    if !touches_corner {
        painter.rect_stroke(inner, 0., stroke, StrokeKind::Inside);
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
