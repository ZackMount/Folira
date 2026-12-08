use super::{BlockKey, DepartingLabel, zoom::View};
use egui::{Color32, Rect, Vec2, pos2, vec2};
use ui_kit::motion::{SoftScalar, Spring};

/// Edge spring shared by every cell so neighbours squeeze each other in lockstep.
pub(super) const CELL: Spring = Spring::Jelly;
/// Presence spring for cells that inflate from / burst into their centre.
const POP: Spring = Spring::Pop;
/// Presence spring for cells that fade quietly once covered.
const FADE: Spring = Spring::Smooth;
const EDGE_EPS: f32 = 0.2;
const PRESENCE_EPS: f32 = 0.002;
/// Oscillation amplitude (px) at which a cell is fully "liquid" (rounded corners).
const WOBBLE_PX: f32 = 48.;
/// Moving cells soften their corners only when large enough that the rounding never
/// turns a field of tiny cells into a shimmering gutter mesh.
const MAX_RADIUS: f32 = 4.;
const ROUND_MIN_DIM: f32 = 24.;
/// Centre speed (px/s) at which squash & stretch saturates, and its strength.
const SQUASH_SPEED: f32 = 2600.;
const SQUASH_MAX: f32 = 0.05;
const SQUASH_MAX_PX: f32 = 3.;

/// One frame of a body, ready to tessellate.
pub(super) struct Cell {
    pub rect: Rect,
    pub inset: f32,
    pub radius: f32,
    pub alpha: f32,
}

#[derive(Clone)]
pub(super) struct Body {
    pub key: BlockKey,
    pub container: bool,
    pub colors: [Color32; 4],
    pub label: Option<DepartingLabel>,
    /// Rect the label was laid out for (last settled layout rect).
    pub layout: Rect,
    edges: [SoftScalar; 4],
    target: Rect,
    next: Rect,
    presence: SoftScalar,
    presence_target: f32,
    presence_next: f32,
    release: f32,
    /// Presence scales the cell about its centre (bubble) instead of only fading it.
    pops: bool,
}

fn edges_of(r: Rect) -> [f32; 4] {
    [r.min.x, r.min.y, r.max.x, r.max.y]
}

impl Body {
    pub(super) fn spawn(key: BlockKey, start: Rect, container: bool, pops: bool) -> Self {
        Self {
            key,
            container,
            colors: [Color32::TRANSPARENT; 4],
            label: None,
            layout: start,
            edges: edges_of(start).map(SoftScalar::at),
            target: start,
            next: start,
            presence: SoftScalar::at(0.),
            presence_target: 0.,
            presence_next: 1.,
            release: 0.,
            pops,
        }
    }

    /// Already solid cell at `start` (used for rigid camera zooms).
    pub(super) fn spawn_solid(key: BlockKey, start: Rect, container: bool) -> Self {
        let mut body = Self::spawn(key, start, container, false);
        body.presence = SoftScalar::at(1.);
        body.presence_target = 1.;
        body
    }

    pub(super) fn rect(&self) -> Rect {
        let [x0, y0, x1, y1] = self.edges.map(|e| e.value);
        Rect::from_two_pos(pos2(x0, y0), pos2(x1, y1))
    }

    pub(super) fn next_rect(&self) -> Rect {
        self.next
    }

    pub(super) fn leaving(&self) -> bool {
        self.presence_next <= 0.
    }

    /// Head for `rect` once the scene clock reaches `release`.
    pub(super) fn aim(&mut self, rect: Rect, release: f32) {
        self.next = rect;
        self.release = release;
    }

    /// Back into the layout (also rescues a body that was mid-departure).
    pub(super) fn revive(&mut self, container: bool) {
        self.container = container;
        self.presence_next = 1.;
    }

    /// Burst in place: shrink into the centre with a quick pop.
    pub(super) fn burst(&mut self, now: f32) {
        self.presence_next = 0.;
        self.pops = true;
        self.release = now;
    }

    /// Hold solid underneath while an incoming swap inflates over it, then fade away.
    pub(super) fn hold_until(&mut self, release: f32) {
        self.presence_next = 0.;
        self.pops = false;
        self.release = release;
    }

