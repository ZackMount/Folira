//! Soft-body Treemap motion.
//!
//! Inside a folder (`Reflow`), every visible cell is a body whose four edges ride their own
//! spring toward the current layout so neighbours squeeze and rebound in lockstep while
//! new cells inflate like bubbles and removed cells burst. Folder navigation (`Zoom`) flies
//! both the outgoing and incoming layouts rigidly through one shared camera so nothing ever
//! folds diagonally, exposes grey voids, or flashes.
mod body;
mod paint;
mod path;
#[cfg(test)]
mod tests;
mod zoom;

pub(super) use paint::{paint_empty_transition, step_and_paint_scene};

use super::{geometry::ExtBlend, lod::LodFrame, viewport::CameraView};
use crate::{
    disk::Request,
    map::{Block, LodBlock},
};
use body::Body;
use egui::{Color32, Pos2, Rect, Vec2};
use fs_index::{EntryId, VolumeId, VolumeIndex as Index};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::Arc,
};
use ui_kit::theme::{Palette, TreemapColorTable};

/// Ripple spread (seconds from the focus to the farthest cell) for a fresh canvas.
const STAGGER_ARRIVE: f32 = 0.12;
/// Ripple spread for cells inflating into a live reflow.
const STAGGER_REFLOW: f32 = 0.06;
/// Hold outgoing cells opaque underneath a lateral swap until incoming cells cover them.
const SWAP_HOLD: f32 = 0.22;
/// Departing bodies kept alive at once (largest first); tiny ones vanish instantly.
const MAX_DEPARTING: usize = 900;
/// Neutral cushion beds kept alive at once (largest first) to bound GPU vertex load.
const MAX_BEDS: usize = 900;
/// Minimum bed dimension (pt); sub-4 px specks never flash noticeable gutter voids.
const MIN_BED_DIM: f32 = 4.;
/// How long a bed stays solid under a cell that pops in or out, then how long it fades.
const BED_HOLD: f32 = 0.4;
const BED_FADE: f32 = 0.2;

/// Neutral cushion laid under a reflow hole (a cell popping out, or the spot a cell pops
/// into) so the canvas never flashes its bright gutter while neighbours catch up.
#[derive(Clone, Copy)]
struct Bed {
    rect: Rect,
    start: f32,
}

impl Bed {
    fn alpha(self, time: f32) -> f32 {
        let t = time - self.start - BED_HOLD;
        (1. - t / BED_FADE).clamp(0., 1.)
    }
}

type BlockKey = (EntryId, u64, bool);

fn block_key(index: &Index, b: Block) -> BlockKey {
    let inode = if (b.id.0 as usize) < index.slots() && index.live(b.id) {
        index.metadata(b.id).inode
    } else {
        0
    };
    (b.id, inode, b.aggregate)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RootKey {
    volume: VolumeId,
    instance: u64,
    root: EntryId,
}

impl RootKey {
    fn from_disk(disk: &Request) -> Self {
        Self {
            volume: disk.volume,
            instance: disk.instance,
            root: disk.root.id,
        }
    }
}

#[derive(Clone)]
pub(super) struct DepartingLabel {
    pub name: String,
    pub weight: u64,
    pub in_trash: bool,
}

#[derive(Clone)]
pub(super) struct DepartingLabelFrame {
    pub screen_rect: Rect,
    pub layout_rect: Rect,
    pub body_fill: Color32,
    pub alpha: f32,
    pub label: DepartingLabel,
}

pub(super) struct AnimatedLabel {
    pub block_index: usize,
    pub screen_rect: Rect,
    pub body_fill: Color32,
    pub alpha: f32,
}

pub(super) struct SceneFrame {
    pub root_changed: bool,
    /// `Some` while bodies are in flight; `None` once the static mesh is painted.
    pub labels: Option<Vec<AnimatedLabel>>,
}

pub(super) struct SceneInput<'a> {
    pub index: &'a Index,
    pub disk: &'a Request,
    /// Packing canvas size used to compute `blocks` (differs from `bounds.size()` while stretched).
    pub layout_size: Vec2,
    pub layout_revision: (u64, u64),
    pub blocks: &'a Arc<Vec<Block>>,
    /// Zoom-refined LOD frame used for zoomed painting, crossfade transitions, and deep anchors.
    pub lod: Option<&'a LodFrame>,
    pub static_mesh: &'a Arc<egui::Mesh>,
    pub color_table: &'a TreemapColorTable,
    pub ext_blend: ExtBlend,
    pub bounds: Rect,
    pub bottom_radius: f32,
    pub animate: bool,
    pub camera: CameraView,
    /// Previous zoomed view handed off on a root change so Drill-In / Drill-Out flies straight
    /// from the zoomed pixels on screen without flashing back to `1x`.
    pub prev_camera: Option<CameraView>,
}

