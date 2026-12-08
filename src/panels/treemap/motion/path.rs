//! Travel rules for surviving cells in a reflow: a cell may only glide straight along one
//! axis (or resize in place) and never through a sibling. Anything else — a squarified strip
//! flipping orientation, a diagonal hop, overtaking a neighbour — would fold whole regions
//! across each other, so those cells fade out where they were and fade in where they land.
use egui::Rect;

/// Orthogonal strip buckets used to prune non-overlapping rows/columns in O(1) during dense
/// 8,192-block reflows so sliding a whole subtree stays sub-millisecond instead of O(N^2).
const STRIP_BINS: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    X,
    Y,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Path {
    Stay,
    Slide(Axis),
    Jump,
}

/// One axis counts as "still" when an edge holds (anchored grow/shrink) or one interval
/// contains the other.
fn still(a0: f32, a1: f32, b0: f32, b1: f32) -> bool {
    let tol = (0.15 * (a1 - a0).min(b1 - b0)).max(2.);
    (a0 - b0).abs() <= tol
        || (a1 - b1).abs() <= tol
        || (b0 <= a0 + tol && b1 >= a1 - tol)
        || (a0 <= b0 + tol && a1 >= b1 - tol)
}

fn path(from: Rect, to: Rect) -> Path {
    let x = still(from.min.x, from.max.x, to.min.x, to.max.x);
    let y = still(from.min.y, from.max.y, to.min.y, to.max.y);
    match (x, y) {
        (true, true) => Path::Stay,
        (false, true) => Path::Slide(Axis::X),
        (true, false) => Path::Slide(Axis::Y),
        (false, false) => Path::Jump,
    }
}

fn centre(r: Rect, axis: Axis) -> f32 {
    match axis {
        Axis::X => r.center().x,
        Axis::Y => r.center().y,
    }
}

fn ortho_span(r: Rect, axis: Axis) -> (f32, f32) {
    match axis {
        Axis::X => (r.min.y, r.max.y),
        Axis::Y => (r.min.x, r.max.x),
    }
}

/// Overlap of the two rects across `axis` (their shared lane).
fn lane_overlap(a: Rect, b: Rect, axis: Axis) -> f32 {
    let (a0, a1) = ortho_span(a, axis);
    let (b0, b1) = ortho_span(b, axis);
    a1.min(b1) - a0.max(b0)
}

struct StripGrid {
    origin: f32,
    inv_bin: f32,
    /// Per-orthogonal-strip `(centre, move_index)` sorted by centre for `from` and `to`.
    from: Vec<Vec<(f32, usize)>>,
    to: Vec<Vec<(f32, usize)>>,
}

impl StripGrid {
    fn new(moves: &[(usize, Rect, Rect)], paths: &[Path], axis: Axis) -> Self {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for (j, &(_, from, _)) in moves.iter().enumerate() {
            if paths[j] == Path::Jump {
                continue;
            }
            let (s0, s1) = ortho_span(from, axis);
            lo = lo.min(s0);
            hi = hi.max(s1);
        }
        let span = (hi - lo).max(1.);
        let origin = if lo.is_finite() { lo } else { 0. };
        let inv_bin = STRIP_BINS as f32 / span;
        let mut from = vec![Vec::new(); STRIP_BINS];
        let mut to = vec![Vec::new(); STRIP_BINS];
        for (j, &(_, f_rect, t_rect)) in moves.iter().enumerate() {
            if paths[j] == Path::Jump {
                continue;
            }
            let (b0, b1) = bin_range(ortho_span(f_rect, axis), origin, inv_bin);
            let fc = centre(f_rect, axis);
            let tc = centre(t_rect, axis);
            for b in b0..=b1 {
                from[b].push((fc, j));
                to[b].push((tc, j));
            }
        }
        for bin in &mut from {
            bin.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        }
        for bin in &mut to {
            bin.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        }
        Self {
            origin,
            inv_bin,
            from,
            to,
        }
    }

    fn any_overtake(
        &self,
        moves: &[(usize, Rect, Rect)],
        j: usize,
        from_rect: Rect,
        to_rect: Rect,
        axis: Axis,
    ) -> bool {
        let (a, b) = (centre(from_rect, axis), centre(to_rect, axis));
        let (lo, hi) = (a.min(b), a.max(b));
        let (b0, b1) = bin_range(ortho_span(from_rect, axis), self.origin, self.inv_bin);
        let check = |slice: &[(f32, usize)]| {
            let start = slice.partition_point(|e| e.0 < lo);
            let end = slice.partition_point(|e| e.0 <= hi);
            slice[start..end].iter().any(|&(_, k)| {
                if k == j {
                    return false;
                }
                let (_, other_from, other_to) = moves[k];
                lane_overlap(from_rect, other_from, axis) > 1.
                    && (a < centre(other_from, axis)) != (b < centre(other_to, axis))
            })
        };
        (b0..=b1).any(|bin| check(&self.from[bin]) || check(&self.to[bin]))
    }
}

fn bin_range((s0, s1): (f32, f32), origin: f32, inv_bin: f32) -> (usize, usize) {
    let last = (STRIP_BINS - 1) as f32;
    let b0 = ((s0 - origin) * inv_bin).floor().clamp(0., last) as usize;
    let b1 = ((s1 - origin) * inv_bin).floor().clamp(0., last) as usize;
    (b0.min(b1), b0.max(b1))
}

/// Live indices of cells that must relocate (fade out + fade in) instead of gliding.
pub(super) fn relocations(moves: &[(usize, Rect, Rect)]) -> Vec<usize> {
    let paths: Vec<Path> = moves.iter().map(|&(_, from, to)| path(from, to)).collect();
    let need_x = paths.contains(&Path::Slide(Axis::X));
    let need_y = paths.contains(&Path::Slide(Axis::Y));
    let grid_x = need_x.then(|| StripGrid::new(moves, &paths, Axis::X));
    let grid_y = need_y.then(|| StripGrid::new(moves, &paths, Axis::Y));
    let mut out = Vec::new();
    for (j, &(live, from, to)) in moves.iter().enumerate() {
        let axis = match paths[j] {
            Path::Stay => continue,
            Path::Jump => {
                out.push(live);
                continue;
            }
            Path::Slide(axis) => axis,
        };
        let grid = if axis == Axis::X {
            grid_x.as_ref().expect("grid_x built")
        } else {
            grid_y.as_ref().expect("grid_y built")
        };
        if grid.any_overtake(moves, j, from, to, axis) {
            out.push(live);
        }
    }
    out
}
