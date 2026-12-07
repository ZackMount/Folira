use super::{Axis, Node, Tiles};
use egui::{Pos2, Rect, pos2};
use std::hash::Hash;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavDir {
    Up,
    Down,
    Left,
    Right,
}

impl<P: Copy + Eq> Node<P> {
    fn layout_rects(&self, bounds: Rect, hidden: &[P], out: &mut Vec<(P, Rect)>) {
        match self {
            Self::Tabs { items, active, .. } => {
                if let Some(shown) = std::iter::once(active)
                    .chain(items.iter())
                    .copied()
                    .find(|p| !hidden.contains(p))
                {
                    out.push((shown, bounds));
                }
            }
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let has_a = first.visible(hidden).is_some();
                let has_b = second.visible(hidden).is_some();
                match (has_a, has_b) {
                    (false, false) => {}
                    (true, false) => first.layout_rects(bounds, hidden, out),
                    (false, true) => second.layout_rects(bounds, hidden, out),
                    (true, true) => {
                        let (a, b) = match axis {
                            Axis::Across => {
                                let x = bounds.left() + bounds.width() * *ratio;
                                bounds.split_left_right_at_x(x)
                            }
                            Axis::Down => {
                                let y = bounds.top() + bounds.height() * *ratio;
                                bounds.split_top_bottom_at_y(y)
                            }
                        };
                        first.layout_rects(a, hidden, out);
                        second.layout_rects(b, hidden, out);
                    }
                }
            }
        }
    }

    /// Resize the innermost split ancestor along `axis` that contains `target`.
    fn resize_axis(&mut self, target: P, axis: Axis, delta: f32, hidden: &[P]) -> bool {
        let Self::Split {
            axis: split_axis,
            ratio,
            first,
            second,
        } = self
        else {
            return false;
        };
        let in_first = first.contains(target);
        let in_second = second.contains(target);
        if !in_first && !in_second {
            return false;
        }
        let child_changed = if in_first {
            first.resize_axis(target, axis, delta, hidden)
        } else {
            second.resize_axis(target, axis, delta, hidden)
        };
        if child_changed {
            return true;
        }
        if *split_axis == axis
            && first.visible(hidden).is_some()
            && second.visible(hidden).is_some()
        {
            let next = (*ratio + delta).clamp(0.15, 0.85);
            if (next - *ratio).abs() > 1e-4 {
                *ratio = next;
                return true;
            }
        }
        false
    }

    fn cycle_tab_in(&mut self, target: P, reverse: bool, hidden: &[P]) -> Option<P> {
        match self {
            Self::Tabs { items, active, .. } if items.contains(&target) => {
                let visible: Vec<P> = items
                    .iter()
                    .copied()
                    .filter(|p| !hidden.contains(p))
                    .collect();
                if visible.len() <= 1 {
                    return None;
                }
                let pos = visible.iter().position(|&p| p == *active).unwrap_or(0);
                let next = if reverse {
                    (pos + visible.len() - 1) % visible.len()
                } else {
                    (pos + 1) % visible.len()
                };
                *active = visible[next];
                Some(*active)
            }
            Self::Tabs { .. } => None,
            Self::Split { first, second, .. } => first
                .cycle_tab_in(target, reverse, hidden)
                .or_else(|| second.cycle_tab_in(target, reverse, hidden)),
        }
    }
}

