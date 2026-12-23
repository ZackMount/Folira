//! A panel keeps its slot while detached so docking restores its split and tabs.
mod layouts;
mod nav;
mod stage;
pub use crate::components::NavDir;
use serde::{Deserialize, Serialize};
pub use stage::Labels;
use std::{collections::HashSet, hash::Hash};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    Across,
    Down,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
    Center,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TileId(pub u64);
pub use crate::motion::PageChange as WorkspaceTransition;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Node<P> {
    Tabs {
        #[serde(default)]
        id: TileId,
        items: Vec<P>,
        active: P,
    },
    Split {
        axis: Axis,
        ratio: f32,
        first: Box<Self>,
        second: Box<Self>,
    },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportedLayout<P> {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub preset: Option<u8>,
    pub root: Option<Node<P>>,
    pub focus: Option<P>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayoutBundle<P> {
    pub version: u32,
    pub layouts: Vec<ExportedLayout<P>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Space<P> {
    // Stable across edits and reordering, even for an empty workspace.
    // Its lifetime is the session, not the settings file.
    #[serde(skip)]
    key: u64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    preset: Option<u8>,
    root: Option<Node<P>>,
    focus: Option<P>,
    max: Option<P>,
}
impl<P: PartialEq> PartialEq for Space<P> {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.preset == other.preset
            && self.root == other.root
            && self.focus == other.focus
            && self.max == other.max
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Window<P> {
    pub panel: P,
    pub position: Option<[f32; 2]>,
    pub size: [f32; 2],
}
#[derive(Deserialize)]
struct Saved<P> {
    spaces: Vec<Space<P>>,
    current: usize,
    windows: Vec<Window<P>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "Saved<P>", bound(deserialize = "P: Deserialize<'de>"))]
pub struct Tiles<P> {
    spaces: Vec<Space<P>>,
    current: usize,
    pub(crate) windows: Vec<Window<P>>,
    #[serde(skip)]
    next: u64,
    #[serde(skip)]
    layout_animate: bool,
    #[serde(skip)]
    transition: Option<WorkspaceTransition>,
    #[serde(skip)]
    prev_focus: Option<P>,
}
impl<P: PartialEq> PartialEq for Tiles<P> {
    fn eq(&self, other: &Self) -> bool {
        self.spaces == other.spaces
            && self.current == other.current
            && self.windows == other.windows
    }
}
impl<P> Node<P> {
    fn visit_ids(&mut self, f: &mut impl FnMut(&mut TileId)) {
        match self {
            Self::Tabs { id, .. } => f(id),
            Self::Split { first, second, .. } => {
                first.visit_ids(f);
                second.visit_ids(f);
            }
        }
    }
}
impl<P> TryFrom<Saved<P>> for Tiles<P> {
    type Error = &'static str;
    fn try_from(mut saved: Saved<P>) -> Result<Self, Self::Error> {
        let mut seen = HashSet::new();
        let mut duplicate = false;
        for space in &mut saved.spaces {
            if let Some(root) = &mut space.root {
                root.visit_ids(&mut |id| {
                    if id.0 != 0 {
                        duplicate |= !seen.insert(id.0);
                    }
                });
            }
        }
        let max = seen.into_iter().max().unwrap_or(0);
        if duplicate || max > u64::MAX / 2 {
            return Err("invalid saved tile identities");
        }
        let mut tiles = Self {
            spaces: saved.spaces,
            current: saved.current,
            windows: saved.windows,
            next: max + 1,
            layout_animate: false,
            transition: None,
            prev_focus: None,
        };
        tiles.assign(false);
        Ok(tiles)
    }
}
impl<P> Tiles<P> {
    fn assign(&mut self, reset: bool) {
        for space in &mut self.spaces {
            if reset || space.key == 0 {
                space.key = self.next;
                self.next += 1;
            }
            if let Some(root) = &mut space.root {
                root.visit_ids(&mut |id| {
                    if reset || id.0 == 0 {
                        *id = TileId(self.next);
                        self.next += 1;
                    }
                });
            }
        }
    }
    pub fn reset(&mut self, mut fresh: Self) {
        fresh.next = self.next;
        fresh.assign(true);
        fresh.layout_animate = true;
        *self = fresh;
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent<P> {
    Maximize(P),
    Detach(P),
    Dock(P),
    Close(P),
}
impl<P: Copy + Eq> Node<P> {
    fn identity(&self, p: P) -> TileId {
        match self {
            Self::Tabs { id, .. } => *id,
            Self::Split { first, second, .. } => {
                if first.contains(p) {
                    first.identity(p)
                } else {
                    second.identity(p)
                }
            }
        }
    }
    pub fn tile(panel: P) -> Self {
        Self::Tabs {
            id: TileId::default(),
            items: vec![panel],
            active: panel,
        }
    }
    #[must_use]
    pub fn split(axis: Axis, ratio: f32, first: Self, second: Self) -> Self {
        Self::Split {
            axis,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }
    fn collect(&self, out: &mut Vec<P>) {
        match self {
            Self::Tabs { items, .. } => out.extend(items),
            Self::Split { first, second, .. } => {
                first.collect(out);
                second.collect(out);
            }
        }
    }
    fn contains(&self, p: P) -> bool {
        match self {
            Self::Tabs { items, .. } => items.contains(&p),
            Self::Split { first, second, .. } => first.contains(p) || second.contains(p),
        }
    }
    fn select(&mut self, p: P) -> bool {
        match self {
            Self::Tabs { items, active, .. } => {
                if items.contains(&p) {
                    *active = p;
                    true
                } else {
                    false
                }
            }
            Self::Split { first, second, .. } => first.select(p) || second.select(p),
        }
    }
    fn remove(self, p: P) -> Option<Self> {
        match self {
            Self::Tabs {
                id,
                mut items,
                active,
            } => {
                items.retain(|&x| x != p);
                let first = *items.first()?;
                Some(Self::Tabs {
                    id,
                    items,
                    active: if active == p { first } else { active },
                })
            }
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => match (first.remove(p), second.remove(p)) {
                (Some(a), Some(b)) => Some(Self::split(axis, ratio, a, b)),
                (a, b) => a.or(b),
            },
        }
    }
    fn insert(&mut self, p: P, target: P, side: Side) -> bool {
        match self {
            Self::Split { first, second, .. } => {
                first.insert(p, target, side) || second.insert(p, target, side)
            }
            Self::Tabs { items, active, .. } => {
                if !items.contains(&target) {
                    return false;
                }
                if side == Side::Center {
                    items.push(p);
                    *active = p;
                } else {
                    let old = std::mem::replace(self, Self::tile(p));
                    let axis = if matches!(side, Side::Left | Side::Right) {
                        Axis::Across
                    } else {
                        Axis::Down
                    };
                    let (a, b) = if matches!(side, Side::Left | Side::Top) {
                        (Self::tile(p), old)
                    } else {
                        (old, Self::tile(p))
                    };
                    *self = Self::split(axis, 0.5, a, b);
                }
                true
            }
        }
    }
    fn valid(&self, depth: usize) -> bool {
        match self {
            Self::Tabs { items, active, .. } => items.contains(active),
            Self::Split {
                first,
                second,
                ratio,
                ..
            } => {
                depth < 64
                    && *ratio > 0.
                    && *ratio < 1.
                    && first.valid(depth + 1)
                    && second.valid(depth + 1)
            }
        }
    }
    fn visible(&self, hidden: &[P]) -> Option<P> {
        match self {
            Self::Tabs { items, active, .. } => std::iter::once(active)
                .chain(items)
                .copied()
                .find(|p| !hidden.contains(p)),
            Self::Split { first, second, .. } => {
                first.visible(hidden).or_else(|| second.visible(hidden))
            }
        }
    }
}
impl<P: Copy + Eq + Hash> Tiles<P> {
    #[must_use]
    pub fn new(roots: impl IntoIterator<Item = (Node<P>, P)>) -> Self {
        let mut tiles = Self {
            spaces: roots
                .into_iter()
                .enumerate()
                .map(|(idx, (mut root, p))| {
                    root.select(p);
                    Space {
                        key: 0,
                        name: None,
                        preset: Some(idx as u8),
                        root: Some(root),
                        focus: Some(p),
                        max: None,
                    }
                })
                .collect(),
            current: 0,
            windows: vec![],
            next: 1,
            layout_animate: false,
            transition: None,
            prev_focus: None,
        };
        tiles.assign(false);
        tiles
    }
    #[must_use]
    pub fn len(&self) -> usize {
        self.spaces.len()
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.spaces.is_empty()
    }
    #[must_use]
    pub fn space_name(&self, index: usize) -> Option<&str> {
        self.spaces.get(index)?.name.as_deref()
    }
    pub fn space_keys(&self) -> impl ExactSizeIterator<Item = u64> + Clone + '_ {
        self.spaces.iter().map(|s| s.key)
    }
    #[must_use]
    pub fn current_key(&self) -> u64 {
        self.spaces[self.current].key
    }
    #[must_use]
    pub fn space_preset(&self, index: usize) -> Option<u8> {
        self.spaces.get(index)?.preset
    }
    #[must_use]
    pub fn current(&self) -> usize {
        self.current
    }
    pub fn switch(&mut self, index: usize) {
        if self.current != index {
            let from = self.transition.map_or(self.current, |t| t.from);
            self.transition = WorkspaceTransition::between(from, index);
            self.current = index;
        }
    }
    #[must_use]
    pub fn focused(&self) -> Option<P> {
        self.spaces[self.current].focus
    }
    #[must_use]
    pub fn maximized(&self) -> bool {
        self.spaces[self.current].max.is_some()
    }
    #[must_use]
    pub fn has_windows(&self) -> bool {
        !self.windows.is_empty()
    }
    #[must_use]
    pub fn is_detached(&self, p: P) -> bool {
        self.windows.iter().any(|window| window.panel == p)
    }
    #[must_use]
    pub fn is_presented(&self, p: P) -> bool {
        if self.is_detached(p) {
            return true;
        }
        let space = &self.spaces[self.current];
        if let Some(max) = space.max {
            return max == p;
        }
        let Some(root) = &space.root else {
            return false;
        };
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            match node {
                Node::Tabs { items, active, .. } => {
                    if std::iter::once(active)
                        .chain(items)
                        .find(|&&item| !self.windows.iter().any(|w| w.panel == item))
                        == Some(&p)
                    {
                        return true;
                    }
                }
                Node::Split { first, second, .. } => {
                    pending.extend([first.as_ref(), second.as_ref()]);
                }
            }
        }
        false
    }
    #[must_use]
    pub fn is_open(&self, p: P) -> bool {
        self.spaces[self.current]
            .root
            .as_ref()
            .is_some_and(|n| n.contains(p))
    }
    #[must_use]
    pub fn space_containing(&self, p: P) -> Option<usize> {
        self.spaces
            .iter()
            .position(|space| space.root.as_ref().is_some_and(|n| n.contains(p)))
    }
    fn repair(&mut self) {
        let hidden: Vec<_> = self.windows.iter().map(|w| w.panel).collect();
        for space in &mut self.spaces {
            if !space.focus.is_some_and(|p| {
                !hidden.contains(&p) && space.root.as_ref().is_some_and(|r| r.contains(p))
            }) {
                space.focus = space.root.as_ref().and_then(|r| r.visible(&hidden));
                space.max = None;
            }
        }
    }
    pub fn focus(&mut self, p: P) {
        let s = &mut self.spaces[self.current];
        if let Some(root) = &mut s.root
            && root.select(p)
        {
            if s.focus != Some(p) {
                self.prev_focus = s.focus;
            }
            s.focus = Some(p);
            if s.max.is_some() {
                s.max = Some(p);
            }
        }
    }
    pub fn open(&mut self, p: P) {
        self.dock(p);
        if !self.is_open(p) {
            self.layout_animate = true;
            let s = &mut self.spaces[self.current];
            s.root = Some(match s.root.take() {
                None => Node::tile(p),
                Some(root) => Node::split(Axis::Across, 0.65, root, Node::tile(p)),
            });
        }
        self.assign(false);
        self.focus(p);
    }
    pub fn close(&mut self, p: P) {
        self.layout_animate = true;
        self.dock(p);
        let s = &mut self.spaces[self.current];
        s.root = s.root.take().and_then(|n| n.remove(p));
        self.repair();
    }
    pub fn detach(&mut self, p: P) {
        self.layout_animate = true;
        self.windows.push(Window {
            panel: p,
            position: None,
            size: [640., 480.],
        });
        self.repair();
    }
    pub fn dock(&mut self, p: P) {
        self.layout_animate |= self.windows.iter().any(|w| w.panel == p);
        self.windows.retain(|w| w.panel != p);
        self.repair();
        if self.is_open(p) {
            self.focus(p);
        }
    }
    pub fn dock_all(&mut self) {
        self.layout_animate |= !self.windows.is_empty();
        self.windows.clear();
        self.repair();
    }
    pub fn toggle_max(&mut self, p: P) {
        self.layout_animate = true;
        let was = self.spaces[self.current].max == Some(p);
        self.focus(p);
        self.spaces[self.current].max = (!was).then_some(p);
    }
    /// Cycle focus to the next (or previous) docked panel in the active workspace.
    pub fn cycle_focus(&mut self, reverse: bool) -> Option<P> {
        let hidden: Vec<_> = self.windows.iter().map(|w| w.panel).collect();
        let mut visible = Vec::new();
        if let Some(root) = &self.spaces[self.current].root {
            root.collect(&mut visible);
        }
        visible.retain(|p| !hidden.contains(p));
        if visible.is_empty() {
            return None;
        }
        let next = if let Some(cur) = self.focused()
            && let Some(pos) = visible.iter().position(|&p| p == cur)
        {
            if reverse {
                (pos + visible.len() - 1) % visible.len()
            } else {
                (pos + 1) % visible.len()
            }
        } else {
            0
        };
        let target = visible[next];
        self.focus(target);
        Some(target)
    }
    /// # Panics
    /// Both panels must belong to the current workspace.
    pub fn relocate(&mut self, p: P, target: P, side: Side) {
        if p == target {
            return;
        }
        let s = &mut self.spaces[self.current];
        s.root = s.root.take().and_then(|n| n.remove(p));
        let inserted = s.root.as_mut().is_some_and(|n| n.insert(p, target, side));
        assert!(inserted, "drop target belongs to current workspace");
        s.max = None;
        self.layout_animate = true;
        self.assign(false);
        self.focus(p);
    }
}

#[cfg(test)]
mod tests;
