use super::{Block, Item, MIN, RESCUE_LIMIT, apply_visual_floor, drawable, items, squarify};
use crate::disk::{Metric, Ordering};
use egui::{Pos2, Rect, pos2, vec2};
use fs_index::{EntryId as Id, VolumeIndex as Index};
use std::{
    cmp::Ordering as Cmp,
    collections::{BinaryHeap, HashMap, HashSet},
};

/// Maximum additional LOD blocks synthesized inside the zoomed viewport per cache rebuild.
const LOD_EXTRA_LIMIT: usize = 4096;
/// Maximum nested aggregate subdivision passes for a single directory in one LOD rebuild.
pub(crate) const MAX_AGG_NEST: u8 = 12;

/// High-precision (`f64`) `1x` canvas-local rectangle so unbounded zoom (up to single-file fill at
/// `10^6x+`) stays sub-pixel exact without `f32` quantization jitter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect64 {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl Rect64 {
    #[must_use]
    pub fn from_rect(r: Rect) -> Self {
        Self {
            min_x: f64::from(r.min.x),
            min_y: f64::from(r.min.y),
            max_x: f64::from(r.max.x),
            max_y: f64::from(r.max.y),
        }
    }

    #[must_use]
    pub fn to_rect(self) -> Rect {
        Rect::from_min_max(
            pos2(self.min_x as f32, self.min_y as f32),
            pos2(self.max_x as f32, self.max_y as f32),
        )
    }

    #[must_use]
    pub fn width(self) -> f64 {
        (self.max_x - self.min_x).max(0.0)
    }

    #[must_use]
    pub fn height(self) -> f64 {
        (self.max_y - self.min_y).max(0.0)
    }

    #[must_use]
    pub fn area(self) -> f64 {
        self.width() * self.height()
    }

    #[must_use]
    pub fn is_positive(self) -> bool {
        self.max_x > self.min_x && self.max_y > self.min_y
    }

    #[must_use]
    pub fn intersects(self, other: Self) -> bool {
        self.min_x < other.max_x
            && self.max_x > other.min_x
            && self.min_y < other.max_y
            && self.max_y > other.min_y
    }

    #[must_use]
    pub fn intersect(self, other: Self) -> Self {
        Self {
            min_x: self.min_x.max(other.min_x),
            min_y: self.min_y.max(other.min_y),
            max_x: self.max_x.min(other.max_x),
            max_y: self.max_y.min(other.max_y),
        }
    }

    #[must_use]
    pub fn contains_point(self, x: f64, y: f64) -> bool {
        x >= self.min_x && x <= self.max_x && y >= self.min_y && y <= self.max_y
    }

    #[must_use]
    pub fn contains_rect(self, inner: Self) -> bool {
        self.min_x <= inner.min_x
            && self.max_x >= inner.max_x
            && self.min_y <= inner.min_y
            && self.max_y >= inner.max_y
    }

    #[must_use]
    pub fn expand_frac(self, frac: f64) -> Self {
        let dx = self.width() * frac;
        let dy = self.height() * frac;
        Self {
            min_x: self.min_x - dx,
            min_y: self.min_y - dy,
            max_x: self.max_x + dx,
            max_y: self.max_y + dy,
        }
    }
}

/// Stable identifier for one LOD-unfolded parent group: `(parent_entry_id, is_aggregate, nest)`.
pub type LodGroupKey = (Id, bool, u8);

/// Treemap block enriched with `f64` canvas coordinates and LOD animation group ownership.
#[derive(Clone, Copy, Debug)]
pub struct LodBlock {
    pub block: Block,
    pub rect64: Rect64,
    /// Group key of the LOD-expanded parent that spawned this block (`None` for `1x` base blocks).
    pub lod_group: Option<LodGroupKey>,
    /// Group key owned by this block when it was expanded by LOD (`None` for leaves or `1x` dirs).
    pub own_group: Option<LodGroupKey>,
}

impl LodBlock {
    #[must_use]
    pub fn from_base(block: Block) -> Self {
        Self {
            block,
            rect64: Rect64::from_rect(block.rect),
            lod_group: None,
            own_group: None,
        }
    }
}