/// Affine map between two canvas-local spaces (`from` -> `to`).
#[derive(Clone, Copy, Debug)]
struct Camera {
    from: Rect,
    to: Rect,
}

impl Camera {
    fn new(from: Rect, to: Rect) -> Option<Self> {
        (from.width() >= 1. && from.height() >= 1. && to.width() >= 1. && to.height() >= 1.)
            .then_some(Self { from, to })
    }

    fn map(self, r: Rect) -> Rect {
        let s = self.to.size() / self.from.size();
        Rect::from_min_max(
            self.to.min + (r.min - self.from.min) * s,
            self.to.min + (r.max - self.from.min) * s,
        )
    }
}

#[derive(Clone, Copy)]
enum Plan {
    /// Fresh canvas: every cell inflates in a ripple from the centre.
    Arrive,
    /// Same folder, new content packing: survivors squeeze, newcomers inflate, leavers burst.
    Reflow,
    /// Same folder re-squarified for a new canvas size: rigid two-sheet crossfade with zero fold.
    Refit,
    /// Folder change with a spatial relation: both layouts ride one rigid camera.
    Zoom(zoom::Direction, Camera),
    /// Unrelated folder: old layout holds solid underneath while newcomers inflate over it.
    Swap,
}

#[derive(Clone, Default)]
struct TreemapScene {
    root: Option<RootKey>,
    size: Option<Vec2>,
    /// Packing size (`Request::size`) of the currently loaded layout; detects pure resize re-squarifies.
    layout_size: Option<Vec2>,
    layout_revision: Option<(u64, u64)>,
    metric: Option<crate::disk::Metric>,
    blocks: Arc<Vec<Block>>,
    /// Latest zoom-refined LOD block slice, used to anchor drill-in directly on deep folders.
    last_display: Arc<Vec<LodBlock>>,
    /// Aligned 1:1 with `blocks`.
    live: Vec<Body>,
    departing: Vec<Body>,
    beds: Vec<Bed>,
    time: f32,
    active: bool,
    /// Palette base color cached alongside `live` colors so static theme flips refresh cleanly.
    palette_base: Color32,
    /// True on the previous painted frame while an extension highlight blend was in flight.
    was_ext_anim: bool,
    /// In-flight folder zoom; both layouts are drawn through its camera while it lasts.
    zoom: Option<zoom::Zoom>,
    /// Rigid outgoing layout riding the zoom camera.
    ghosts: Vec<Body>,
}

fn is_descendant(index: &Index, descendant: EntryId, ancestor: EntryId) -> bool {
    ancestor_path(index, descendant, ancestor).is_some()
}

/// Entries from `id` up to (excluding) `stop`, or `None` when `stop` is not an ancestor.
fn ancestor_path(index: &Index, mut id: EntryId, stop: EntryId) -> Option<Vec<EntryId>> {
    let valid =
        |id: EntryId| id != EntryId::NONE && (id.0 as usize) < index.slots() && index.live(id);
    if id == stop || !valid(id) || !valid(stop) {
        return None;
    }
    let mut path = Vec::new();
    for _ in 0..256 {
        path.push(id);
        let parent = index.parent(id);
        if parent == stop {
            return Some(path);
        }
        if parent == id || !valid(parent) {
            return None;
        }
        id = parent;
    }
    None
}

/// Rect of the nearest displayed block on the path from `id` up to `stop`.
fn anchor_rect(
    index: &Index,
    blocks: &[Block],
    rect_of: impl Fn(usize) -> Rect,
    id: EntryId,
    stop: EntryId,
) -> Option<Rect> {
    ancestor_path(index, id, stop)?
        .into_iter()
        .find_map(|step| {
            blocks
                .iter()
                .position(|b| b.id == step && !b.aggregate)
                .map(&rect_of)
        })
}

