use super::diff::ShapeKey;
use crate::{
    macos::text::{CharBox, CharLinesSpec, MeasuredLine, measure_char_lines},
    text::{TextLayoutKind, TextQuadMeta},
};
use egui::{Mesh, Pos2, Rect, Shape, epaint::ClippedShape, lerp, pos2};
use rustc_hash::FxHashMap;

const BASELINE_TOL: f32 = 0.75;
const CHAR_POS_TOL: f32 = 0.6;

/// Normalized `[0.0 ..= 1.0]` sub-rectangle inside a single CoreText textured quad.
#[derive(Clone, Copy, Debug)]
pub(super) struct LocalSlice {
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
}

/// Split of an arriving CoreText quad into crisp static slices and animated arriving slices.
#[derive(Clone, Debug)]
pub(super) struct TextQuadSplit {
    pub static_slices: Vec<LocalSlice>,
    pub arriving_slices: Vec<LocalSlice>,
}

/// Context passed into [`refine_text_diffs`] for unmatched departing and arriving shapes.
pub(super) struct TextDiffInput<'a> {
    pub prev_texts: &'a [TextQuadMeta],
    pub prev_origin: Pos2,
    pub prev_clip: Rect,
    pub curr_texts: &'a [TextQuadMeta],
    pub curr_origin: Pos2,
    pub curr_clip: Rect,
}