/// High-precision hit test in `1x` `f64` canvas-local coordinates.
#[must_use]
pub fn hit_lod(blocks: &[LodBlock], x: f64, y: f64) -> Option<LodBlock> {
    blocks
        .iter()
        .rev()
        .find(|b| b.rect64.contains_point(x, y))
        .copied()
}

#[derive(Clone, Copy)]
struct PendingLod {
    index: usize,
    visible_screen_area: f64,
    weight: u64,
    agg_nest: u8,
}

impl PartialEq for PendingLod {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}
impl Eq for PendingLod {}
impl PartialOrd for PendingLod {
    fn partial_cmp(&self, other: &Self) -> Option<Cmp> {
        Some(self.cmp(other))
    }
}
impl Ord for PendingLod {
    fn cmp(&self, other: &Self) -> Cmp {
        self.visible_screen_area
            .total_cmp(&other.visible_screen_area)
            .then_with(|| self.weight.cmp(&other.weight))
            .then_with(|| other.index.cmp(&self.index))
    }
}

fn is_live(v: &Index, id: Id) -> bool {
    id != Id::NONE && (id.0 as usize) < v.slots() && v.live(id)
}

fn seed_lod_queue(
    v: &Index,
    base: &[Block],
    viewport_canvas: Rect64,
    zoom: f64,
) -> (BinaryHeap<PendingLod>, HashMap<Id, HashSet<Id>>) {
    let mut heap = BinaryHeap::new();
    let mut agg_parents = HashSet::new();
    let min_f64 = f64::from(MIN);
    for (idx, b) in base.iter().enumerate() {
        let r64 = Rect64::from_rect(b.rect);
        if b.expanded
            || b.weight == 0
            || !is_live(v, b.id)
            || !v.is_dir(b.id)
            || !r64.intersects(viewport_canvas)
        {
            continue;
        }
        if r64.width() * zoom < min_f64 || r64.height() * zoom < min_f64 {
            continue;
        }
        if b.aggregate {
            agg_parents.insert(b.id);
        }
        heap.push(PendingLod {
            index: idx,
            visible_screen_area: r64.intersect(viewport_canvas).area() * zoom * zoom,
            weight: b.weight,
            agg_nest: 0,
        });
    }

    let mut explicit_by_parent: HashMap<Id, HashSet<Id>> = HashMap::new();
    if !agg_parents.is_empty() {
        for b in base {
            if !b.aggregate && is_live(v, b.id) {
                let p = v.parent(b.id);
                if agg_parents.contains(&p) {
                    explicit_by_parent.entry(p).or_default().insert(b.id);
                }
            }
        }
    }
    (heap, explicit_by_parent)
}

#[derive(Clone, Copy)]
struct AggTarget<'a> {
    parent: Id,
    tail_weight: u64,
    metric: Metric,
    inner_screen: Rect,
    limit: usize,
    excluded: Option<&'a HashSet<Id>>,
}