impl TreemapScene {
    fn plan(&self, input: &SceneInput<'_>, root: RootKey, local: Rect) -> Plan {
        let Some(prev) = self.root.filter(|_| !self.live.is_empty()) else {
            return Plan::Arrive;
        };
        if prev == root {
            let layout_resized = self
                .layout_size
                .is_some_and(|s| (s - input.layout_size).length_sq() > 0.25);
            if layout_resized && self.metric == Some(input.disk.metric) {
                return Plan::Refit;
            }
            return Plan::Reflow;
        }
        if prev.volume != root.volume || prev.instance != root.instance {
            return Plan::Swap;
        }
        if is_descendant(input.index, root.root, prev.root) {
            let anchor = input
                .prev_camera
                .and_then(|cam| {
                    let origin = cam.bounds.min.to_vec2();
                    ancestor_path(input.index, root.root, prev.root)?
                        .into_iter()
                        .find_map(|step| {
                            self.last_display
                                .iter()
                                .rev()
                                .find(|lb| lb.block.id == step && !lb.block.aggregate)
                                .map(|lb| cam.rect64_to_screen(lb.rect64).translate(-origin))
                        })
                })
                .or_else(|| {
                    anchor_rect(
                        input.index,
                        &self.blocks,
                        |i| self.shown(i),
                        root.root,
                        prev.root,
                    )
                });
            let zoom_cam = anchor.and_then(|a| Camera::new(zoom::clamp_anchor(a, local), local));
            return zoom_cam.map_or(Plan::Swap, |c| Plan::Zoom(zoom::Direction::In, c));
        }
        if is_descendant(input.index, prev.root, root.root) {
            let zoom_cam = anchor_rect(
                input.index,
                input.blocks,
                |i| input.blocks[i].rect,
                prev.root,
                root.root,
            )
            .and_then(|anchor| Camera::new(local, zoom::clamp_anchor(anchor, local)));
            return zoom_cam.map_or(Plan::Swap, |c| Plan::Zoom(zoom::Direction::Out, c));
        }
        Plan::Swap
    }

    /// Retarget every body at the new layout. Returns whether the folder root changed.
    fn sync(&mut self, input: &SceneInput<'_>, pal: Palette, animate: bool, stagger: f32) -> bool {
        let root = RootKey::from_disk(input.disk);
        let root_changed = self.root.is_some_and(|prev| prev != root);
        let size = input.bounds.size();
        let resized = self.size.is_some_and(|s| (s - size).length_sq() > 0.25);
        // Both the identity-filtered interim layout and the coalesced disk publication
        // are passive updates. Only navigation, resize and metric changes need a transition.
        let refresh = self.root == Some(root)
            && self.metric == Some(input.disk.metric)
            && self.layout_size == Some(input.layout_size)
            && (self.layout_revision != Some(input.layout_revision)
                || input.layout_revision != input.index.revision());
        self.layout_revision = Some(input.layout_revision);
        if !root_changed && !resized {
            if Arc::ptr_eq(&self.blocks, input.blocks) {
                if let Some(lod) = input.lod {
                    self.last_display = lod.blocks.clone();
                }
                return false;
            }
            if self.zoom.is_some() {
                // Same folder republished mid-zoom (e.g. background FSEvents tick): keep the
                // camera flight uninterrupted instead of restarting as a reflow.
                self.update_live_in_zoom(input, pal);
                self.layout_size = Some(input.layout_size);
                self.metric = Some(input.disk.metric);
                self.blocks = input.blocks.clone();
                if let Some(lod) = input.lod {
                    self.last_display = lod.blocks.clone();
                }
                return false;
            }
        }
        let local = Rect::from_min_size(Pos2::ZERO, size);
        if root_changed && let Some(prev_cam) = input.prev_camera {
            self.bake();
            if let Some(view) = zoom::View::from_camera(prev_cam) {
                for body in self.live.iter_mut().chain(self.departing.iter_mut()) {
                    body.bake(view);
                }
            }
        }
        let plan = if animate && !resized && !refresh {
            Some(self.plan(input, root, local))
        } else {
            None
        };
        if !matches!(plan, Some(Plan::Reflow)) {
            self.bake();
        }
        match plan {
            Some(Plan::Zoom(direction, camera)) => {
                self.retarget_zoom(input, pal, direction, camera, local);
            }
            Some(Plan::Refit) => self.retarget_refit(input, pal, local),
            // Immediate resize and reduced motion need no key diff or outgoing bodies.
            None => self.live = zoom::build_live_bodies(input, pal, self.time),
            _ => self.retarget(input, pal, plan, local, stagger),
        }
        self.root = Some(root);
        self.size = Some(size);
        self.layout_size = Some(input.layout_size);
        self.metric = Some(input.disk.metric);
        self.palette_base = pal.base;
        self.blocks = input.blocks.clone();
        if let Some(lod) = input.lod {
            self.last_display = lod.blocks.clone();
        }
        if plan.is_none() {
            self.clear_departures();
        } else {
            self.active = true;
        }
        root_changed
    }

