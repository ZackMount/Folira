pub(crate) mod lod;
pub use lod::{LodBlock, LodGroupKey, Rect64, hit_lod, refine_for_viewport};

use crate::disk::{Metric, Ordering};
use egui::Rect;
use fs_index::{EntryId as Id, VolumeIndex as Index};
use std::{cmp::Ordering as Cmp, collections::BinaryHeap};

pub(super) const MIN: f32 = 2.;
const LIMIT: usize = 8192;
pub(super) const RESCUE_LIMIT: usize = 12;

#[derive(Clone, Copy, Debug)]
pub struct Block {
    pub id: Id,
    pub rect: Rect,
    pub aggregate: bool,
    pub expanded: bool,
    pub weight: u64,
}
pub(super) fn drawable(r: Rect) -> bool {
    r.width() >= MIN && r.height() >= MIN
}
fn worst(side: f64, sum: f64, large: f64, small: f64) -> f64 {
    let ratio = sum * sum / (side * side);
    (large / ratio).max(ratio / small)
}
fn strip(r: Rect, fraction: f32) -> (Rect, Rect) {
    if r.width() >= r.height() {
        r.split_left_right_at_fraction(fraction)
    } else {
        r.split_top_bottom_at_fraction(fraction)
    }
}
fn cell(r: Rect, vertical: bool, fraction: f32) -> (Rect, Rect) {
    if vertical {
        r.split_top_bottom_at_fraction(fraction)
    } else {
        r.split_left_right_at_fraction(fraction)
    }
}
#[derive(Clone, Copy)]
pub(super) struct Item {
    pub(super) id: Id,
    pub(super) weight: u64,
    pub(super) layout_weight: f64,
    pub(super) aggregate: bool,
}

