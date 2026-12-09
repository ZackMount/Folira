use crate::{browser::Selection, map::Block};
use egui::{Pos2, Rect, Vec2, pos2, vec2};
use fs_index::{EntryId, GlobalEntryId as Key, VolumeId, VolumeIndex as Index};
use std::collections::HashMap;

/// Quarter-pixel integer quantization snaps shared treemap split edges (which can differ by
/// floating-point rounding) without distorting even minimum `2x2 pt` blocks.
const QUANT_SCALE: f32 = 4.0;
/// Strictly below `map::MIN` (`2.0 pt`) so snapping across empty directory gutters (`0.5..1.0 pt`
/// per level) or sub-2pt undrawn slivers can never swallow any unselected visible block.
const GUTTER_SNAP_MAX: f32 = 1.9;

type GridPt = (i32, i32);

#[derive(Clone, Copy)]
struct QRect {
    x0: i32,
    x1: i32,
    y0: i32,
    y1: i32,
}

fn quantize(v: f32) -> i32 {
    (v * QUANT_SCALE).round() as i32
}

/// Collect treemap rectangles matching `pred`, snapping outer edges flush across empty parent
/// folder gutters (`<= 1.9 pt`) so adjacent matching folders merge seamlessly without swallowing
/// any non-matching sibling blocks.
fn matching_block_rects(
    blocks: &[Block],
    index: &Index,
    mut pred: impl FnMut(&Block) -> bool,
) -> Vec<Rect> {
    let mut expanded_dirs = HashMap::new();
    let mut aggregate_dirs = std::collections::HashSet::new();
    for b in blocks {
        if b.aggregate && !b.expanded {
            aggregate_dirs.insert(b.id);
        } else if !b.aggregate && index.is_dir(b.id) && b.expanded {
            expanded_dirs.insert(b.id, b.rect);
        }
    }
    let mut out = Vec::new();
    for b in blocks {
        if b.aggregate && b.expanded {
            continue;
        }
        if !pred(b) {
            continue;
        }
        // An aggregate tail block carries its parent directory's EntryId; skip the enclosing
        // expanded container rect when an aggregate block for the same dir exists so matching
        // a small tail never swallows non-matching sibling files in that folder.
        if !b.aggregate && index.is_dir(b.id) && b.expanded && aggregate_dirs.contains(&b.id) {
            continue;
        }
        let mut r = b.rect;
        let mut cur = if b.aggregate {
            b.id
        } else {
            index.parent(b.id)
        };
        while let Some(&dir_r) = expanded_dirs.get(&cur) {
            if (r.min.x - dir_r.min.x).abs() <= GUTTER_SNAP_MAX {
                r.min.x = dir_r.min.x;
            }
            if (dir_r.max.x - r.max.x).abs() <= GUTTER_SNAP_MAX {
                r.max.x = dir_r.max.x;
            }
            if (r.min.y - dir_r.min.y).abs() <= GUTTER_SNAP_MAX {
                r.min.y = dir_r.min.y;
            }
            if (dir_r.max.y - r.max.y).abs() <= GUTTER_SNAP_MAX {
                r.max.y = dir_r.max.y;
            }
            let parent = index.parent(cur);
            if parent == EntryId::NONE || parent == cur {
                break;
            }
            cur = parent;
        }
        if r.width() > 0. && r.height() > 0. {
            out.push(r);
        }
    }
    out
}

/// Collect selected treemap rectangles, snapping outer edges flush across empty parent folder
/// gutters (`<= 1.9 pt`) so adjacent selected folders merge seamlessly without swallowing any
/// unselected sibling blocks.
pub(super) fn selected_block_rects(
    blocks: &[Block],
    index: &Index,
    volume: VolumeId,
    selected: &Selection,
) -> Vec<Rect> {
    matching_block_rects(blocks, index, |b| {
        selected.contains(Key {
            volume,
            entry: b.id,
        })
    })
}

/// Collect treemap rectangles for entries inside macOS Trash using the exact same gutter-snapping
/// rules as multi-selection so adjacent trashed blocks fuse into one continuous red border.
pub(super) fn trash_block_rects(blocks: &[Block], index: &Index) -> Vec<Rect> {
    matching_block_rects(blocks, index, |b| crate::browser::is_in_trash(index, b.id))
}

