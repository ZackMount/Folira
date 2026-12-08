mod paint;
#[cfg(test)]
mod tests;

pub(super) use paint::{paint_empty_transition, step_and_paint_scene};

use super::geometry::shades;
use crate::{
    disk::{Metric, Request},
    map::Block,
};
use egui::{Color32, Mesh, Pos2, Rect, Shape, Ui, Vec2, pos2};
use fs_index::{EntryId, VolumeId, VolumeIndex as Index};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use ui_kit::{
    motion::{Easing, WaveClock, wave_ease},
    theme::{Palette, TreemapColorTable},
};

const MAX_DEPARTING_BLOCKS: usize = 320;
const INITIAL_LOAD_DURATION: f32 = 0.22;
const FOLDER_SWITCH_DURATION: f32 = 0.22;
const CROSS_FADE_DURATION: f32 = 0.18;
const REFLOW_DURATION: f32 = 0.24;
const CLEAR_ALL_DURATION: f32 = 0.22;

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

#[derive(Clone)]
struct DepartingBlock {
    rect: Rect,
    colors: [Color32; 4],
    is_container: bool,
    label: Option<DepartingLabel>,
    clock: WaveClock,
}

#[derive(Clone)]
struct RelocatedOld {
    rect: Rect,
    colors: [Color32; 4],
    is_container: bool,
}

#[derive(Clone, Copy)]
enum BlendKind {
    DrillIn,
    DrillOut,
    Lateral,
    CrossFade,
}

impl BlendKind {
    const fn duration(self) -> f32 {
        match self {
            Self::CrossFade => CROSS_FADE_DURATION,
            Self::DrillIn | Self::DrillOut | Self::Lateral => FOLDER_SWITCH_DURATION,
        }
    }
}

#[derive(Clone)]
struct MeshBlend {
    kind: BlendKind,
    clock: WaveClock,
    departing_mesh: Arc<Mesh>,
    departing_origin: Vec2,
}

#[derive(Clone)]
struct ReflowData {
    clock: WaveClock,
    in_place: HashMap<BlockKey, Rect>,
    newly_added: HashSet<BlockKey>,
    relocated_keys: HashSet<BlockKey>,
    relocated_old: Vec<RelocatedOld>,
    departing: Vec<DepartingBlock>,
}

#[derive(Clone)]
enum SceneTransition {
    InitialLoad {
        clock: WaveClock,
    },
    MeshBlend(MeshBlend),
    Reflow(ReflowData),
    ClearAll {
        clock: WaveClock,
        departing: Vec<DepartingBlock>,
    },
}

#[derive(Clone, Default)]
struct TreemapScene {
    last_root: Option<RootKey>,
    last_metric: Option<Metric>,
    last_bounds: Option<Rect>,
    awaiting_resize_layout: bool,
    last_blocks: Arc<Vec<Block>>,
    last_keys: Arc<Vec<BlockKey>>,
    last_colors: Arc<Vec<[Color32; 4]>>,
    last_containers: Arc<Vec<bool>>,
    last_labels: Arc<Vec<Option<DepartingLabel>>>,
    last_mesh: Option<Arc<Mesh>>,
    transition: Option<SceneTransition>,
}

/// Optional overlay drawn above block labels (outgoing receding folder mesh in `DrillOut`).
pub(super) struct SceneOverlay {
    shapes: Vec<Shape>,
    labels: Vec<DepartingLabelFrame>,
}

impl SceneOverlay {
    fn empty() -> Self {
        Self {
            shapes: Vec::new(),
            labels: Vec::new(),
        }
    }

    pub(super) fn paint(self, ui: &Ui, bounds: Rect) {
        if self.shapes.is_empty() && self.labels.is_empty() {
            return;
        }
        let painter = ui.painter().with_clip_rect(bounds);
        for shape in self.shapes {
            painter.add(shape);
        }
        for dl in self.labels {
            super::labels::paint_departing_label(ui, &painter, bounds, &dl);
        }
    }
}

pub(super) struct AnimatedLabel {
    pub block_index: usize,
    pub screen_rect: Rect,
    pub body_fill: Color32,
    pub alpha: f32,
}

pub(super) struct SceneFrame {
    pub root_changed: bool,
    pub labels: Option<Vec<AnimatedLabel>>,
    pub overlay: SceneOverlay,
}

pub(super) struct SceneInput<'a> {
    pub index: &'a Index,
    pub disk: &'a Request,
    pub blocks: &'a Arc<Vec<Block>>,
    pub static_mesh: &'a Arc<Mesh>,
    pub color_table: &'a TreemapColorTable,
    pub extension: Option<u16>,
    pub bounds: Rect,
    pub bottom_radius: f32,
    pub animate: bool,
}