/// Locally subdivide unexpanded directories and aggregate tail blocks whose `1x` `f64` canvas
/// rects intersect `viewport_canvas` at zoom factor `zoom > 1.02`.
///
/// Every newly generated child stays strictly inside its parent's invariant `Rect64` and records
/// its parent [`LodGroupKey`] for smooth enter/exit crossfade animations.
pub fn refine_for_viewport(
    v: &Index,
    base: &[Block],
    metric: Metric,
    viewport_canvas: Rect64,
    zoom: f64,
    order: &mut Ordering,
) -> Vec<LodBlock> {
    if zoom <= 1.02 || base.is_empty() || !viewport_canvas.is_positive() {
        return base.iter().copied().map(LodBlock::from_base).collect();
    }
    let (mut heap, mut explicit_by_parent) = seed_lod_queue(v, base, viewport_canvas, zoom);
    let mut blocks: Vec<LodBlock> = base.iter().copied().map(LodBlock::from_base).collect();
    if heap.is_empty() {
        return blocks;
    }

    let max_blocks = blocks.len() + LOD_EXTRA_LIMIT;
    let inv_zoom = 1.0 / zoom;
    let mut scratch = Vec::new();

    while let Some(top) = heap.pop() {
        if blocks.len() >= max_blocks {
            break;
        }
        let parent = blocks[top.index];
        let b = parent.block;
        let Some((full_screen, mut inner_screen)) = screen_inner_for(v, parent, zoom) else {
            continue;
        };
        let budget = max_blocks - blocks.len();
        let mut list = build_child_items(
            v,
            b,
            metric,
            inner_screen,
            budget,
            explicit_by_parent.get(&b.id),
            order,
        );
        if !list.iter().any(|it| !it.aggregate) {
            continue;
        }
        if list.len() == 1 && !list[0].aggregate && v.is_dir(list[0].id) {
            inner_screen = full_screen;
        }
        let layout_total = apply_visual_floor(&mut list, inner_screen, false);
        scratch.clear();
        squarify(inner_screen, layout_total, &list, &mut scratch);
        if !scratch.iter().any(|c| !c.aggregate) {
            continue;
        }
        let group: LodGroupKey = (b.id, b.aggregate, top.agg_nest);
        blocks[top.index].block.expanded = true;
        blocks[top.index].own_group = Some(group);
        let before = blocks.len();
        push_mapped_children(&mut blocks, parent.rect64, inv_zoom, group, &mut scratch);
        // Track newly explicit children of an expanded aggregate so nested tail aggregates never
        // duplicate already-revealed siblings.
        if b.aggregate || blocks[before..].iter().any(|child| child.block.aggregate) {
            let set = explicit_by_parent.entry(b.id).or_default();
            for child in blocks.iter().skip(before) {
                if !child.block.aggregate {
                    set.insert(child.block.id);
                }
            }
        }
        enqueue_visible_children(
            v,
            &blocks,
            before,
            viewport_canvas,
            zoom,
            top.agg_nest,
            &mut heap,
        );
    }
    blocks
}

fn screen_inner_for(v: &Index, parent: LodBlock, zoom: f64) -> Option<(Rect, Rect)> {
    let b = parent.block;
    if b.expanded || b.weight == 0 || !is_live(v, b.id) {
        return None;
    }
    let sw = (parent.rect64.width() * zoom).min(1e7) as f32;
    let sh = (parent.rect64.height() * zoom).min(1e7) as f32;
    let full = Rect::from_min_size(Pos2::ZERO, vec2(sw, sh));
    if !drawable(full) {
        return None;
    }
    let inset = if full.width() >= 96. && full.height() >= 56. {
        0.5
    } else {
        0.0
    };
    let inner = full.shrink(inset);
    Some((full, if drawable(inner) { inner } else { full }))
}

fn build_child_items(
    v: &Index,
    b: Block,
    metric: Metric,
    inner_screen: Rect,
    budget: usize,
    excluded: Option<&HashSet<Id>>,
    order: &mut Ordering,
) -> Vec<Item> {
    if b.aggregate {
        return aggregate_items(
            v,
            AggTarget {
                parent: b.id,
                tail_weight: b.weight,
                metric,
                inner_screen,
                limit: budget,
                excluded,
            },
            order,
        );
    }
    let upper = metric.upper(v, b.id);
    if f64::from(inner_screen.area()) * upper as f64 / (b.weight as f64) < f64::from(MIN * MIN) {
        return Vec::new();
    }
    let min_bytes =
        (f64::from(MIN * MIN) * b.weight as f64 / f64::from(inner_screen.area())).ceil() as u64;
    items(
        v,
        b.id,
        metric,
        order.children(v, b.id, metric, min_bytes),
        inner_screen,
        budget,
        false,
    )
}

fn push_mapped_children(
    blocks: &mut Vec<LodBlock>,
    parent_rect: Rect64,
    inv_zoom: f64,
    group: LodGroupKey,
    scratch: &mut Vec<Block>,
) {
    for mut child in scratch.drain(..) {
        let r64 = Rect64 {
            min_x: (parent_rect.min_x + f64::from(child.rect.min.x) * inv_zoom)
                .clamp(parent_rect.min_x, parent_rect.max_x),
            min_y: (parent_rect.min_y + f64::from(child.rect.min.y) * inv_zoom)
                .clamp(parent_rect.min_y, parent_rect.max_y),
            max_x: (parent_rect.min_x + f64::from(child.rect.max.x) * inv_zoom)
                .clamp(parent_rect.min_x, parent_rect.max_x),
            max_y: (parent_rect.min_y + f64::from(child.rect.max.y) * inv_zoom)
                .clamp(parent_rect.min_y, parent_rect.max_y),
        };
        if r64.is_positive() {
            child.rect = r64.to_rect();
            blocks.push(LodBlock {
                block: child,
                rect64: r64,
                lod_group: Some(group),
                own_group: None,
            });
        }
    }
}