    fn retarget(
        &mut self,
        input: &SceneInput<'_>,
        pal: Palette,
        plan: Option<Plan>,
        local: Rect,
        stagger: f32,
    ) {
        let reflow = matches!(plan, Some(Plan::Reflow));
        let swap = matches!(plan, Some(Plan::Swap));
        let (mut old, ghosts) = self.take_bodies();
        let mut changes = Vec::new();
        let mut arrivals = Vec::new();
        let mut moves = Vec::new();
        for (i, &b) in input.blocks.iter().enumerate() {
            let key = block_key(input.index, b);
            let container = input.index.is_dir(b.id) && !b.aggregate && b.expanded;
            let body = if !swap && let Some(mut body) = old.remove(&key) {
                let from = body.next_rect();
                if (from.size() - b.rect.size()).length() + (from.min - b.rect.min).length() > 0.5 {
                    changes.push((b.rect.center(), (from.area() - b.rect.area()).abs()));
                }
                if reflow && !container && !body.leaving() {
                    moves.push((i, from, b.rect));
                }
                body.revive(container);
                body
            } else {
                changes.push((b.rect.center(), b.rect.area()));
                arrivals.push(i);
                if reflow
                    && !container
                    && b.rect.width() >= MIN_BED_DIM
                    && b.rect.height() >= MIN_BED_DIM
                {
                    self.beds.push(Bed {
                        rect: b.rect,
                        start: self.time,
                    });
                }
                Body::spawn(key, b.rect, container, true)
            };
            self.live.push(body);
            let label =
                (!container && b.rect.width() >= 34. && b.rect.height() >= 14.).then(|| {
                    DepartingLabel {
                        name: crate::browser::name(input.index, b.id).into_owned(),
                        weight: b.weight,
                        in_trash: crate::browser::is_in_trash(input.index, b.id),
                    }
                });
            let body = self.live.last_mut().expect("just pushed");
            if !container {
                body.colors = super::geometry::shades_blended(
                    input.index,
                    b,
                    pal,
                    input.color_table,
                    input.ext_blend,
                );
            }
            body.label = label;
            body.layout = b.rect;
        }
        let now = self.time;
        self.departing = ghosts;
        self.relocate(&moves, input.blocks, &mut arrivals);
        for mut body in old.into_values() {
            if body.container {
                continue;
            }
            if !body.leaving() {
                let r = body.rect();
                changes.push((r.center(), r.area()));
                if swap {
                    body.hold_until(now + SWAP_HOLD);
                } else {
                    body.burst(now);
                }
                if reflow && r.width() >= MIN_BED_DIM && r.height() >= MIN_BED_DIM {
                    self.beds.push(Bed {
                        rect: r,
                        start: now,
                    });
                }
            }
            self.departing.push(body);
        }
        if self.departing.len() > MAX_DEPARTING {
            self.departing
                .sort_unstable_by(|a, b| b.rect().area().total_cmp(&a.rect().area()));
            self.departing.truncate(MAX_DEPARTING);
        }
        if self.beds.len() > MAX_BEDS {
            self.beds
                .sort_unstable_by(|a, b| b.rect.area().total_cmp(&a.rect.area()));
            self.beds.truncate(MAX_BEDS);
        }
        if let Some(plan) = plan {
            self.release(plan, input.blocks, &changes, &arrivals, local, stagger);
        }
    }

    /// Drain live and departing bodies into a revivable map. A fading ghost whose key is
    /// live again stays a ghost.
    fn take_bodies(&mut self) -> (HashMap<BlockKey, Body>, Vec<Body>) {
        let mut old: HashMap<BlockKey, Body> = HashMap::with_capacity(self.live.len());
        for body in self.live.drain(..) {
            old.insert(body.key, body);
        }
        let mut ghosts = Vec::new();
        for body in self.departing.drain(..) {
            match old.entry(body.key) {
                Entry::Occupied(_) => ghosts.push(body),
                Entry::Vacant(slot) => {
                    slot.insert(body);
                }
            }
        }
        (old, ghosts)
    }