fn scale_rect_around(r: Rect, pivot: Pos2, scale: f32) -> Rect {
    Rect::from_min_max(
        pivot + (r.min - pivot) * scale,
        pivot + (r.max - pivot) * scale,
    )
}

fn lerp_rect(from: Rect, to: Rect, t: f32, local_bounds: Rect) -> Rect {
    let min_x = (from.min.x + (to.min.x - from.min.x) * t).max(local_bounds.min.x);
    let min_y = (from.min.y + (to.min.y - from.min.y) * t).max(local_bounds.min.y);
    let max_x = (from.max.x + (to.max.x - from.max.x) * t)
        .min(local_bounds.max.x)
        .max(min_x + 0.5);
    let max_y = (from.max.y + (to.max.y - from.max.y) * t)
        .min(local_bounds.max.y)
        .max(min_y + 0.5);
    Rect::from_min_max(pos2(min_x, min_y), pos2(max_x, max_y))
}

fn rect_delta(a: Rect, b: Rect) -> f32 {
    (a.min.x - b.min.x)
        .abs()
        .max((a.min.y - b.min.y).abs())
        .max((a.max.x - b.max.x).abs())
        .max((a.max.y - b.max.y).abs())
}

fn axis_anchored(a_min: f32, a_max: f32, b_min: f32, b_max: f32) -> bool {
    (a_min - b_min).abs() <= 1.5
        || (a_max - b_max).abs() <= 1.5
        || (b_min <= a_min + 1.0 && b_max >= a_max - 1.0)
        || (a_min <= b_min + 1.0 && a_max >= b_max - 1.0)
}

/// Strictly classifies whether `prev -> next` is a pure in-place size change (anchored edges,
/// monotone growth/shrink, and strong overlap). Rejects any position translation or squarified
/// strip flip so blocks can never slide across siblings or fold diagonally.
fn is_pure_in_place_resize(prev: Rect, next: Rect) -> bool {
    if !prev.is_positive() || !next.is_positive() {
        return false;
    }
    let inter = prev.intersect(next);
    let min_area = prev.area().min(next.area());
    if !inter.is_positive() || min_area <= 0. || inter.area() < 0.72 * min_area {
        return false;
    }
    let dw = next.width() - prev.width();
    let dh = next.height() - prev.height();
    if (dw > 2. && dh < -2.) || (dw < -2. && dh > 2.) {
        return false;
    }
    axis_anchored(prev.min.x, prev.max.x, next.min.x, next.max.x)
        && axis_anchored(prev.min.y, prev.max.y, next.min.y, next.max.y)
}

fn multiply_colors(colors: [Color32; 4], alpha: f32) -> [Color32; 4] {
    if alpha >= 0.999 {
        colors
    } else {
        colors.map(|c| c.gamma_multiply(alpha))
    }
}

fn transform_mesh_scale(
    src: &Mesh,
    offset: Vec2,
    pivot: Pos2,
    scale: f32,
    alpha: f32,
) -> Arc<Mesh> {
    let mut out = src.clone();
    let unit_scale = (scale - 1.0).abs() <= 1e-4;
    let opaque = alpha >= 0.999;
    if unit_scale && offset == Vec2::ZERO && opaque {
        return Arc::new(out);
    }
    for v in &mut out.vertices {
        let p = v.pos + offset;
        v.pos = if unit_scale {
            p
        } else {
            pivot + (p - pivot) * scale
        };
        if !opaque {
            v.color = v.color.gamma_multiply(alpha);
        }
    }
    Arc::new(out)
}

fn is_descendant(index: &Index, descendant: EntryId, ancestor: EntryId) -> bool {
    if descendant == ancestor
        || descendant == EntryId::NONE
        || ancestor == EntryId::NONE
        || (descendant.0 as usize) >= index.slots()
        || !index.live(descendant)
    {
        return false;
    }
    let mut cur = descendant;
    for _ in 0..64 {
        let parent = index.parent(cur);
        if parent == ancestor {
            return true;
        }
        if parent == EntryId::NONE
            || parent == cur
            || (parent.0 as usize) >= index.slots()
            || !index.live(parent)
        {
            break;
        }
        cur = parent;
    }
    false
}

struct SceneSnapshot {
    keys: Arc<Vec<BlockKey>>,
    colors: Arc<Vec<[Color32; 4]>>,
    containers: Arc<Vec<bool>>,
    labels: Arc<Vec<Option<DepartingLabel>>>,
}

