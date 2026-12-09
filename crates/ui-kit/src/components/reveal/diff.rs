use super::text_diff::{TextDiffInput, TextQuadSplit, refine_text_diffs, slice_clipped_quad};
use crate::text::TextQuadMeta;
use egui::{
    Pos2, Rect, Shape, Stroke, StrokeKind, Vec2,
    epaint::{ClippedShape, ColorMode, PathStroke},
};
use rustc_hash::FxHashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

/// 128-bit structural fingerprint of one leaf [`ClippedShape`] normalized relative to its stage
/// origin, capturing geometry, position, texture/UVs, colors, and effective clip bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ShapeKey(u64, u64);

/// Captured shapes and CoreText metadata for one fade-stage frame.
#[derive(Clone, Copy)]
pub(super) struct FadeSnapshot<'a> {
    pub shapes: &'a [ClippedShape],
    pub texts: &'a [TextQuadMeta],
    pub origin: Pos2,
    pub clip: Rect,
}

/// Partitioning rules kept for the duration of an arriving diff-fade transition.
pub(super) struct FadePartition {
    /// Multiset of whole leaf [`ShapeKey`]s that remained unchanged across the state switch.
    pub static_keys: FxHashMap<ShapeKey, usize>,
    /// Character-level splits for arriving text quads that share static runs with `prev`.
    pub text_splits: FxHashMap<ShapeKey, Vec<TextQuadSplit>>,
}

impl FadePartition {
    pub(super) fn has_static(&self) -> bool {
        !self.static_keys.is_empty() || !self.text_splits.is_empty()
    }
}

/// Result of diffing previous-state shapes against current-state shapes for a fade transition.
pub(super) struct FadeDiff {
    /// Rules for keeping unchanged whole shapes and static text spans crisp during arrival.
    pub partition: FadePartition,
    /// Leaf shapes (and departing text character slices) present only in the departing state.
    pub departing: Vec<ClippedShape>,
    /// Whether at least one leaf shape or character slice in the current state differs from `prev`.
    pub has_arriving: bool,
}

/// Z-order-preserving split of current-frame shapes while a partial diff fade is active.
pub(super) struct PartitionedFrame {
    /// Unchanged shapes that do not overlap any earlier arriving shape (painted crisp underneath).
    pub static_under: Vec<ClippedShape>,
    /// Changed shapes (painted with fade-in + lift above departing ghost).
    pub arriving: Vec<ClippedShape>,
    /// Unchanged shapes that visually overlap an earlier arriving shape (painted crisp on top).
    pub static_over: Vec<ClippedShape>,
}

struct DualHasher(DefaultHasher, DefaultHasher);

impl DualHasher {
    fn new() -> Self {
        let mut h1 = DefaultHasher::new();
        let mut h2 = DefaultHasher::new();
        0x243F_6A88_85A3_08D3_u64.hash(&mut h1);
        0x1319_8A2E_0370_7344_u64.hash(&mut h2);
        Self(h1, h2)
    }

    fn feed<T: Hash>(&mut self, value: T) {
        value.hash(&mut self.0);
        value.hash(&mut self.1);
    }

    fn finish(self) -> ShapeKey {
        ShapeKey(self.0.finish(), self.1.finish())
    }
}

fn q_coord(v: f32) -> i32 {
    (v.clamp(-1e6, 1e6) * 8.0).round() as i32
}

fn q_exact(v: f32) -> u32 {
    if v == 0.0 { 0 } else { v.to_bits() }
}

fn feed_pos(h: &mut DualHasher, p: Pos2, origin: Pos2) {
    h.feed(q_coord(p.x - origin.x));
    h.feed(q_coord(p.y - origin.y));
}

fn feed_vec(h: &mut DualHasher, v: Vec2) {
    h.feed(q_coord(v.x));
    h.feed(q_coord(v.y));
}

fn feed_rect(h: &mut DualHasher, r: Rect, origin: Pos2) {
    feed_pos(h, r.min, origin);
    feed_pos(h, r.max, origin);
}

fn feed_stroke(h: &mut DualHasher, s: Stroke) {
    h.feed(q_coord(s.width));
    h.feed(s.color.to_array());
}

