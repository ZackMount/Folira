//! Folder zooms as one rigid two-layer camera flight.
//!
//! Neither the old layout nor the new layout ever morphs individual cells across each other.
//! Both layouts stay 100% watertight at their own rest coordinates and ride the same camera:
//! - `In` (parent -> child at `anchor`): OLD stays opaque underneath expanding outward so
//!   siblings slide cleanly off screen, while NEW sits inside `anchor` on top and dissolves in.
//! - `Out` (child -> parent with child at `anchor`): NEW stays opaque underneath pulling back
//!   from `anchor`, while OLD shrinks on top into `anchor` and dissolves out.
//!
//! Because neither layer can tear open or cross siblings, there is zero diagonal folding,
//! zero grey gutter voids, and zero background flash even across deep 10-level jumps.
use super::{Camera, DepartingLabel, SceneInput, TreemapScene, body::Body};
use egui::{Rect, pos2, vec2};
use ui_kit::{
    motion::{SoftScalar, Spring},
    theme::Palette,
};

const FLIGHT: Spring = Spring::Scroll;
const FLIGHT_EPS: f32 = 0.0005;
const REFIT_EPS: f32 = 0.004;
/// Maximum per-axis zoom ratio so jumping out of a microscopic 0.01% folder stays crisp.
const MAX_ZOOM: f32 = 12.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    In,
    Out,
    /// Pure aspect-ratio re-layout after window/pane resize: identity camera rigid dissolve.
    Refit,
}

#[derive(Clone, Copy)]
pub(super) struct Zoom {
    pub direction: Direction,
    /// New-layout window shown at `t = 0`.
    start: Rect,
    local: Rect,
    /// Bounding box of the top-layer sheet in new-layout coordinates.
    pub top_sheet: Rect,
    progress: SoftScalar,
}

/// One frame of the flight: maps new-layout rects to the screen.
#[derive(Clone, Copy)]
pub(super) struct View {
    camera: Camera,
}

impl View {
    pub(super) fn map(self, r: Rect) -> Rect {
        self.camera.map(r)
    }

    pub(super) fn from_camera(cam: crate::panels::treemap::viewport::CameraView) -> Option<Self> {
        if cam.is_identity() {
            return None;
        }
        let s = cam.bounds.size();
        let local = Rect::from_min_size(egui::Pos2::ZERO, s);
        let view_window = Rect::from_center_size(
            pos2(cam.center.x * s.x, cam.center.y * s.y),
            s / cam.zoom.max(0.5),
        );
        Camera::new(view_window, local).map(|camera| Self { camera })
    }
}

/// Clamp a tiny anchor to at least `1 / MAX_ZOOM` of `local`, centred on `anchor` and kept
/// inside `local`. Normal anchors (`>= 1 / MAX_ZOOM`) pass through untouched.
pub(super) fn clamp_anchor(anchor: Rect, local: Rect) -> Rect {
    let min_w = (local.width() / MAX_ZOOM).min(local.width());
    let min_h = (local.height() / MAX_ZOOM).min(local.height());
    let width = anchor.width().clamp(min_w, local.width());
    let height = anchor.height().clamp(min_h, local.height());
    let cx = anchor
        .center()
        .x
        .clamp(local.min.x + width * 0.5, local.max.x - width * 0.5);
    let cy = anchor
        .center()
        .y
        .clamp(local.min.y + height * 0.5, local.max.y - height * 0.5);
    Rect::from_center_size(pos2(cx, cy), vec2(width, height))
}

/// Geometric size interpolation about the fixed point implied by both windows.
fn axis(c0: f32, w0: f32, c1: f32, w1: f32, t: f32) -> (f32, f32) {
    let w = w0 * (w1 / w0).powf(t);
    let c = if (w0 - w1).abs() > 1e-3 * w1 {
        c1 + (c0 - c1) * (w - w1) / (w0 - w1)
    } else {
        c0 + (c1 - c0) * t
    };
    (c, w)
}

fn smoothstep(t: f32, edge0: f32, edge1: f32) -> f32 {
    let x = ((t - edge0) / (edge1 - edge0)).clamp(0., 1.);
    x * x * (3. - 2. * x)
}

impl Zoom {
    fn new(direction: Direction, camera: Camera, local: Rect, top_sheet: Rect) -> Self {
        Self {
            direction,
            start: camera.map(local),
            local,
            top_sheet,
            progress: SoftScalar::at(0.),
        }
    }

    /// Returns `true` once the flight has landed.
    pub(super) fn step(&mut self, dt: f32, look: ui_kit::theme::Look) -> bool {
        let (spring, eps) = match self.direction {
            Direction::Refit => (Spring::Layout, REFIT_EPS),
            Direction::In | Direction::Out => (FLIGHT, FLIGHT_EPS),
        };
        self.progress.step_with(1., dt, spring, eps, look)
    }

