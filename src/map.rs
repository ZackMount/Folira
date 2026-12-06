use crate::disk::{Metric, Ordering};
use egui::Rect;
use fs_index::{EntryId as Id, VolumeIndex as Index};
use std::{cmp::Ordering as Cmp, collections::BinaryHeap};

const MIN: f32 = 2.;
const LIMIT: usize = 8192;

#[derive(Clone, Copy, Debug)]
pub struct Block {
    pub id: Id,
    pub rect: Rect,
    pub aggregate: bool,
    pub expanded: bool,
    pub weight: u64,
}
fn drawable(r: Rect) -> bool {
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
struct Item {
    id: Id,
    weight: u64,
    aggregate: bool,
}
// Keep the tail's exact area. Its rectangle represents the containing directory.
fn items(v: &Index, parent: Id, metric: Metric, ids: &[Id], area: f64, limit: usize) -> Vec<Item> {
    let total = metric.bytes(v, parent);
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
            aggregate: false,
        });
    }
    if left > 0 {
        let at = out.partition_point(|x| x.weight >= left);
        out.insert(
            at,
            Item {
                id: parent,
                weight: left,
                aggregate: true,
            },
        );
    }
    out
}
fn squarify(mut r: Rect, mut remaining: u64, mut items: &[Item], out: &mut Vec<Block>) {
    while drawable(r) && !items.is_empty() {
        let side = f64::from(r.width().min(r.height()));
        let scale = f64::from(r.area()) / remaining as f64;
        let largest = items[0].weight as f64 * scale;
        let mut sum = items[0].weight;
        let mut count = 1;
        let mut score = worst(side, largest, largest, largest);
        for item in &items[1..] {
            let next = sum + item.weight;
            let candidate = worst(
                side,
                next as f64 * scale,
                largest,
                item.weight as f64 * scale,
            );
            if candidate > score {
                break;
            }
            score = candidate;
            sum = next;
            count += 1;
        }
        let vertical = r.width() >= r.height();
        let (mut row, unused) = strip(r, (sum as f64 / remaining as f64) as f32);
        let mut left = sum;
        for item in &items[..count] {
            let (rect, tail) = cell(row, vertical, (item.weight as f64 / left as f64) as f32);
            row = tail;
            left -= item.weight;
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
        remaining -= sum;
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

pub fn layout(v: &Index, root: Id, metric: Metric, rect: Rect, order: &mut Ordering) -> Vec<Block> {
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
        if !drawable(inner)
            || f64::from(inner.area()) * metric.upper(v, b.id) as f64 / (b.weight as f64)
                < f64::from(MIN * MIN)
        {
            continue;
        }
        let list = items(
            v,
            b.id,
            metric,
            order.children(
                v,
                b.id,
                metric,
                (f64::from(MIN * MIN) * b.weight as f64 / f64::from(inner.area())).ceil() as u64,
            ),
            inner.area().into(),
            LIMIT - blocks.len(),
        );
        // A single directory occupying the entire parent needs no second gutter.
        let skipped = list.len() == 1 && !list[0].aggregate && v.is_dir(list[0].id);
        if skipped {
            inner = b.rect;
        }
        let child_depth = if b.id == root || skipped || inset == 0. {
            top.inset_depth
        } else {
            top.inset_depth.saturating_add(1)
        };
        let before = blocks.len();
        squarify(inner, b.weight, &list, &mut blocks);
        if blocks.len() > before {
            blocks[top.index].expanded = true;
            for (idx, child) in blocks.iter().enumerate().skip(before) {
                if !child.aggregate && v.is_dir(child.id) {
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
pub fn hit(blocks: &[Block], pos: egui::Pos2) -> Option<Block> {
    blocks.iter().rev().find(|b| b.rect.contains(pos)).copied()
}

#[cfg(test)]
mod tests;