fn snapshot_colors(
    index: &Index,
    blocks: &[Block],
    p: Palette,
    colors: &TreemapColorTable,
    extension: Option<u16>,
) -> SceneSnapshot {
    let mut key_out = Vec::with_capacity(blocks.len());
    let mut col_out = Vec::with_capacity(blocks.len());
    let mut dir_out = Vec::with_capacity(blocks.len());
    let mut lbl_out = Vec::with_capacity(blocks.len());
    for &b in blocks {
        let is_container = index.is_dir(b.id) && !b.aggregate && b.expanded;
        key_out.push(block_key(index, b));
        col_out.push(shades(index, b, p, colors, extension));
        dir_out.push(is_container);
        let label = (!is_container && b.rect.width() >= 34. && b.rect.height() >= 14.).then(|| {
            DepartingLabel {
                name: crate::browser::name(index, b.id).into_owned(),
                weight: b.weight,
                in_trash: crate::browser::is_in_trash(index, b.id),
            }
        });
        lbl_out.push(label);
    }
    SceneSnapshot {
        keys: Arc::new(key_out),
        colors: Arc::new(col_out),
        containers: Arc::new(dir_out),
        labels: Arc::new(lbl_out),
    }
}

fn collect_departing_blocks(
    scene: &TreemapScene,
    live_rects: Option<&HashMap<BlockKey, Rect>>,
    surviving: Option<&HashSet<BlockKey>>,
    clock: WaveClock,
) -> Vec<DepartingBlock> {
    let mut out = Vec::new();
    for (idx, b) in scene.last_blocks.iter().enumerate() {
        let Some(&key) = scene.last_keys.get(idx) else {
            continue;
        };
        let is_container = scene.last_containers.get(idx).copied().unwrap_or(false);
        if is_container || surviving.is_some_and(|set| set.contains(&key)) {
            continue;
        }
        let Some(&colors) = scene.last_colors.get(idx) else {
            continue;
        };
        let rect = live_rects
            .and_then(|map| map.get(&key).copied())
            .unwrap_or(b.rect);
        if rect.is_positive() {
            out.push(DepartingBlock {
                rect,
                colors,
                is_container,
                label: scene.last_labels.get(idx).cloned().flatten(),
                clock,
            });
        }
    }
    if out.len() > MAX_DEPARTING_BLOCKS {
        out.sort_unstable_by(|a, b| b.rect.area().total_cmp(&a.rect.area()));
        out.truncate(MAX_DEPARTING_BLOCKS);
    }
    out
}

fn blocks_geometrically_equal(scene: &TreemapScene, index: &Index, next: &[Block]) -> bool {
    scene.last_blocks.len() == next.len()
        && scene.last_keys.len() == next.len()
        && scene
            .last_blocks
            .iter()
            .zip(scene.last_keys.iter())
            .zip(next.iter())
            .all(|((x, &xk), y)| xk == block_key(index, *y) && rect_delta(x.rect, y.rect) <= 0.5)
}

fn sample_live_rects(
    scene: &TreemapScene,
    ctx: &egui::Context,
    local_bounds: Rect,
) -> HashMap<BlockKey, Rect> {
    let mut map = HashMap::with_capacity(scene.last_blocks.len());
    let reflow = match &scene.transition {
        Some(SceneTransition::Reflow(data)) => data.clock.elapsed(ctx).map(|elapsed| {
            (
                wave_ease(elapsed, 0., REFLOW_DURATION, Easing::EaseOutCubic),
                &data.in_place,
            )
        }),
        _ => None,
    };
    for (b, &key) in scene.last_blocks.iter().zip(scene.last_keys.iter()) {
        let live = match reflow {
            Some((t, in_place)) => in_place
                .get(&key)
                .map_or(b.rect, |&prev| lerp_rect(prev, b.rect, t, local_bounds)),
            None => b.rect,
        };
        map.insert(key, live);
    }
    map
}

fn carry_inflight_departing(
    scene: &TreemapScene,
    ctx: &egui::Context,
    departing: &mut Vec<DepartingBlock>,
) {
    let Some(SceneTransition::Reflow(data)) = &scene.transition else {
        return;
    };
    for dep in &data.departing {
        if departing.len() >= MAX_DEPARTING_BLOCKS {
            break;
        }
        if dep
            .clock
            .elapsed(ctx)
            .is_some_and(|elapsed| elapsed < REFLOW_DURATION)
        {
            departing.push(dep.clone());
        }
    }
}

fn mesh_blend(scene: &TreemapScene, kind: BlendKind, clock: WaveClock) -> Option<SceneTransition> {
    let departing_mesh = scene.last_mesh.clone()?;
    let departing_origin = scene.last_bounds.map_or(Vec2::ZERO, |r| r.min.to_vec2());
    Some(SceneTransition::MeshBlend(MeshBlend {
        kind,
        clock,
        departing_mesh,
        departing_origin,
    }))
}