fn stroke_kind_tag(kind: StrokeKind) -> u8 {
    match kind {
        StrokeKind::Inside => 0,
        StrokeKind::Middle => 1,
        StrokeKind::Outside => 2,
    }
}

fn feed_path_stroke(h: &mut DualHasher, s: &PathStroke) -> bool {
    let ColorMode::Solid(color) = s.color else {
        return false;
    };
    h.feed(q_coord(s.width));
    h.feed(color.to_array());
    h.feed(stroke_kind_tag(s.kind));
    true
}

fn flatten_into(item: &ClippedShape, out: &mut Vec<ClippedShape>) {
    match &item.shape {
        Shape::Noop => {}
        Shape::Vec(children) => {
            for child in children {
                let nested = ClippedShape {
                    clip_rect: item.clip_rect,
                    shape: child.clone(),
                };
                flatten_into(&nested, out);
            }
        }
        _ => out.push(item.clone()),
    }
}

fn flatten_leaves(shapes: &[ClippedShape]) -> Vec<ClippedShape> {
    let mut leaves = Vec::with_capacity(shapes.len());
    for item in shapes {
        flatten_into(item, &mut leaves);
    }
    leaves
}

fn feed_rect_shape(h: &mut DualHasher, r: &egui::epaint::RectShape, origin: Pos2) {
    h.feed(5u8);
    feed_rect(h, r.rect, origin);
    h.feed([
        r.corner_radius.nw,
        r.corner_radius.ne,
        r.corner_radius.sw,
        r.corner_radius.se,
    ]);
    h.feed(r.fill.to_array());
    feed_stroke(h, r.stroke);
    h.feed(stroke_kind_tag(r.stroke_kind));
    h.feed(r.round_to_pixels);
    h.feed(q_exact(r.blur_width));
    if let Some(brush) = &r.brush {
        h.feed(1u8);
        h.feed(brush.fill_texture_id);
        h.feed(q_exact(brush.uv.min.x));
        h.feed(q_exact(brush.uv.min.y));
        h.feed(q_exact(brush.uv.max.x));
        h.feed(q_exact(brush.uv.max.y));
    } else {
        h.feed(0u8);
    }
}

fn feed_mesh_shape(h: &mut DualHasher, m: &egui::epaint::Mesh, origin: Pos2) {
    h.feed(6u8);
    h.feed(m.texture_id);
    h.feed(m.indices.len());
    for &idx in &m.indices {
        h.feed(idx);
    }
    h.feed(m.vertices.len());
    for v in &m.vertices {
        feed_pos(h, v.pos, origin);
        h.feed(q_exact(v.uv.x));
        h.feed(q_exact(v.uv.y));
        h.feed(v.color.to_array());
    }
}

fn feed_text_shape(h: &mut DualHasher, t: &egui::epaint::TextShape, origin: Pos2) {
    h.feed(7u8);
    feed_pos(h, t.pos, origin);
    h.feed(t.galley.job.text.as_str());
    feed_rect(h, t.galley.rect, Pos2::ZERO);
    h.feed(t.galley.job.sections.len());
    for sec in &t.galley.job.sections {
        h.feed((sec.byte_range.start, sec.byte_range.end));
        h.feed(sec.format.color.to_array());
        h.feed(q_exact(sec.format.font_id.size));
        h.feed(sec.format.background.to_array());
    }
    feed_stroke(h, t.underline);
    h.feed(t.fallback_color.to_array());
    h.feed(t.override_text_color.map(|c| c.to_array()));
    h.feed(q_exact(t.opacity_factor));
    h.feed(q_exact(t.angle));
}