    /// Canvas-local rect on screen, seen through an in-flight zoom camera when active.
    pub(super) fn shown(&self, view: Option<View>) -> Rect {
        let rest = self.rect();
        view.map_or(rest, |v| v.map(rest))
    }

    /// Freeze at what is on screen right now, leaving the zoom's coordinate space.
    pub(super) fn bake(&mut self, view: View) {
        let rect = self.shown(Some(view));
        self.edges = edges_of(rect).map(SoftScalar::at);
        self.target = rect;
        self.next = rect;
    }

    pub(super) fn snap(&mut self) {
        self.target = self.next;
        self.presence_target = self.presence_next;
        self.edges = edges_of(self.target).map(SoftScalar::at);
        self.presence = SoftScalar::at(self.presence_target);
    }

    /// Returns `true` once released and fully at rest.
    pub(super) fn step(&mut self, time: f32, dt: f32, look: ui_kit::theme::Look) -> bool {
        let released = time >= self.release;
        if released {
            self.target = self.next;
            self.presence_target = self.presence_next;
        }
        let mut rest = released;
        for (edge, goal) in self.edges.iter_mut().zip(edges_of(self.target)) {
            rest &= edge.step_with(goal, dt, CELL, EDGE_EPS, look);
        }
        let spring = if self.pops { POP } else { FADE };
        rest &= self
            .presence
            .step_with(self.presence_target, dt, spring, PRESENCE_EPS, look);
        rest
    }

    pub(super) fn gone(&self, local: Rect) -> bool {
        self.presence_target <= 0.
            && (self.presence.value <= 0.01 || !self.rect().intersects(local))
    }

    fn velocity(&self) -> Vec2 {
        let [x0, y0, x1, y1] = self.edges.map(|e| e.velocity);
        vec2(x0 + x1, y0 + y1) * 0.5
    }

    /// Smoothly decaying "liquidity" in `0..=1`: how far the body still is from rest.
    fn wobble(&self, dim: f32) -> f32 {
        let edges = self
            .edges
            .iter()
            .zip(edges_of(self.target))
            .map(|(e, goal)| e.amplitude(goal, CELL))
            .fold(0., f32::max);
        let presence = if self.pops {
            self.presence.amplitude(self.presence_target, POP) * dim * 0.5
        } else {
            0.
        };
        (edges.max(presence) / WOBBLE_PX).min(1.)
    }

    /// Cells soften their corners and squash while squeezing; camera zooms stay rigid and crisp.
    pub(super) fn cell(&self, origin: Vec2, view: Option<View>) -> Option<Cell> {
        let liquid = view.is_none();
        let p = self.presence.value.max(0.);
        // Pops are a pure scale from / to nothing; only the last sliver fades so the point
        // where the cell vanishes never flickers.
        let alpha = if self.pops { p * 4. } else { p }.min(1.);
        if alpha <= 0.004 {
            return None;
        }
        let mut r = self.shown(view);
        if self.pops && (p - 1.).abs() > 1e-4 {
            r = Rect::from_center_size(r.center(), r.size() * p);
        }
        if !r.is_positive() {
            return None;
        }
        if !liquid && (r.width() < 0.75 || r.height() < 0.75) {
            return None;
        }
        // Squash & stretch: elongate along the dominant direction of travel while keeping
        // the area, capped in pixels so large cells never shove deep into their neighbours.
        if liquid {
            let v = self.velocity();
            let k = ((v.x.abs() - v.y.abs()) / SQUASH_SPEED).clamp(-1., 1.) * SQUASH_MAX;
            if k.abs() > 1e-3 {
                let size = r.size();
                let grown = vec2(size.x * (1. + k), size.y / (1. + k));
                let clamp = |want: f32, base: f32| {
                    want.clamp(base - 2. * SQUASH_MAX_PX, base + 2. * SQUASH_MAX_PX)
                };
                r = Rect::from_center_size(
                    r.center(),
                    vec2(clamp(grown.x, size.x), clamp(grown.y, size.y)),
                );
            }
        }
        let dim = r.width().min(r.height());
        let seam = if self.container || dim < 6. { 0. } else { 0.35 };
        Some(Cell {
            rect: r.translate(origin),
            inset: seam,
            radius: if liquid && dim >= ROUND_MIN_DIM {
                self.wobble(dim) * MAX_RADIUS
            } else {
                0.
            },
            alpha,
        })
    }
}