fn build_folder_transition(
    scene: &TreemapScene,
    input: &SceneInput<'_>,
    prev_root: RootKey,
    root_key: RootKey,
    clock: WaveClock,
) -> SceneTransition {
    let kind = if prev_root.volume == root_key.volume && prev_root.instance == root_key.instance {
        if is_descendant(input.index, root_key.root, prev_root.root) {
            BlendKind::DrillIn
        } else if is_descendant(input.index, prev_root.root, root_key.root) {
            BlendKind::DrillOut
        } else {
            BlendKind::Lateral
        }
    } else {
        BlendKind::Lateral
    };
    mesh_blend(scene, kind, clock).unwrap_or(SceneTransition::InitialLoad { clock })
}

fn build_reflow_transition(
    scene: &TreemapScene,
    ctx: &egui::Context,
    input: &SceneInput<'_>,
    local_bounds: Rect,
    clock: WaveClock,
) -> SceneTransition {
    let surviving: HashSet<BlockKey> = input
        .blocks
        .iter()
        .map(|&b| block_key(input.index, b))
        .collect();
    let prev_rects = sample_live_rects(scene, ctx, local_bounds);
    let mut in_place = HashMap::new();
    let mut newly_added = HashSet::new();
    let mut relocated_keys = HashSet::new();
    let mut changed_surviving = 0usize;
    for &b in input.blocks.iter() {
        let key = block_key(input.index, b);
        let Some(&prev) = prev_rects.get(&key) else {
            newly_added.insert(key);
            continue;
        };
        if rect_delta(prev, b.rect) <= 0.5 {
            continue;
        }
        changed_surviving += 1;
        if is_pure_in_place_resize(prev, b.rect) {
            in_place.insert(key, prev);
        } else {
            relocated_keys.insert(key);
        }
    }
    let mut departing = collect_departing_blocks(scene, Some(&prev_rects), Some(&surviving), clock);
    carry_inflight_departing(scene, ctx, &mut departing);
    if departing.is_empty()
        && changed_surviving > 0
        && relocated_keys.len() * 3 > changed_surviving
        && let Some(blend) = mesh_blend(scene, BlendKind::CrossFade, clock)
    {
        return blend;
    }
    let mut relocated_old = Vec::with_capacity(relocated_keys.len());
    for (idx, b) in scene.last_blocks.iter().enumerate() {
        let Some(&key) = scene.last_keys.get(idx) else {
            continue;
        };
        if !relocated_keys.contains(&key) {
            continue;
        }
        let Some(&colors) = scene.last_colors.get(idx) else {
            continue;
        };
        let rect = prev_rects.get(&key).copied().unwrap_or(b.rect);
        if rect.is_positive() {
            relocated_old.push(RelocatedOld {
                rect,
                colors,
                is_container: scene.last_containers.get(idx).copied().unwrap_or(false),
            });
        }
    }
    SceneTransition::Reflow(ReflowData {
        clock,
        in_place,
        newly_added,
        relocated_keys,
        relocated_old,
        departing,
    })
}

fn build_transition(
    scene: &mut TreemapScene,
    ctx: &egui::Context,
    input: &SceneInput<'_>,
    local_bounds: Rect,
) -> (Option<SceneTransition>, bool) {
    let root_key = RootKey::from_disk(input.disk);
    let root_changed = scene.last_root.is_some_and(|prev| prev != root_key);
    let size_same = scene
        .last_bounds
        .is_some_and(|b| (b.size() - input.bounds.size()).length_sq() <= 0.25);
    if !size_same && scene.last_root.is_some() {
        scene.awaiting_resize_layout = true;
    }
    if !input.animate || (scene.last_root.is_some() && !size_same) {
        return (None, root_changed);
    }
    let Some(clock) = WaveClock::start(ctx) else {
        return (None, root_changed);
    };
    if scene.last_root.is_none() || scene.last_blocks.is_empty() {
        scene.awaiting_resize_layout = false;
        return (
            (!input.blocks.is_empty()).then_some(SceneTransition::InitialLoad { clock }),
            root_changed,
        );
    }
    if let Some(prev_root) = scene.last_root
        && prev_root != root_key
    {
        scene.awaiting_resize_layout = false;
        return (
            Some(build_folder_transition(
                scene, input, prev_root, root_key, clock,
            )),
            true,
        );
    }
    if Arc::ptr_eq(&scene.last_blocks, input.blocks)
        || (scene.last_metric == Some(input.disk.metric)
            && blocks_geometrically_equal(scene, input.index, input.blocks))
    {
        return (scene.transition.clone(), false);
    }
    let metric_changed = scene.last_metric.is_some_and(|m| m != input.disk.metric);
    let resize_settle = std::mem::take(&mut scene.awaiting_resize_layout);
    if (metric_changed || resize_settle)
        && let Some(blend) = mesh_blend(scene, BlendKind::CrossFade, clock)
    {
        return (Some(blend), false);
    }
    (
        Some(build_reflow_transition(
            scene,
            ctx,
            input,
            local_bounds,
            clock,
        )),
        false,
    )
}