/// Compute exact closed orthogonal boundary contours for the union of `rects` (in local treemap
/// coordinates), then translate into screen space and adapt corners that touch `bounds`'s bottom
/// rounded arcs. Adjacent/touching blocks fuse into a single outer loop; disconnected regions stay
/// separate loops.
pub(super) fn union_contours(
    rects: &[Rect],
    origin: Vec2,
    bounds: Rect,
    bottom_radius: f32,
) -> Vec<Vec<Pos2>> {
    let qrects: Vec<QRect> = rects
        .iter()
        .filter_map(|r| {
            let x0 = quantize(r.min.x);
            let x1 = quantize(r.max.x);
            let y0 = quantize(r.min.y);
            let y1 = quantize(r.max.y);
            (x0 < x1 && y0 < y1).then_some(QRect { x0, x1, y0, y1 })
        })
        .collect();
    if qrects.is_empty() {
        return Vec::new();
    }
    let mut edges = Vec::new();
    extract_vertical_edges(&qrects, &mut edges);
    extract_horizontal_edges(&qrects, &mut edges);
    let loops = chain_loops(&edges);

    let safe = bounds.shrink(1.5);
    let clamp_bounds = if safe.is_positive() { safe } else { bounds };
    let corner_r = bottom_radius.clamp(0., bounds.width().min(bounds.height()) * 0.5);

    loops
        .into_iter()
        .filter_map(|ring| {
            let pts: Vec<Pos2> = ring
                .into_iter()
                .map(|(qx, qy)| {
                    let pt = origin + vec2(qx as f32 / QUANT_SCALE, qy as f32 / QUANT_SCALE);
                    pos2(
                        pt.x.clamp(clamp_bounds.left(), clamp_bounds.right()),
                        pt.y.clamp(clamp_bounds.top(), clamp_bounds.bottom()),
                    )
                })
                .collect();
            let adapted = if corner_r > 0.5 {
                round_bottom_corners(&pts, bounds, (corner_r - 1.5).max(0.))
            } else {
                pts
            };
            (adapted.len() >= 3).then_some(adapted)
        })
        .collect()
}

fn emit_runs(
    touched: &[usize],
    prev_on: &[bool],
    cover: &[i32],
    coords: &[i32],
    fixed: i32,
    vertical: bool,
    out: &mut Vec<(GridPt, GridPt)>,
) {
    let mut i = 0;
    while i < touched.len() {
        let k = touched[i];
        let entering = !prev_on[k] && cover[k] > 0;
        let leaving = prev_on[k] && cover[k] == 0;
        if !entering && !leaving {
            i += 1;
            continue;
        }
        let mut end = k + 1;
        while i + 1 < touched.len() && touched[i + 1] == end {
            let nk = touched[i + 1];
            let same = if entering {
                !prev_on[nk] && cover[nk] > 0
            } else {
                prev_on[nk] && cover[nk] == 0
            };
            if !same {
                break;
            }
            end += 1;
            i += 1;
        }
        let a = coords[k];
        let b = coords[end];
        if vertical {
            // Left boundary (entering): interior is to the RIGHT -> direct UP (b -> a).
            // Right boundary (leaving): interior is to the LEFT -> direct DOWN (a -> b).
            if entering {
                out.push(((fixed, b), (fixed, a)));
            } else {
                out.push(((fixed, a), (fixed, b)));
            }
        } else {
            // Top boundary (entering): interior is BELOW -> direct RIGHT (a -> b).
            // Bottom boundary (leaving): interior is ABOVE -> direct LEFT (b -> a).
            if entering {
                out.push(((a, fixed), (b, fixed)));
            } else {
                out.push(((b, fixed), (a, fixed)));
            }
        }
        i += 1;
    }
}

fn sweep_axis(
    coords: &[i32],
    mut events: Vec<(i32, i32, usize, usize)>,
    vertical: bool,
    out: &mut Vec<(GridPt, GridPt)>,
) {
    if coords.len() < 2 || events.is_empty() {
        return;
    }
    events.sort_unstable_by_key(|e| e.0);
    let slots = coords.len() - 1;
    let mut cover = vec![0_i32; slots];
    let mut prev_on = vec![false; slots];
    let mut seen = vec![0_u32; slots];
    let mut stamp = 0_u32;
    let mut touched = Vec::new();

    let mut idx = 0;
    while idx < events.len() {
        let fixed = events[idx].0;
        stamp = stamp.wrapping_add(1);
        touched.clear();
        while idx < events.len() && events[idx].0 == fixed {
            let (_, delta, lo, hi) = events[idx];
            for k in lo..hi {
                if seen[k] != stamp {
                    seen[k] = stamp;
                    prev_on[k] = cover[k] > 0;
                    touched.push(k);
                }
                cover[k] += delta;
            }
            idx += 1;
        }
        touched.sort_unstable();
        emit_runs(&touched, &prev_on, &cover, coords, fixed, vertical, out);
    }
}