    /// Cells that cannot glide straight without folding through siblings shrink out in place
    /// and grow back in at their new home.
    fn relocate(
        &mut self,
        moves: &[(usize, Rect, Rect)],
        blocks: &[Block],
        arrivals: &mut Vec<usize>,
    ) {
        let now = self.time;
        for i in path::relocations(moves) {
            let target = blocks[i].rect;
            let body = &mut self.live[i];
            let mut ghost = body.clone();
            ghost.burst(now);
            let ghost_rect = ghost.rect();
            if ghost_rect.width() >= MIN_BED_DIM && ghost_rect.height() >= MIN_BED_DIM {
                self.beds.push(Bed {
                    rect: ghost_rect,
                    start: now,
                });
            }
            if target.width() >= MIN_BED_DIM && target.height() >= MIN_BED_DIM {
                self.beds.push(Bed {
                    rect: target,
                    start: now,
                });
            }
            self.departing.push(ghost);
            let mut fresh = Body::spawn(body.key, target, false, true);
            fresh.colors = body.colors;
            fresh.label = body.label.take();
            fresh.layout = target;
            *body = fresh;
            arrivals.push(i);
        }
        arrivals.sort_unstable();
    }

    /// Hand every live body its target, released in a ripple from the plan's focus.
    fn release(
        &mut self,
        plan: Plan,
        blocks: &[Block],
        changes: &[(Pos2, f32)],
        arrivals: &[usize],
        local: Rect,
        stagger: f32,
    ) {
        let now = self.time;
        let stagger = stagger.clamp(0.0, 2.0);
        let (focus, spread, survivors_ripple) = match plan {
            Plan::Arrive => (local.center(), STAGGER_ARRIVE * stagger, true),
            Plan::Swap | Plan::Zoom(_, _) | Plan::Refit => {
                (local.center(), STAGGER_ARRIVE * 0.6 * stagger, true)
            }
            Plan::Reflow => (
                weighted_focus(changes, local),
                STAGGER_REFLOW * stagger,
                false,
            ),
        };
        let reach = [
            local.left_top(),
            local.right_top(),
            local.left_bottom(),
            local.right_bottom(),
        ]
        .into_iter()
        .map(|p| p.distance(focus))
        .fold(1., f32::max);
        let delay = |r: Rect| now + spread * (r.center().distance(focus) / reach).min(1.);
        let mut arriving = arrivals.iter().copied().peekable();
        for (i, (body, b)) in self.live.iter_mut().zip(blocks.iter()).enumerate() {
            let is_arrival = arriving.next_if_eq(&i).is_some();
            let release = if is_arrival || survivors_ripple {
                delay(b.rect)
            } else {
                now
            };
            body.aim(b.rect, release);
        }
    }

    fn snap(&mut self) {
        for (body, b) in self.live.iter_mut().zip(self.blocks.iter()) {
            body.aim(b.rect, self.time);
            body.snap();
        }
        self.clear_departures();
    }
    fn clear_departures(&mut self) {
        self.departing.clear();
        self.beds.clear();
        self.zoom = None;
        self.ghosts.clear();
        self.active = false;
    }

    /// Advance every body; returns `true` once the whole scene has come to rest.
    fn step(&mut self, dt: f32, look: ui_kit::theme::Look) -> bool {
        self.time += dt;
        let time = self.time;
        let local = self
            .size
            .map_or(Rect::NOTHING, |s| Rect::from_min_size(Pos2::ZERO, s));
        let mut rest = true;
        if let Some(zoom) = &mut self.zoom {
            if zoom.step(dt, look) {
                self.zoom = None;
                self.ghosts.clear();
            } else {
                return false;
            }
        }
        for body in &mut self.live {
            rest &= body.step(time, dt, look);
        }
        self.departing.retain_mut(|body| {
            body.step(time, dt, look);
            !body.gone(local)
        });
        self.beds.retain(|bed| bed.alpha(time) > 0.);
        rest && self.departing.is_empty() && self.beds.is_empty()
    }

    /// Hand every live cell over to the departing set (folder emptied or volume vanished).
    fn clear(&mut self) {
        self.bake();
        let now = self.time;
        for body in &mut self.departing {
            if !body.leaving() {
                body.burst(now);
            }
        }
        for mut body in self.live.drain(..) {
            if !body.container {
                body.burst(now);
                self.departing.push(body);
            }
        }
        self.blocks = Arc::new(Vec::new());
    }
}

/// Area-weighted centre of everything that changed, so a reflow ripples out from where the
/// change actually happened instead of from the canvas centre.
fn weighted_focus(changes: &[(Pos2, f32)], local: Rect) -> Pos2 {
    let (sum, weight) = changes.iter().fold((Vec2::ZERO, 0.), |(s, w), &(p, a)| {
        (s + p.to_vec2() * (a + 1.), w + a + 1.)
    });
    if weight <= 0. {
        local.center()
    } else {
        (sum / weight).to_pos2()
    }
}