/// Result of character-level text refinement across unmatched departing and arriving shapes.
pub(super) struct TextDiffOutput {
    /// Departing shapes after replacing paired text quads with only their changed character slices.
    pub departing: Vec<ClippedShape>,
    /// Per-`ShapeKey` splits for arriving text quads that share static characters with `prev`.
    pub text_splits: FxHashMap<ShapeKey, Vec<TextQuadSplit>>,
    /// Number of arriving text quads whose visible content was 100% static (zero arriving slices).
    pub fully_static_curr: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct TextMeshKey {
    tex_id: egui::TextureId,
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
    uv_min_x: u32,
    uv_min_y: u32,
    uv_max_x: u32,
    uv_max_y: u32,
    tint: [u8; 4],
}

fn bits(v: f32) -> u32 {
    if v == 0.0 { 0 } else { v.to_bits() }
}

fn extract_quad_mesh(shape: &Shape) -> Option<(egui::TextureId, Rect, Rect, egui::Color32)> {
    let Shape::Mesh(m) = shape else {
        return None;
    };
    if m.vertices.len() != 4 || m.indices.len() != 6 {
        return None;
    }
    let tint = m.vertices[0].color;
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut uv_min_x = f32::INFINITY;
    let mut uv_min_y = f32::INFINITY;
    let mut uv_max_x = f32::NEG_INFINITY;
    let mut uv_max_y = f32::NEG_INFINITY;
    for v in &m.vertices {
        if v.color != tint {
            return None;
        }
        min_x = min_x.min(v.pos.x);
        min_y = min_y.min(v.pos.y);
        max_x = max_x.max(v.pos.x);
        max_y = max_y.max(v.pos.y);
        uv_min_x = uv_min_x.min(v.uv.x);
        uv_min_y = uv_min_y.min(v.uv.y);
        uv_max_x = uv_max_x.max(v.uv.x);
        uv_max_y = uv_max_y.max(v.uv.y);
    }
    let quad = Rect::from_min_max(pos2(min_x, min_y), pos2(max_x, max_y));
    let uv = Rect::from_min_max(pos2(uv_min_x, uv_min_y), pos2(uv_max_x, uv_max_y));
    Some((m.texture_id, quad, uv, tint))
}

fn make_mesh_key(
    tex_id: egui::TextureId,
    quad: Rect,
    uv: Rect,
    tint: egui::Color32,
) -> TextMeshKey {
    TextMeshKey {
        tex_id,
        min_x: bits(quad.min.x),
        min_y: bits(quad.min.y),
        max_x: bits(quad.max.x),
        max_y: bits(quad.max.y),
        uv_min_x: bits(uv.min.x),
        uv_min_y: bits(uv.min.y),
        uv_max_x: bits(uv.max.x),
        uv_max_y: bits(uv.max.y),
        tint: tint.to_array(),
    }
}

/// Slice one textured CoreText quad leaf by normalized [`LocalSlice`] UV/position ratios.
pub(super) fn slice_clipped_quad(leaf: &ClippedShape, slice: LocalSlice) -> Option<ClippedShape> {
    let (tex_id, quad, uv, tint) = extract_quad_mesh(&leaf.shape)?;
    let sub_rect = Rect::from_min_max(
        pos2(
            lerp(quad.left()..=quad.right(), slice.u0),
            lerp(quad.top()..=quad.bottom(), slice.v0),
        ),
        pos2(
            lerp(quad.left()..=quad.right(), slice.u1),
            lerp(quad.top()..=quad.bottom(), slice.v1),
        ),
    );
    if !sub_rect.is_positive() || !sub_rect.intersect(leaf.clip_rect).is_positive() {
        return None;
    }
    let sub_uv = Rect::from_min_max(
        pos2(
            lerp(uv.left()..=uv.right(), slice.u0),
            lerp(uv.top()..=uv.bottom(), slice.v0),
        ),
        pos2(
            lerp(uv.left()..=uv.right(), slice.u1),
            lerp(uv.top()..=uv.bottom(), slice.v1),
        ),
    );
    let mut mesh = Mesh::with_texture(tex_id);
    mesh.add_rect_with_uv(sub_rect, sub_uv, tint);
    Some(ClippedShape {
        clip_rect: leaf.clip_rect,
        shape: Shape::mesh(mesh),
    })
}

fn index_text_metas(metas: &[TextQuadMeta]) -> FxHashMap<TextMeshKey, Vec<usize>> {
    let mut map: FxHashMap<TextMeshKey, Vec<usize>> = FxHashMap::default();
    for (idx, meta) in metas.iter().enumerate() {
        let key = make_mesh_key(meta.tex_id, meta.quad, meta.uv, meta.tint);
        map.entry(key).or_default().push(idx);
    }
    map
}

fn take_meta_idx(shape: &Shape, index: &mut FxHashMap<TextMeshKey, Vec<usize>>) -> Option<usize> {
    let (tex_id, quad, uv, tint) = extract_quad_mesh(shape)?;
    let key = make_mesh_key(tex_id, quad, uv, tint);
    let list = index.get_mut(&key)?;
    if list.is_empty() {
        None
    } else {
        Some(list.remove(0))
    }
}

fn measure_meta(meta: &TextQuadMeta) -> Option<Vec<MeasuredLine>> {
    let (line_baseline_y, wrap) = match meta.layout {
        TextLayoutKind::Line {
            baseline_from_top_pt,
        } => (baseline_from_top_pt, None),
        TextLayoutKind::Wrap { max_width, align } => (0.0, Some((max_width, align))),
    };
    measure_char_lines(
        &meta.text,
        CharLinesSpec {
            style: meta.style,
            size: meta.size,
            system: meta.system,
            pad_pt: meta.pad_pt,
            quad_height: meta.quad.height(),
            line_baseline_y,
            wrap,
        },
    )
}

fn metas_compatible(
    prev: &TextQuadMeta,
    prev_origin: Pos2,
    curr: &TextQuadMeta,
    curr_origin: Pos2,
) -> Option<f32> {
    if prev.style != curr.style
        || (prev.size - curr.size).abs() > 0.05
        || prev.system != curr.system
        || prev.ink_color != curr.ink_color
    {
        return None;
    }
    let p_rel = prev.quad.translate(-prev_origin.to_vec2());
    let c_rel = curr.quad.translate(-curr_origin.to_vec2());
    if !p_rel.intersects(c_rel) {
        return None;
    }
    Some((p_rel.top() - c_rel.top()).abs())
}

fn full_line_slice(line: &MeasuredLine, quad: Rect, pad_pt: f32) -> Option<LocalSlice> {
    let first = line.chars.first()?;
    let last = line.chars.last()?;
    let w = quad.width();
    let h = quad.height();
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let x0 = (first.x0 - pad_pt).max(0.0);
    let x1 = (last.x1 + pad_pt).min(w);
    (x1 > x0 && line.y1 > line.y0).then(|| LocalSlice {
        u0: (x0 / w).clamp(0.0, 1.0),
        v0: (line.y0 / h).clamp(0.0, 1.0),
        u1: (x1 / w).clamp(0.0, 1.0),
        v1: (line.y1 / h).clamp(0.0, 1.0),
    })
}

fn runs_to_slices(
    boxes: &[CharBox],
    matched: &[bool],
    want_matched: bool,
    line: &MeasuredLine,
    quad: Rect,
    pad_pt: f32,
    out: &mut Vec<LocalSlice>,
) {
    let w = quad.width();
    let h = quad.height();
    if w <= 0.0 || h <= 0.0 || line.y1 <= line.y0 {
        return;
    }
    let v0 = (line.y0 / h).clamp(0.0, 1.0);
    let v1 = (line.y1 / h).clamp(0.0, 1.0);
    let mut i = 0;
    while i < boxes.len() {
        if matched[i] != want_matched {
            i += 1;
            continue;
        }
        let lo = i;
        while i + 1 < boxes.len() && matched[i + 1] == want_matched {
            i += 1;
        }
        let hi = i;
        let x0 = if lo == 0 {
            (boxes[0].x0 - pad_pt).max(0.0)
        } else {
            boxes[lo].x0
        };
        let x1 = if hi + 1 == boxes.len() {
            (boxes[hi].x1 + pad_pt).min(w)
        } else {
            boxes[hi].x1
        };
        if x1 > x0 {
            out.push(LocalSlice {
                u0: (x0 / w).clamp(0.0, 1.0),
                v0,
                u1: (x1 / w).clamp(0.0, 1.0),
                v1,
            });
        }
        i += 1;
    }
}

struct LineMatchCtx<'a> {
    p_meta: &'a TextQuadMeta,
    p_origin: Pos2,
    p_eff_clip: Rect,
    c_meta: &'a TextQuadMeta,
    c_origin: Pos2,
    c_eff_clip: Rect,
}