/// Fingerprint a single leaf shape relative to `origin`, returning `None` for non-comparable
/// shapes (`Callback`, UV-closure strokes) or completely clipped-out geometry.
fn fingerprint_leaf(item: &ClippedShape, origin: Pos2, stage_clip: Rect) -> Option<ShapeKey> {
    let eff_clip = item.clip_rect.intersect(stage_clip);
    if !eff_clip.is_positive() {
        return None;
    }
    let bounds = item.shape.visual_bounding_rect();
    // Hash the shape's actual visible clipped intersection rather than the container's raw
    // clip rect, so resizing a container below an unclipped static element never makes it blur.
    let vis_clip = if bounds.is_positive() {
        let clipped = bounds.intersect(eff_clip);
        if !clipped.is_positive() {
            return None;
        }
        clipped
    } else {
        eff_clip
    };
    let mut h = DualHasher::new();
    feed_rect(&mut h, vis_clip, origin);
    match &item.shape {
        Shape::Noop | Shape::Vec(_) | Shape::Callback(_) => return None,
        Shape::Circle(c) => {
            h.feed(1u8);
            feed_pos(&mut h, c.center, origin);
            h.feed(q_coord(c.radius));
            h.feed(c.fill.to_array());
            feed_stroke(&mut h, c.stroke);
        }
        Shape::Ellipse(e) => {
            h.feed(2u8);
            feed_pos(&mut h, e.center, origin);
            feed_vec(&mut h, e.radius);
            h.feed(e.fill.to_array());
            feed_stroke(&mut h, e.stroke);
        }
        Shape::LineSegment { points, stroke } => {
            h.feed(3u8);
            feed_pos(&mut h, points[0], origin);
            feed_pos(&mut h, points[1], origin);
            feed_stroke(&mut h, *stroke);
        }
        Shape::Path(p) => {
            h.feed(4u8);
            h.feed(p.closed);
            h.feed(p.fill.to_array());
            if !feed_path_stroke(&mut h, &p.stroke) {
                return None;
            }
            h.feed(p.points.len());
            for &pt in &p.points {
                feed_pos(&mut h, pt, origin);
            }
        }
        Shape::Rect(r) => feed_rect_shape(&mut h, r, origin),
        Shape::Mesh(m) => feed_mesh_shape(&mut h, m, origin),
        Shape::Text(t) => feed_text_shape(&mut h, t, origin),
        Shape::QuadraticBezier(b) => {
            h.feed(8u8);
            for &pt in &b.points {
                feed_pos(&mut h, pt, origin);
            }
            h.feed(b.closed);
            h.feed(b.fill.to_array());
            if !feed_path_stroke(&mut h, &b.stroke) {
                return None;
            }
        }
        Shape::CubicBezier(b) => {
            h.feed(9u8);
            for &pt in &b.points {
                feed_pos(&mut h, pt, origin);
            }
            h.feed(b.closed);
            h.feed(b.fill.to_array());
            if !feed_path_stroke(&mut h, &b.stroke) {
                return None;
            }
        }
    }
    Some(h.finish())
}

/// Compare departing (`prev`) and arriving (`curr`) snapshots by content and relative position,
/// separating unchanged static shapes and unchanged text characters from genuinely changing parts.
pub(super) fn diff_fade_shapes(prev: FadeSnapshot<'_>, curr: FadeSnapshot<'_>) -> FadeDiff {
    let prev_leaves = flatten_leaves(prev.shapes);
    let curr_leaves = flatten_leaves(curr.shapes);

    let mut curr_counts: FxHashMap<ShapeKey, usize> =
        FxHashMap::with_capacity_and_hasher(curr_leaves.len(), rustc_hash::FxBuildHasher);
    let mut curr_visible: Vec<(ClippedShape, Option<ShapeKey>)> =
        Vec::with_capacity(curr_leaves.len());
    for leaf in curr_leaves {
        if !leaf.clip_rect.intersect(curr.clip).is_positive() {
            continue;
        }
        let key = fingerprint_leaf(&leaf, curr.origin, curr.clip);
        if let Some(k) = key {
            *curr_counts.entry(k).or_insert(0) += 1;
        }
        curr_visible.push((leaf, key));
    }
    let curr_total_visible = curr_visible.len();

    let mut matched = 0usize;
    let mut static_keys: FxHashMap<ShapeKey, usize> = FxHashMap::default();
    let mut unmatched_prev = Vec::new();
    for leaf in prev_leaves {
        if !leaf.clip_rect.intersect(prev.clip).is_positive() {
            continue;
        }
        if let Some(key) = fingerprint_leaf(&leaf, prev.origin, prev.clip)
            && let Some(rem) = curr_counts.get_mut(&key)
            && *rem > 0
        {
            *rem -= 1;
            matched += 1;
            *static_keys.entry(key).or_insert(0) += 1;
            continue;
        }
        unmatched_prev.push(leaf);
    }

    let mut skip_static = static_keys.clone();
    let mut unmatched_curr: Vec<(ClippedShape, ShapeKey)> = Vec::new();
    for (leaf, key_opt) in curr_visible {
        if let Some(key) = key_opt {
            if let Some(rem) = skip_static.get_mut(&key)
                && *rem > 0
            {
                *rem -= 1;
                continue;
            }
            unmatched_curr.push((leaf, key));
        }
    }

    let refined = refine_text_diffs(
        unmatched_prev,
        &unmatched_curr,
        &TextDiffInput {
            prev_texts: prev.texts,
            prev_origin: prev.origin,
            prev_clip: prev.clip,
            curr_texts: curr.texts,
            curr_origin: curr.origin,
            curr_clip: curr.clip,
        },
    );

    FadeDiff {
        partition: FadePartition {
            static_keys,
            text_splits: refined.text_splits,
        },
        departing: refined.departing,
        has_arriving: curr_total_visible > matched + refined.fully_static_curr,
    }
}