    pub(super) fn view(&self) -> View {
        let t = self.progress.value.clamp(0., 1.);
        let (from, to) = (self.start, self.local);
        let (cx, width) = axis(from.center().x, from.width(), to.center().x, to.width(), t);
        let (cy, height) = axis(
            from.center().y,
            from.height(),
            to.center().y,
            to.height(),
            t,
        );
        let window = Rect::from_center_size(pos2(cx, cy), vec2(width, height));
        View {
            camera: Camera {
                from: window,
                to: self.local,
            },
        }
    }

    /// Opacity of the top sheet (`NEW` dissolving in for `In`/`Refit`; `OLD` dissolving out for `Out`).
    pub(super) fn top_alpha(&self) -> f32 {
        let t = self.progress.value.clamp(0., 1.);
        match self.direction {
            Direction::In => smoothstep(t, 0.0, 0.55),
            Direction::Out => 1.0 - smoothstep(t, 0.15, 0.75),
            Direction::Refit => smoothstep(t, 0.0, 1.0),
        }
    }
}

pub(super) fn build_live_bodies(input: &SceneInput<'_>, pal: Palette, now: f32) -> Vec<Body> {
    let mut live = Vec::with_capacity(input.blocks.len());
    let neutral = pal.cushion_muted(pal.no_extension, input.ext_blend.mute_for(None));
    for &b in input.blocks.iter() {
        let key = super::block_key(input.index, b);
        let container = input.index.is_dir(b.id) && !b.aggregate && b.expanded;
        let mut body = Body::spawn_solid(key, b.rect, container);
        body.aim(b.rect, now);
        body.snap();
        if !container && (b.aggregate || input.index.is_dir(b.id)) {
            body.colors = neutral;
        } else if !container {
            body.colors = super::super::geometry::shades_blended(
                input.index,
                b,
                pal,
                input.color_table,
                input.ext_blend,
            );
        }
        body.label = (!container && b.rect.width() >= 34. && b.rect.height() >= 14.).then(|| {
            DepartingLabel {
                name: crate::browser::name(input.index, b.id).into_owned(),
                weight: b.weight,
                in_trash: crate::browser::is_in_trash(input.index, b.id),
            }
        });
        body.layout = b.rect;
        live.push(body);
    }
    live
}

impl TreemapScene {
    /// Rect a live body currently occupies on screen (canvas-local).
    pub(super) fn shown(&self, i: usize) -> Rect {
        let view = self.zoom.map(|z| z.view());
        self.live[i].shown(view)
    }

    /// Freeze an in-flight zoom into plain canvas-local rects so a new transition starts
    /// seamlessly from exactly what is on screen.
    pub(super) fn bake(&mut self) {
        let Some(zoom) = self.zoom.take() else {
            return;
        };
        let view = zoom.view();
        for body in self.live.iter_mut().chain(self.departing.iter_mut()) {
            body.bake(view);
        }
        if zoom.direction == Direction::In {
            // Retain outer-ring siblings from the old view not yet covered by `live`.
            let inner = view.map(zoom.top_sheet);
            for mut ghost in self.ghosts.drain(..) {
                ghost.bake(view);
                if !inner.contains(ghost.rect().center()) {
                    self.departing.push(ghost);
                }
            }
        } else {
            self.ghosts.clear();
        }
    }

    /// Refresh live blocks mid-zoom without disturbing the running camera flight.
    pub(super) fn update_live_in_zoom(&mut self, input: &SceneInput<'_>, pal: Palette) {
        self.live = build_live_bodies(input, pal, self.time);
    }

    pub(super) fn retarget_zoom(
        &mut self,
        input: &SceneInput<'_>,
        pal: Palette,
        direction: Direction,
        camera: Camera,
        local: Rect,
    ) {
        let now = self.time;
        // Every visible block from the outgoing view stays rigid on the OLD sheet.
        self.ghosts = self
            .departing
            .drain(..)
            .chain(self.live.drain(..))
            .filter(|body| !body.container)
            .map(|mut body| {
                let rect = camera.map(body.rect());
                body.revive(false);
                body.aim(rect, now);
                body.snap();
                body
            })
            .collect();
        self.beds.clear();
        self.live = build_live_bodies(input, pal, now);
        let top_sheet = match direction {
            Direction::In | Direction::Refit => local,
            Direction::Out => camera.map(local),
        };
        self.zoom = Some(Zoom::new(direction, camera, local, top_sheet));
    }

    /// Rigid two-sheet dissolve when the same folder is re-squarified for a new canvas size,
    /// eliminating any partial strip folding after window or split-pane resize.
    pub(super) fn retarget_refit(&mut self, input: &SceneInput<'_>, pal: Palette, local: Rect) {
        if let Some(camera) = Camera::new(local, local) {
            self.retarget_zoom(input, pal, Direction::Refit, camera, local);
        } else {
            self.live = build_live_bodies(input, pal, self.time);
            self.ghosts.clear();
            self.departing.clear();
            self.beds.clear();
            self.zoom = None;
        }
    }
}