fn char_clip_matches(
    ctx: &LineMatchCtx<'_>,
    p_line: &MeasuredLine,
    pb: &CharBox,
    c_line: &MeasuredLine,
    cb: &CharBox,
) -> bool {
    let p_rect = Rect::from_min_max(
        pos2(
            ctx.p_meta.quad.left() + pb.x0,
            ctx.p_meta.quad.top() + p_line.y0,
        ),
        pos2(
            ctx.p_meta.quad.left() + pb.x1,
            ctx.p_meta.quad.top() + p_line.y1,
        ),
    );
    let c_rect = Rect::from_min_max(
        pos2(
            ctx.c_meta.quad.left() + cb.x0,
            ctx.c_meta.quad.top() + c_line.y0,
        ),
        pos2(
            ctx.c_meta.quad.left() + cb.x1,
            ctx.c_meta.quad.top() + c_line.y1,
        ),
    );
    let p_vis = p_rect
        .intersect(ctx.p_eff_clip)
        .translate(-ctx.p_origin.to_vec2());
    let c_vis = c_rect
        .intersect(ctx.c_eff_clip)
        .translate(-ctx.c_origin.to_vec2());
    if !p_vis.is_positive() || !c_vis.is_positive() {
        return false;
    }
    (p_vis.left() - c_vis.left()).abs() <= CHAR_POS_TOL
        && (p_vis.right() - c_vis.right()).abs() <= CHAR_POS_TOL
}

