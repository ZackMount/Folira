//! Travel rules for surviving cells in a reflow: a cell may only glide straight along one
//! axis (or resize in place) and never through a sibling. Anything else — a squarified strip
//! flipping orientation, a diagonal hop, overtaking a neighbour — would fold whole regions
//! across each other, so those cells fade out where they were and fade in where they land.
use egui::Rect;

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

/// Overlap of the two rects across `axis` (their shared lane).
fn lane_overlap(a: Rect, b: Rect, axis: Axis) -> f32 {
    match axis {
        Axis::X => a.max.y.min(b.max.y) - a.min.y.max(b.min.y),
        Axis::Y => a.max.x.min(b.max.x) - a.min.x.max(b.min.x),
    }
}

struct Lanes {
    /// `(centre, move index)` sorted by centre, for `from` and `to` rects.
    from: Vec<(f32, usize)>,
    to: Vec<(f32, usize)>,
}

impl Lanes {
    fn new(moves: &[(usize, Rect, Rect)], axis: Axis) -> Self {
        let sorted = |pick: fn(&(usize, Rect, Rect)) -> Rect| {
            let mut v: Vec<_> = moves
                .iter()
                .enumerate()
                .map(|(j, m)| (centre(pick(m), axis), j))
                .collect();
            v.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            v
        };
        Self {
            from: sorted(|m| m.1),
            to: sorted(|m| m.2),
        }
    }

    fn within(&self, lo: f32, hi: f32) -> impl Iterator<Item = usize> + '_ {
        fn range(v: &[(f32, usize)], lo: f32, hi: f32) -> impl Iterator<Item = usize> + '_ {
            let a = v.partition_point(|e| e.0 < lo);
            let b = v.partition_point(|e| e.0 <= hi);
            v[a..b].iter().map(|e| e.1)
        }
        range(&self.from, lo, hi).chain(range(&self.to, lo, hi))
    }
}

/// Live indices of cells that must relocate (fade out + fade in) instead of gliding.
pub(super) fn relocations(moves: &[(usize, Rect, Rect)]) -> Vec<usize> {
    let lanes_x = Lanes::new(moves, Axis::X);
    let lanes_y = Lanes::new(moves, Axis::Y);
    let paths: Vec<Path> = moves.iter().map(|&(_, from, to)| path(from, to)).collect();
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
        let lanes = if axis == Axis::X { &lanes_x } else { &lanes_y };
        let (a, b) = (centre(from, axis), centre(to, axis));
        let overtakes = lanes.within(a.min(b), a.max(b)).any(|k| {
            let (_, other_from, other_to) = moves[k];
            // Cells already fading out of the way are no obstacle.
            k != j
                && paths[k] != Path::Jump
                && lane_overlap(from, other_from, axis) > 1.
                && (a < centre(other_from, axis)) != (b < centre(other_to, axis))
        });
        if overtakes {
            out.push(live);
        }
    }
    out
}