fn rescue_small_children(
    v: &Index,
    parent: Id,
    metric: Metric,
    included: &[Item],
    max_rescue: usize,
) -> Option<Vec<Item>> {
    if max_rescue == 0 {
        return None;
    }
    let cutoff = included.last().map_or(u64::MAX, |x| x.weight);
    let mut small = Vec::new();
    for id in v.children(parent) {
        let weight = metric.bytes(v, id);
        if weight == 0 || weight > cutoff {
            continue;
        }
        if weight == cutoff
            && included
                .iter()
                .rev()
                .take_while(|x| x.weight == cutoff)
                .any(|x| x.id == id)
        {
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

/// Keep the tail's exact byte weight while rescuing small individual siblings when a huge file
/// coexists with a modest number of tiny files/folders so users can still find and click them.
pub(super) fn items(
    v: &Index,
    parent: Id,
    metric: Metric,
    ids: &[Id],
    inner: Rect,
    limit: usize,
    is_root: bool,
) -> Vec<Item> {
    let total = metric.bytes(v, parent);
    let area = f64::from(inner.area());
    let mut left = total;
    let mut out = Vec::new();
    for &id in ids {
        let weight = metric.bytes(v, id);
        if out.len() + 1 >= limit || area * weight as f64 / (total as f64) < f64::from(MIN * MIN) {
            break;
        }
        left -= weight;
        out.push(Item {
            id,
            weight,
            layout_weight: weight as f64,
            aggregate: false,
        });
    }
    if left > 0 {
        let can_rescue = (is_root || (inner.width() >= 96. && inner.height() >= 64.))
            && inner.width() >= 32.
            && inner.height() >= 24.
            && out.len() + 1 < limit;
        let rescued = can_rescue.then(|| {
            let cap = RESCUE_LIMIT.min(limit.saturating_sub(out.len()));
            rescue_small_children(v, parent, metric, &out, cap)
        });
        if let Some(Some(small)) = rescued {
            let rescued_bytes: u64 = small.iter().map(|x| x.weight).sum();
            out.extend(small);
            left = left.saturating_sub(rescued_bytes);
        }
    }
    if left > 0 {
        let at = out.partition_point(|x| x.weight >= left);
        out.insert(
            at,
            Item {
                id: parent,
                weight: left,
                layout_weight: left as f64,
                aggregate: true,
            },
        );
    }
    out
}

/// Guarantee a minimum visible visual share when extreme size ratios (e.g. a multi-GB video
/// beside KB-sized files) would otherwise crush tiny items below 2 px and make them vanish.
/// Normal size ratios stay 100% untouched (`layout_weight == weight as f64`).
pub(super) fn apply_visual_floor(items: &mut [Item], inner: Rect, is_root: bool) -> f64 {
    let total: f64 = items.iter().map(|x| x.layout_weight).sum();
    let eligible = is_root || (inner.width() >= 96. && inner.height() >= 64.);
    if !eligible || items.len() < 2 || inner.width() < 24. || inner.height() < 24. || total <= 0. {
        return total;
    }
    let area = f64::from(inner.area());
    let short = f64::from(inner.width().min(inner.height()));
    let long = f64::from(inner.width().max(inner.height()));
    let min_strip = if is_root || area >= 40_000. {
        8.0_f64.min(long * 0.08).max(f64::from(MIN) + 1.0)
    } else {
        4.5_f64.min(long * 0.10).max(f64::from(MIN) + 0.5)
    };
    let tail_strip_area = (short * min_strip).min(area * 0.08);
    let min_cell_area = (min_strip * min_strip).min(area * 0.02);

    // 1. Detect a starved tail immediately following a dominant block whose remaining strip
    //    thickness would fall below `min_strip` (e.g. 10 GB + 4 KB).
    let mut split = None;
    let mut suffix_w = 0.0_f64;
    for i in (1..items.len()).rev() {
        suffix_w += items[i].layout_weight;
        let suffix_area = area * (suffix_w / total);
        let prev_area = area * (items[i - 1].layout_weight / total);
        if prev_area >= tail_strip_area && suffix_area < tail_strip_area {
            split = Some(i);
            break;
        }
    }
    if let Some(split_idx) = split {
        let k = items.len() - split_idx;
        let target_area = tail_strip_area
            .max(k as f64 * min_cell_area)
            .min(area * 0.14);
        let frac = (target_area / area).clamp(0.001, 0.14);
        let prefix_w: f64 = items[..split_idx].iter().map(|x| x.layout_weight).sum();
        let target_tail_w = prefix_w * (frac / (1.0 - frac));
        let real_tail_w: f64 = items[split_idx..].iter().map(|x| x.layout_weight).sum();
        let cap_w = items[split_idx - 1].layout_weight;
        for item in &mut items[split_idx..] {
            let rel = if real_tail_w > 0. {
                item.layout_weight / real_tail_w
            } else {
                1.0 / k as f64
            };
            let blended = (0.65 / k as f64 + 0.35 * rel) * target_tail_w;
            item.layout_weight = blended.max(item.layout_weight).min(cap_w);
        }
        return items.iter().map(|x| x.layout_weight).sum();
    }

    // 2. Otherwise lift any individual tail items whose cell area would fall below `min_cell_area`.
    let Some(first_tiny) = items
        .iter()
        .position(|x| area * (x.layout_weight / total) < min_cell_area)
    else {
        return total;
    };
    if first_tiny == 0 {
        return total;
    }
    let k = items.len() - first_tiny;
    let max_tiny_area = (k as f64 * min_cell_area).min(area * 0.14);
    let per_item_area = max_tiny_area / k as f64;
    let frac = (max_tiny_area / area).clamp(0.001, 0.14);
    let prefix_w: f64 = items[..first_tiny].iter().map(|x| x.layout_weight).sum();
    let floor_w = (prefix_w * (frac / (1.0 - frac)) / k as f64)
        .max(total * (per_item_area / area))
        .min(items[first_tiny - 1].layout_weight);
    for item in &mut items[first_tiny..] {
        item.layout_weight = item.layout_weight.max(floor_w);
    }
    items.iter().map(|x| x.layout_weight).sum()
}

pub(super) fn squarify(mut r: Rect, mut remaining: f64, mut items: &[Item], out: &mut Vec<Block>) {
    while drawable(r) && !items.is_empty() && remaining > 0. {
        let side = f64::from(r.width().min(r.height()));
        let scale = f64::from(r.area()) / remaining;
        let largest = items[0].layout_weight * scale;
        let mut sum = items[0].layout_weight;
        let mut count = 1;
        let mut score = worst(side, largest, largest, largest);
        for item in &items[1..] {
            let next = sum + item.layout_weight;
            let candidate = worst(side, next * scale, largest, item.layout_weight * scale);
            if candidate > score {
                break;
            }
            score = candidate;
            sum = next;
            count += 1;
        }
        let vertical = r.width() >= r.height();
        let (mut row, unused) = if count == items.len() {
            (r, Rect::NOTHING)
        } else {
            strip(r, (sum / remaining).clamp(0., 1.) as f32)
        };
        let mut left = sum;
        for (idx, item) in items[..count].iter().enumerate() {
            let (rect, tail) = if idx + 1 == count {
                (row, Rect::NOTHING)
            } else {
                cell(
                    row,
                    vertical,
                    (item.layout_weight / left).clamp(0., 1.) as f32,
                )
            };
            row = tail;
            left -= item.layout_weight;
            if drawable(rect) {
                out.push(Block {
                    id: item.id,
                    rect,
                    weight: item.weight,
                    aggregate: item.aggregate,
                    expanded: false,
                });
            }
        }
        items = &items[count..];
        remaining = (remaining - sum).max(0.);
        r = unused;
    }
}

#[derive(Clone, Copy)]
struct Pending {
    index: usize,
    area: f32,
    weight: u64,
    inset_depth: u8,
}
impl PartialEq for Pending {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}
impl Eq for Pending {}
impl PartialOrd for Pending {
    fn partial_cmp(&self, other: &Self) -> Option<Cmp> {
        Some(self.cmp(other))
    }
}
impl Ord for Pending {
    fn cmp(&self, other: &Self) -> Cmp {
        self.area
            .total_cmp(&other.area)
            .then_with(|| self.weight.cmp(&other.weight))
            .then_with(|| other.index.cmp(&self.index))
    }
}

// The selection can be far below the normal cutoff. Take its real weight out
// of the aggregate, keeping both the block budget and the parent total intact.
fn reveal_child(list: &mut Vec<Item>, limit: usize, id: Id, weight: u64) {
    if list.iter().any(|item| item.id == id) {
        return;
    }
    let Some(group) = list.iter().position(|item| item.aggregate) else {
        return;
    };
    // A full layout already has a drawable slot at the cutoff. Reuse its footprint
    // so selecting two tiny siblings never reshuffles the entire chart.
    if list.len() == limit
        && let Some(slot) = list.iter().rposition(|it| !it.aggregate)
    {
        list[group].weight = list[group].weight - weight + list[slot].weight;
        list[slot].id = id;
        list[slot].weight = weight;
        return;
    }
    let mut tail = list.remove(group);
    tail.weight -= weight;
    tail.layout_weight = tail.weight as f64;
    for item in [
        tail,
        Item {
            id,
            weight,
            layout_weight: weight as f64,
            aggregate: false,
        },
    ] {
        if item.weight != 0 {
            let i = list.partition_point(|other| other.weight >= item.weight);
            list.insert(i, item);
        }
    }
}

// A final strip can fall below MIN even after its area passed the cutoff.
// Keep the existing geometry. Exchange at most two drawable slots so the
// target and the remaining tail still account for the entire directory.
fn retain_clipped_target(blocks: &mut [Block], parent: Id, total: u64, target: Id, weight: u64) {
    if blocks.len() < 2 {
        return;
    }
    if !blocks.iter().any(|b| b.id == target && !b.aggregate) {
        let slot = blocks
            .iter_mut()
            .rev()
            .find(|b| !b.aggregate)
            .expect("only one aggregate per directory");
        slot.id = target;
        slot.weight = weight;
    }
    let tail = blocks
        .iter()
        .position(|b| b.aggregate)
        .or_else(|| blocks.iter().rposition(|b| b.id != target))
        .expect("at least one sibling");
    let others = blocks
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != tail)
        .map(|(_, b)| b.weight)
        .sum::<u64>();
    blocks[tail].id = parent;
    blocks[tail].weight = total - others;
    blocks[tail].aggregate = true;
}

#[cfg(test)]
pub fn layout(v: &Index, root: Id, metric: Metric, rect: Rect, order: &mut Ordering) -> Vec<Block> {
    layout_for(v, root, metric, rect, order, None)
}

pub fn layout_for(
    v: &Index,
    root: Id,
    metric: Metric,
    rect: Rect,
    order: &mut Ordering,
    reveal: Option<Id>,
) -> Vec<Block> {
    let total = metric.bytes(v, root);
    if !drawable(rect) || total == 0 {
        return vec![];
    }
    let mut blocks = vec![Block {
        id: root,
        rect,
        aggregate: false,
        expanded: false,
        weight: total,
    }];
    // Always subdivide the largest-area directory first so the block budget prioritizes
    // visually significant regions rather than small early siblings.
    let mut heap = BinaryHeap::new();
    if v.is_dir(root) {
        heap.push(Pending {
            index: 0,
            area: rect.area(),
            weight: total,
            inset_depth: 0,
        });
    }
    while let Some(top) = heap.pop() {
        if blocks.len() >= LIMIT {
            break;
        }
        let b = blocks[top.index];
        // Reserve a tight 1 px gutter on the first real split and at most 0.5 px on one
        // major nested split; deeper folders divide tightly without accumulating grey rivers.
        let inset = if b.id == root {
            0.
        } else if top.inset_depth == 0 {
            1.
        } else if top.inset_depth == 1 && b.rect.width() >= 120. && b.rect.height() >= 72. {
            0.5
        } else {
            0.
        };
        let mut inner = b.rect.shrink(inset);
        let is_root = b.id == root;
        if !drawable(inner)
            || ((!is_root || reveal.is_none())
                && f64::from(inner.area()) * metric.upper(v, b.id) as f64 / (b.weight as f64)
                    < f64::from(MIN * MIN))
        {
            continue;
        }
        let mut list = items(
            v,
            b.id,
            metric,
            order.children(
                v,
                b.id,
                metric,
                (f64::from(MIN * MIN) * b.weight as f64 / f64::from(inner.area())).ceil() as u64,
            ),
            inner,
            LIMIT - blocks.len(),
            is_root,
        );
        if is_root && let Some(id) = reveal {
            reveal_child(&mut list, LIMIT - blocks.len(), id, metric.bytes(v, id));
        }
        // A single directory occupying the entire parent needs no second gutter.
        let skipped = list.len() == 1 && !list[0].aggregate && v.is_dir(list[0].id);
        if skipped {
            inner = b.rect;
        }
        let child_depth = if is_root || skipped || inset == 0. {
            top.inset_depth
        } else {
            top.inset_depth.saturating_add(1)
        };
        let layout_total = apply_visual_floor(&mut list, inner, is_root);
        let before = blocks.len();
        squarify(inner, layout_total, &list, &mut blocks);
        if is_root
            && blocks.len() - before < list.len()
            && let Some(id) = reveal
        {
            retain_clipped_target(&mut blocks[before..], root, total, id, metric.bytes(v, id));
        }
        if blocks.len() > before {
            blocks[top.index].expanded = true;
            for (idx, child) in blocks.iter().enumerate().skip(before) {
                // An inset can only decrease the area. Reject guaranteed leaves before heap insertion.
                if !child.aggregate
                    && v.is_dir(child.id)
                    && f64::from(child.rect.area()) * metric.upper(v, child.id) as f64
                        >= f64::from(MIN * MIN) * child.weight as f64
                {
                    heap.push(Pending {
                        index: idx,
                        area: child.rect.area(),
                        weight: child.weight,
                        inset_depth: child_depth,
                    });
                }
            }
        }
    }
    blocks
}
#[cfg(test)]
pub fn hit(blocks: &[Block], pos: egui::Pos2) -> Option<Block> {
    blocks.iter().rev().find(|b| b.rect.contains(pos)).copied()
}

#[cfg(test)]
mod tests;