fn sweep_matched_char_pairs(
    ctx: &LineMatchCtx<'_>,
    p_line: &MeasuredLine,
    c_line: &MeasuredLine,
) -> Vec<(usize, usize)> {
    let p_boxes = &p_line.chars;
    let c_boxes = &c_line.chars;
    let p_rel_left = ctx.p_meta.quad.left() - ctx.p_origin.x;
    let c_rel_left = ctx.c_meta.quad.left() - ctx.c_origin.x;
    let mut pairs = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < p_boxes.len() && j < c_boxes.len() {
        let pb = &p_boxes[i];
        let cb = &c_boxes[j];
        let px0 = p_rel_left + pb.x0;
        let px1 = p_rel_left + pb.x1;
        let cx0 = c_rel_left + cb.x0;
        let cx1 = c_rel_left + cb.x1;
        if (px0 - cx0).abs() <= CHAR_POS_TOL
            && (px1 - cx1).abs() <= CHAR_POS_TOL
            && ctx.p_meta.text[pb.byte_start..pb.byte_end]
                == ctx.c_meta.text[cb.byte_start..cb.byte_end]
            && char_clip_matches(ctx, p_line, pb, c_line, cb)
        {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if (px0 - cx0).abs() <= CHAR_POS_TOL {
            if (px1 - cx1).abs() <= CHAR_POS_TOL {
                i += 1;
                j += 1;
            } else if px1 < cx1 {
                i += 1;
            } else {
                j += 1;
            }
        } else if px0 < cx0 {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

fn diff_matched_line(
    ctx: &LineMatchCtx<'_>,
    p_line: &MeasuredLine,
    c_line: &MeasuredLine,
    departing: &mut Vec<LocalSlice>,
    static_out: &mut Vec<LocalSlice>,
    arriving: &mut Vec<LocalSlice>,
) -> bool {
    let p_boxes = &p_line.chars;
    let c_boxes = &c_line.chars;
    let pairs = sweep_matched_char_pairs(ctx, p_line, c_line);

    let mut p_matched = vec![false; p_boxes.len()];
    let mut c_matched = vec![false; c_boxes.len()];
    let mut found_static = false;

    let mut k = 0;
    while k < pairs.len() {
        let start = k;
        while k + 1 < pairs.len()
            && pairs[k + 1].0 == pairs[k].0 + 1
            && pairs[k + 1].1 == pairs[k].1 + 1
        {
            k += 1;
        }
        let c_lo = pairs[start].1;
        let c_hi = pairs[k].1;
        let has_ink = ctx.c_meta.text[c_boxes[c_lo].byte_start..c_boxes[c_hi].byte_end]
            .chars()
            .any(|ch| !ch.is_whitespace());
        let run_rect = Rect::from_min_max(
            pos2(
                ctx.c_meta.quad.left() + c_boxes[c_lo].x0,
                ctx.c_meta.quad.top() + c_line.y0,
            ),
            pos2(
                ctx.c_meta.quad.left() + c_boxes[c_hi].x1,
                ctx.c_meta.quad.top() + c_line.y1,
            ),
        );
        if has_ink && run_rect.intersect(ctx.c_eff_clip).is_positive() {
            found_static = true;
            for &(pi, ci) in &pairs[start..=k] {
                p_matched[pi] = true;
                c_matched[ci] = true;
            }
        }
        k += 1;
    }

    runs_to_slices(
        p_boxes,
        &p_matched,
        false,
        p_line,
        ctx.p_meta.quad,
        ctx.p_meta.pad_pt,
        departing,
    );
    runs_to_slices(
        c_boxes,
        &c_matched,
        true,
        c_line,
        ctx.c_meta.quad,
        ctx.c_meta.pad_pt,
        static_out,
    );
    runs_to_slices(
        c_boxes,
        &c_matched,
        false,
        c_line,
        ctx.c_meta.quad,
        ctx.c_meta.pad_pt,
        arriving,
    );
    found_static
}

fn diff_text_pair(
    p_meta: &TextQuadMeta,
    p_lines: &[MeasuredLine],
    c_meta: &TextQuadMeta,
    c_lines: &[MeasuredLine],
    input: &TextDiffInput<'_>,
    clips: (Rect, Rect),
) -> Option<(Vec<LocalSlice>, TextQuadSplit)> {
    let p_rel_top = p_meta.quad.top() - input.prev_origin.y;
    let c_rel_top = c_meta.quad.top() - input.curr_origin.y;
    let ctx = LineMatchCtx {
        p_meta,
        p_origin: input.prev_origin,
        p_eff_clip: clips.0.intersect(input.prev_clip),
        c_meta,
        c_origin: input.curr_origin,
        c_eff_clip: clips.1.intersect(input.curr_clip),
    };

    let mut departing = Vec::new();
    let mut static_slices = Vec::new();
    let mut arriving_slices = Vec::new();
    let mut found_static = false;

    let (mut pi, mut ci) = (0usize, 0usize);
    while pi < p_lines.len() && ci < c_lines.len() {
        let p_base = p_rel_top + p_lines[pi].baseline_y;
        let c_base = c_rel_top + c_lines[ci].baseline_y;
        if (p_base - c_base).abs() <= BASELINE_TOL {
            found_static |= diff_matched_line(
                &ctx,
                &p_lines[pi],
                &c_lines[ci],
                &mut departing,
                &mut static_slices,
                &mut arriving_slices,
            );
            pi += 1;
            ci += 1;
        } else if p_base < c_base {
            if let Some(s) = full_line_slice(&p_lines[pi], p_meta.quad, p_meta.pad_pt) {
                departing.push(s);
            }
            pi += 1;
        } else {
            if let Some(s) = full_line_slice(&c_lines[ci], c_meta.quad, c_meta.pad_pt) {
                arriving_slices.push(s);
            }
            ci += 1;
        }
    }
    for line in &p_lines[pi..] {
        if let Some(s) = full_line_slice(line, p_meta.quad, p_meta.pad_pt) {
            departing.push(s);
        }
    }
    for line in &c_lines[ci..] {
        if let Some(s) = full_line_slice(line, c_meta.quad, c_meta.pad_pt) {
            arriving_slices.push(s);
        }
    }

    found_static.then_some((
        departing,
        TextQuadSplit {
            static_slices,
            arriving_slices,
        },
    ))
}

/// Refine unmatched departing and arriving text quads down to character granularity so unchanged
/// characters at unchanged screen coordinates stay crisp while only differing spans blur-fade.
pub(super) fn refine_text_diffs(
    unmatched_prev: Vec<ClippedShape>,
    unmatched_curr: &[(ClippedShape, ShapeKey)],
    input: &TextDiffInput<'_>,
) -> TextDiffOutput {
    if input.prev_texts.is_empty()
        || input.curr_texts.is_empty()
        || unmatched_prev.is_empty()
        || unmatched_curr.is_empty()
    {
        return TextDiffOutput {
            departing: unmatched_prev,
            text_splits: FxHashMap::default(),
            fully_static_curr: 0,
        };
    }

    let mut prev_idx_map = index_text_metas(input.prev_texts);
    let mut curr_idx_map = index_text_metas(input.curr_texts);

    let curr_meta_ids: Vec<Option<usize>> = unmatched_curr
        .iter()
        .map(|(leaf, _)| take_meta_idx(&leaf.shape, &mut curr_idx_map))
        .collect();
    let mut curr_used = vec![false; unmatched_curr.len()];
    let mut curr_measured: Vec<Option<Option<Vec<MeasuredLine>>>> =
        vec![None; unmatched_curr.len()];

    let mut departing = Vec::with_capacity(unmatched_prev.len());
    let mut text_splits: FxHashMap<ShapeKey, Vec<TextQuadSplit>> = FxHashMap::default();
    let mut fully_static_curr = 0usize;

    for p_leaf in unmatched_prev {
        let Some(p_meta_idx) = take_meta_idx(&p_leaf.shape, &mut prev_idx_map) else {
            departing.push(p_leaf);
            continue;
        };
        let p_meta = &input.prev_texts[p_meta_idx];
        let mut candidates: Vec<(usize, f32)> = unmatched_curr
            .iter()
            .enumerate()
            .filter_map(|(ci, _)| {
                if curr_used[ci] {
                    return None;
                }
                let c_meta = &input.curr_texts[curr_meta_ids[ci]?];
                let score = metas_compatible(p_meta, input.prev_origin, c_meta, input.curr_origin)?;
                Some((ci, score))
            })
            .collect();
        candidates.sort_by(|a, b| a.1.total_cmp(&b.1));

        let mut matched_pair = None;
        if !candidates.is_empty()
            && let Some(p_lines) = measure_meta(p_meta)
        {
            for (ci, _) in candidates {
                let c_meta = &input.curr_texts[curr_meta_ids[ci].expect("checked")];
                let c_lines_opt = curr_measured[ci].get_or_insert_with(|| measure_meta(c_meta));
                let Some(c_lines) = c_lines_opt.as_deref() else {
                    continue;
                };
                let c_leaf = &unmatched_curr[ci].0;
                if let Some(res) = diff_text_pair(
                    p_meta,
                    &p_lines,
                    c_meta,
                    c_lines,
                    input,
                    (p_leaf.clip_rect, c_leaf.clip_rect),
                ) {
                    matched_pair = Some((ci, res));
                    break;
                }
            }
        }

        if let Some((ci, (dep_slices, split))) = matched_pair {
            curr_used[ci] = true;
            for slice in dep_slices {
                if let Some(sub) = slice_clipped_quad(&p_leaf, slice) {
                    departing.push(sub);
                }
            }
            if split.arriving_slices.is_empty() {
                fully_static_curr += 1;
            }
            let curr_key = unmatched_curr[ci].1;
            text_splits.entry(curr_key).or_default().push(split);
        } else {
            departing.push(p_leaf);
        }
    }

    TextDiffOutput {
        departing,
        text_splits,
        fully_static_curr,
    }
}