fn extract_vertical_edges(rects: &[QRect], out: &mut Vec<(GridPt, GridPt)>) {
    let mut ys = Vec::with_capacity(rects.len() * 2);
    for r in rects {
        ys.push(r.y0);
        ys.push(r.y1);
    }
    ys.sort_unstable();
    ys.dedup();
    let mut events = Vec::with_capacity(rects.len() * 2);
    for r in rects {
        let lo = ys.binary_search(&r.y0).expect("y0 compressed");
        let hi = ys.binary_search(&r.y1).expect("y1 compressed");
        events.push((r.x0, 1, lo, hi));
        events.push((r.x1, -1, lo, hi));
    }
    sweep_axis(&ys, events, true, out);
}

fn extract_horizontal_edges(rects: &[QRect], out: &mut Vec<(GridPt, GridPt)>) {
    let mut xs = Vec::with_capacity(rects.len() * 2);
    for r in rects {
        xs.push(r.x0);
        xs.push(r.x1);
    }
    xs.sort_unstable();
    xs.dedup();
    let mut events = Vec::with_capacity(rects.len() * 2);
    for r in rects {
        let lo = xs.binary_search(&r.x0).expect("x0 compressed");
        let hi = xs.binary_search(&r.x1).expect("x1 compressed");
        events.push((r.y0, 1, lo, hi));
        events.push((r.y1, -1, lo, hi));
    }
    sweep_axis(&xs, events, false, out);
}

fn choose_next_edge(
    candidates: &[usize],
    edges: &[(GridPt, GridPt)],
    used: &[bool],
    in_dir: (i64, i64),
) -> Option<usize> {
    let mut fallback = None;
    for &ei in candidates {
        if used[ei] {
            continue;
        }
        let (a, b) = edges[ei];
        let out_dir = (i64::from(b.0 - a.0), i64::from(b.1 - a.1));
        // Screen space (+X right, +Y down): positive cross product turns right (CW),
        // keeping diagonal checkerboard pinch vertices cleanly separated into simple loops.
        if in_dir.0 * out_dir.1 - in_dir.1 * out_dir.0 > 0 {
            return Some(ei);
        }
        fallback = Some(ei);
    }
    fallback
}

fn chain_loops(edges: &[(GridPt, GridPt)]) -> Vec<Vec<GridPt>> {
    let mut outgoing: HashMap<GridPt, Vec<usize>> = HashMap::with_capacity(edges.len());
    for (idx, &(start, _)) in edges.iter().enumerate() {
        outgoing.entry(start).or_default().push(idx);
    }
    let mut used = vec![false; edges.len()];
    let mut loops = Vec::new();
    for start_edge in 0..edges.len() {
        if used[start_edge] {
            continue;
        }
        let mut ring = Vec::new();
        let mut cur_edge = start_edge;
        let origin = edges[start_edge].0;
        loop {
            used[cur_edge] = true;
            let (a, b) = edges[cur_edge];
            ring.push(a);
            if b == origin {
                break;
            }
            let in_dir = (i64::from(b.0 - a.0), i64::from(b.1 - a.1));
            let Some(cands) = outgoing.get(&b) else {
                break;
            };
            let Some(next) = choose_next_edge(cands, edges, &used, in_dir) else {
                break;
            };
            cur_edge = next;
        }
        if ring.len() >= 4 {
            loops.push(ring);
        }
    }
    loops
}

/// Clip a closed contour concentrically against `bounds`'s bottom-left and bottom-right rounded
/// arcs so merged selection outlines match the rounded treemap frame even for small corner blocks.
fn clip_poly_half_plane(poly: &[Pos2], p0: Pos2, normal: Vec2) -> Vec<Pos2> {
    if poly.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(poly.len() + 1);
    let mut prev = poly[poly.len() - 1];
    let mut prev_d = (prev - p0).dot(normal);
    for &curr in poly {
        let curr_d = (curr - p0).dot(normal);
        if curr_d >= 0. {
            if prev_d < 0. {
                let t = prev_d / (prev_d - curr_d);
                out.push(prev + (curr - prev) * t);
            }
            out.push(curr);
        } else if prev_d >= 0. {
            let t = prev_d / (prev_d - curr_d);
            out.push(prev + (curr - prev) * t);
        }
        prev = curr;
        prev_d = curr_d;
    }
    out
}