fn spatial_score(cur: Rect, cand: Rect, dir: NavDir) -> Option<(f32, f32, f32)> {
    const EPS: f32 = 1e-4;
    let (primary_gap, overlap, perp_dist) = match dir {
        NavDir::Right => {
            if cand.left() < cur.right() - EPS {
                return None;
            }
            let gap = (cand.left() - cur.right()).max(0.);
            let ov = (cur.bottom().min(cand.bottom()) - cur.top().max(cand.top())).max(0.);
            (gap, ov, (cand.center().y - cur.center().y).abs())
        }
        NavDir::Left => {
            if cand.right() > cur.left() + EPS {
                return None;
            }
            let gap = (cur.left() - cand.right()).max(0.);
            let ov = (cur.bottom().min(cand.bottom()) - cur.top().max(cand.top())).max(0.);
            (gap, ov, (cand.center().y - cur.center().y).abs())
        }
        NavDir::Down => {
            if cand.top() < cur.bottom() - EPS {
                return None;
            }
            let gap = (cand.top() - cur.bottom()).max(0.);
            let ov = (cur.right().min(cand.right()) - cur.left().max(cand.left())).max(0.);
            (gap, ov, (cand.center().x - cur.center().x).abs())
        }
        NavDir::Up => {
            if cand.bottom() > cur.top() + EPS {
                return None;
            }
            let gap = (cur.top() - cand.bottom()).max(0.);
            let ov = (cur.right().min(cand.right()) - cur.left().max(cand.left())).max(0.);
            (gap, ov, (cand.center().x - cur.center().x).abs())
        }
    };
    let overlap_rank = if overlap > EPS { 0. } else { 1. };
    Some((primary_gap, overlap_rank, perp_dist))
}

impl<P: Copy + Eq + Hash> Tiles<P> {
    /// Move focus spatially to the nearest visible docked tile in `dir`.
    pub fn focus_direction(&mut self, dir: NavDir) -> Option<P> {
        if self.maximized() {
            return None;
        }
        let focused = self.focused()?;
        let hidden: Vec<_> = self.windows.iter().map(|w| w.panel).collect();
        let mut placed = Vec::new();
        if let Some(root) = &self.spaces[self.current].root {
            root.layout_rects(
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                &hidden,
                &mut placed,
            );
        }
        let cur_rect = placed
            .iter()
            .find_map(|&(p, r)| (p == focused).then_some(r))?;
        let prev = self.prev_focus;
        let best = placed
            .iter()
            .filter(|&&(p, _)| p != focused)
            .filter_map(|&(p, r)| {
                spatial_score(cur_rect, r, dir).map(|(gap, ov, dist)| {
                    // When multiple immediate overlapping neighbors share an edge (e.g. Inspector
                    // bordering both Extensions and Treemap), return to the one we just came from.
                    let hist = if gap <= 1e-4 && ov == 0. && prev == Some(p) {
                        0.
                    } else {
                        1.
                    };
                    (p, (gap, ov, hist, dist))
                })
            })
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(p, _)| p)?;
        self.focus(best);
        Some(best)
    }

    /// Nudge the split divider adjacent to the focused tile along `dir` by `step` (`0.0..1.0`).
    pub fn resize_focused(&mut self, dir: NavDir, step: f32) -> bool {
        if self.maximized() {
            return false;
        }
        let Some(focused) = self.focused() else {
            return false;
        };
        let hidden: Vec<_> = self.windows.iter().map(|w| w.panel).collect();
        let (axis, delta) = match dir {
            NavDir::Right => (Axis::Across, step.abs()),
            NavDir::Left => (Axis::Across, -step.abs()),
            NavDir::Down => (Axis::Down, step.abs()),
            NavDir::Up => (Axis::Down, -step.abs()),
        };
        let Some(root) = self.spaces[self.current].root.as_mut() else {
            return false;
        };
        let changed = root.resize_axis(focused, axis, delta, &hidden);
        if changed {
            self.layout_animate = true;
        }
        changed
    }

    /// Cycle tabs inside the currently focused multi-tab tile, if it has more than one tab.
    pub fn cycle_tab(&mut self, reverse: bool) -> Option<P> {
        let focused = self.focused()?;
        let hidden: Vec<_> = self.windows.iter().map(|w| w.panel).collect();
        let next = self.spaces[self.current]
            .root
            .as_mut()?
            .cycle_tab_in(focused, reverse, &hidden)?;
        self.spaces[self.current].focus = Some(next);
        if self.spaces[self.current].max.is_some() {
            self.spaces[self.current].max = Some(next);
        }
        Some(next)
    }
}