fn push_static_with_occlusion(
    leaf: ClippedShape,
    curr_clip: Rect,
    arriving_bounds: &[Rect],
    static_under: &mut Vec<ClippedShape>,
    static_over: &mut Vec<ClippedShape>,
) {
    let bounds = leaf
        .shape
        .visual_bounding_rect()
        .intersect(leaf.clip_rect)
        .intersect(curr_clip);
    if bounds.is_positive() && arriving_bounds.iter().any(|b| b.intersects(bounds)) {
        static_over.push(leaf);
    } else {
        static_under.push(leaf);
    }
}

/// Partition current-frame shapes into crisp unchanged shapes/character slices (`static_under` /
/// `static_over`) and changed `arriving` shapes while preserving exact paint-order occlusion.
pub(super) fn partition_frame_shapes(
    curr: &[ClippedShape],
    curr_origin: Pos2,
    curr_clip: Rect,
    partition: &FadePartition,
) -> PartitionedFrame {
    let leaves = flatten_leaves(curr);
    let mut remaining_static = partition.static_keys.clone();
    let mut remaining_splits = partition.text_splits.clone();
    let mut static_under = Vec::with_capacity(leaves.len());
    let mut arriving = Vec::new();
    let mut static_over = Vec::new();
    let mut arriving_bounds: Vec<Rect> = Vec::new();

    for leaf in leaves {
        let key = fingerprint_leaf(&leaf, curr_origin, curr_clip);
        let is_whole_static = key.is_some_and(|k| {
            if let Some(rem) = remaining_static.get_mut(&k)
                && *rem > 0
            {
                *rem -= 1;
                return true;
            }
            false
        });
        if is_whole_static {
            push_static_with_occlusion(
                leaf,
                curr_clip,
                &arriving_bounds,
                &mut static_under,
                &mut static_over,
            );
            continue;
        }
        if let Some(k) = key
            && let Some(queue) = remaining_splits.get_mut(&k)
            && let Some(split) = queue.pop()
        {
            for slice in &split.static_slices {
                if let Some(sub) = slice_clipped_quad(&leaf, *slice) {
                    push_static_with_occlusion(
                        sub,
                        curr_clip,
                        &arriving_bounds,
                        &mut static_under,
                        &mut static_over,
                    );
                }
            }
            for slice in &split.arriving_slices {
                if let Some(sub) = slice_clipped_quad(&leaf, *slice) {
                    let bounds = sub
                        .shape
                        .visual_bounding_rect()
                        .intersect(sub.clip_rect)
                        .intersect(curr_clip);
                    if bounds.is_positive() {
                        arriving_bounds.push(bounds);
                    }
                    arriving.push(sub);
                }
            }
            continue;
        }
        let bounds = leaf
            .shape
            .visual_bounding_rect()
            .intersect(leaf.clip_rect)
            .intersect(curr_clip);
        if bounds.is_positive() {
            arriving_bounds.push(bounds);
        }
        arriving.push(leaf);
    }

    PartitionedFrame {
        static_under,
        arriving,
        static_over,
    }
}