fn enqueue_visible_children(
    v: &Index,
    blocks: &[LodBlock],
    start: usize,
    viewport_canvas: Rect64,
    zoom: f64,
    parent_agg_nest: u8,
    heap: &mut BinaryHeap<PendingLod>,
) {
    let min_f64 = f64::from(MIN);
    for (idx, child) in blocks.iter().enumerate().skip(start) {
        let b = child.block;
        let can_recurse = if b.aggregate {
            parent_agg_nest < MAX_AGG_NEST && v.is_dir(b.id)
        } else {
            v.is_dir(b.id)
        };
        if can_recurse
            && child.rect64.intersects(viewport_canvas)
            && child.rect64.width() * zoom >= min_f64
            && child.rect64.height() * zoom >= min_f64
        {
            heap.push(PendingLod {
                index: idx,
                visible_screen_area: child.rect64.intersect(viewport_canvas).area() * zoom * zoom,
                weight: b.weight,
                agg_nest: if b.aggregate {
                    parent_agg_nest.saturating_add(1)
                } else {
                    0
                },
            });
        }
    }
}

fn aggregate_items(v: &Index, target: AggTarget<'_>, order: &mut Ordering) -> Vec<Item> {
    if target.tail_weight == 0 || target.limit == 0 {
        return Vec::new();
    }
    let area = f64::from(target.inner_screen.area());
    let min_bytes = (f64::from(MIN * MIN) * target.tail_weight as f64 / area).ceil() as u64;
    let sorted = order.children(v, target.parent, target.metric, min_bytes);
    let mut left = target.tail_weight;
    let mut out = Vec::new();
    for &id in sorted {
        if target.excluded.is_some_and(|set| set.contains(&id)) {
            continue;
        }
        let weight = target.metric.bytes(v, id);
        if weight == 0
            || out.len() + 1 >= target.limit
            || area * weight as f64 / (target.tail_weight as f64) < f64::from(MIN * MIN)
        {
            break;
        }
        left = left.saturating_sub(weight);
        out.push(Item {
            id,
            weight,
            layout_weight: weight as f64,
            aggregate: false,
        });
    }
    if left > 0
        && target.inner_screen.width() >= 32.
        && target.inner_screen.height() >= 24.
        && out.len() + 1 < target.limit
    {
        let cap = RESCUE_LIMIT.min(target.limit.saturating_sub(out.len()));
        if let Some(small) = rescue_unshown_tail(v, &target, &out, cap) {
            let rescued_bytes: u64 = small.iter().map(|x| x.weight).sum();
            out.extend(small);
            left = left.saturating_sub(rescued_bytes);
        }
    }
    if out.is_empty() {
        return out;
    }
    if left > 0 {
        let at = out.partition_point(|x| x.weight >= left);
        out.insert(
            at,
            Item {
                id: target.parent,
                weight: left,
                layout_weight: left as f64,
                aggregate: true,
            },
        );
    }
    out
}

fn rescue_unshown_tail(
    v: &Index,
    target: &AggTarget<'_>,
    included: &[Item],
    max_rescue: usize,
) -> Option<Vec<Item>> {
    if max_rescue == 0 {
        return None;
    }
    let cutoff = included.last().map_or(u64::MAX, |x| x.weight);
    let mut small = Vec::new();
    for id in v.children(target.parent) {
        if target.excluded.is_some_and(|set| set.contains(&id)) {
            continue;
        }
        let weight = target.metric.bytes(v, id);
        if weight == 0 || weight > cutoff {
            continue;
        }
        if included.iter().any(|x| x.id == id) {
            continue;
        }
        if small.len() >= max_rescue {
            return None;
        }
        small.push(Item {
            id,
            weight,
            layout_weight: weight as f64,
            aggregate: false,
        });
    }
    if small.is_empty() {
        return None;
    }
    small.sort_unstable_by_key(|a| std::cmp::Reverse(a.weight));
    Some(small)
}