fn clip_poly_corner_arc(
    mut poly: Vec<Pos2>,
    center: Pos2,
    radius: f32,
    start_angle: f32,
) -> Vec<Pos2> {
    const STEPS: usize = 12;
    for step in 0..STEPS {
        let a0 = start_angle + step as f32 / STEPS as f32 * std::f32::consts::FRAC_PI_2;
        let a1 = start_angle + (step + 1) as f32 / STEPS as f32 * std::f32::consts::FRAC_PI_2;
        let p0 = center + vec2(a0.cos(), a0.sin()) * radius;
        let mid = f32::midpoint(a0, a1);
        let inward = vec2(-mid.cos(), -mid.sin());
        poly = clip_poly_half_plane(&poly, p0, inward);
        if poly.len() < 3 {
            break;
        }
    }
    poly
}

fn round_bottom_corners(pts: &[Pos2], bounds: Rect, r: f32) -> Vec<Pos2> {
    if r <= 0.5 || pts.len() < 3 {
        return pts.to_vec();
    }
    let outer_r = r + 1.5;
    let left_arc_center = bounds.left_bottom() + vec2(outer_r, -outer_r);
    let right_arc_center = bounds.right_bottom() + vec2(-outer_r, -outer_r);
    let touches_left_arc = pts
        .iter()
        .any(|p| p.x < left_arc_center.x && p.y > left_arc_center.y);
    let touches_right_arc = pts
        .iter()
        .any(|p| p.x > right_arc_center.x && p.y > right_arc_center.y);
    if !touches_left_arc && !touches_right_arc {
        return pts.to_vec();
    }
    let mut poly = pts.to_vec();
    if touches_left_arc {
        poly = clip_poly_corner_arc(poly, left_arc_center, r, std::f32::consts::FRAC_PI_2);
    }
    if touches_right_arc && poly.len() >= 3 {
        poly = clip_poly_corner_arc(poly, right_arc_center, r, 0.0);
    }
    poly
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::Metric;
    use fs_index::{EntryFlags as F, Metadata, Volume};
    use std::path::PathBuf;

    #[test]
    fn adjacent_blocks_merge_into_single_closed_loop_while_disjoint_stay_separate() {
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(400., 300.));
        // 3x2 grid of touching 20x20 blocks + 1 disconnected block on the right
        let mut rects = Vec::new();
        for row in 0..2 {
            for col in 0..3 {
                rects.push(Rect::from_min_size(
                    pos2(10. + col as f32 * 20., 10. + row as f32 * 20.),
                    vec2(20., 20.),
                ));
            }
        }
        rects.push(Rect::from_min_size(pos2(200., 50.), vec2(30., 30.)));

        let loops = union_contours(&rects, Vec2::ZERO, bounds, 0.);
        assert_eq!(loops.len(), 2, "expected 2 disconnected loops: {loops:?}");
        // Both loops should be pure 4-vertex rectangles (no internal grid edges).
        assert!(
            loops.iter().all(|l| l.len() == 4),
            "expected clean 4-vertex outer rectangles, got {loops:?}"
        );
    }

    #[test]
    fn tiny_2px_blocks_and_l_shapes_produce_exact_outer_contour() {
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(400., 300.));
        // Dense 10x10 patch of tiny 2.5x2.5 px blocks + protruding L-wing
        let mut rects = Vec::new();
        for r in 0..10 {
            for c in 0..10 {
                rects.push(Rect::from_min_size(
                    pos2(20. + c as f32 * 2.5, 20. + r as f32 * 2.5),
                    vec2(2.5, 2.5),
                ));
            }
        }
        rects.push(Rect::from_min_size(pos2(45., 20.), vec2(15., 10.)));

        let loops = union_contours(&rects, Vec2::ZERO, bounds, 0.);
        assert_eq!(
            loops.len(),
            1,
            "L-shape should merge into 1 loop: {loops:?}"
        );
        assert_eq!(
            loops[0].len(),
            6,
            "L-shape orthogonal boundary must have 6 corners, got {:?}",
            loops[0]
        );
    }

    #[test]
    fn checkerboard_pinch_splits_into_two_simple_non_crossing_loops() {
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(200., 200.));
        let rects = [
            Rect::from_min_size(pos2(10., 10.), vec2(20., 20.)),
            Rect::from_min_size(pos2(30., 30.), vec2(20., 20.)),
        ];
        let loops = union_contours(&rects, Vec2::ZERO, bounds, 0.);
        assert_eq!(
            loops.len(),
            2,
            "expected 2 loops at pinch vertex: {loops:?}"
        );
        assert!(loops.iter().all(|l| l.len() == 4));
    }

    #[test]
    fn adjacent_selected_folders_bridge_internal_gutter_into_single_contour() {
        let vol = Volume {
            id: VolumeId(1),
            mount: PathBuf::from("/"),
            name: "Disk".into(),
            uuid: "u".into(),
        };
        let d = |inode| Metadata {
            inode,
            logical: 0,
            allocated: 0,
            modified: 1,
            created: 1,
            flags: F::IS_DIR,
        };
        let f = |inode, size| Metadata {
            inode,
            logical: size,
            allocated: size,
            modified: 1,
            created: 1,
            flags: F::empty(),
        };
        let mut index = Index::new(vol, d(1)).unwrap();
        let a = index.insert(EntryId::ROOT, b"a", d(2)).unwrap();
        let b = index.insert(EntryId::ROOT, b"b", d(3)).unwrap();
        let fa = index.insert(a, b"fa.bin", f(10, 4096)).unwrap();
        let fb = index.insert(b, b"fb.bin", f(11, 4096)).unwrap();

        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(200., 100.));
        let mut order = crate::disk::Ordering::default();
        let blocks =
            crate::map::layout(&index, EntryId::ROOT, Metric::Allocated, bounds, &mut order);
        let mut sel = Selection::default();
        sel.select_many_for_test(
            &[
                Key {
                    volume: VolumeId(1),
                    entry: fa,
                },
                Key {
                    volume: VolumeId(1),
                    entry: fb,
                },
            ],
            &index,
        );
        let rects = selected_block_rects(&blocks, &index, VolumeId(1), &sel);
        let loops = union_contours(&rects, Vec2::ZERO, bounds, 0.);
        assert_eq!(
            loops.len(),
            1,
            "adjacent folders across 2px gutter should merge into one contour: {loops:?}"
        );
    }

    #[test]
    fn small_corner_block_respects_concentric_bottom_arc_without_overshooting() {
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(200., 100.));
        let small_corner = Rect::from_min_size(pos2(0., 92.), vec2(10., 8.));
        let loops = union_contours(&[small_corner], Vec2::ZERO, bounds, 16.);
        assert_eq!(loops.len(), 1);
        for p in &loops[0] {
            assert!(
                p.x <= 10.1 && p.y >= 91.9,
                "clipped corner vertex poked outside block bounds: {p:?}"
            );
        }
    }

    #[test]
    fn adjacent_trashed_blocks_merge_into_one_contour_excluding_normal_siblings() {
        let vol = Volume {
            id: VolumeId(1),
            mount: PathBuf::from("/"),
            name: "HD".into(),
            uuid: "u".into(),
        };
        let d = |inode| Metadata {
            inode,
            logical: 0,
            allocated: 0,
            modified: 1,
            created: 1,
            flags: F::IS_DIR,
        };
        let f = |inode, size| Metadata {
            inode,
            logical: size,
            allocated: size,
            modified: 1,
            created: 1,
            flags: F::empty(),
        };
        let mut index = Index::new(vol, d(1)).unwrap();
        let users = index.insert(EntryId::ROOT, b"Users", d(2)).unwrap();
        let zack = index.insert(users, b"zack", d(3)).unwrap();
        let trash = index.insert(zack, b".Trash", d(4)).unwrap();
        let sub_a = index.insert(trash, b"folder_a", d(5)).unwrap();
        let sub_b = index.insert(trash, b"folder_b", d(6)).unwrap();
        let _ = index.insert(sub_a, b"old1.bin", f(10, 8192)).unwrap();
        let _ = index.insert(sub_b, b"old2.bin", f(11, 8192)).unwrap();
        let docs = index.insert(zack, b"Documents", d(7)).unwrap();
        let _ = index.insert(docs, b"keep.bin", f(12, 16384)).unwrap();

        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(200., 100.));
        let mut order = crate::disk::Ordering::default();
        let blocks = crate::map::layout(&index, zack, Metric::Allocated, bounds, &mut order);
        let rects = trash_block_rects(&blocks, &index);
        assert!(!rects.is_empty(), "expected trashed blocks in layout");
        let loops = union_contours(&rects, Vec2::ZERO, bounds, 0.);
        assert_eq!(
            loops.len(),
            1,
            "adjacent trashed folders/files must fuse into one merged red contour: {loops:?}"
        );
        // Must cover only half the canvas (~Trash share), never swallowing Documents.
        let max_x = loops[0].iter().map(|p| p.x).fold(0.0_f32, f32::max);
        let min_x = loops[0].iter().map(|p| p.x).fold(200.0_f32, f32::min);
        assert!(
            (max_x - min_x) < 120.0,
            "merged trash contour should not swallow non-trash Documents block: span={}",
            max_x - min_x
        );
    }
}
