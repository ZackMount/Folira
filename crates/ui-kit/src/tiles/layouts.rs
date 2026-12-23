use super::{ExportedLayout, LayoutBundle, Node, Space, TileId, Tiles};
use std::{collections::HashSet, hash::Hash};

impl<P: Copy + Eq + Hash> Tiles<P> {
    pub fn add_space(&mut self, name: String, root: Option<Node<P>>, focus: Option<P>) -> usize {
        let mut root = root;
        if let (Some(node), Some(panel)) = (&mut root, focus) {
            node.select(panel);
        }
        self.spaces.push(Space {
            key: 0,
            name: Some(name),
            preset: None,
            root,
            focus,
            max: None,
        });
        let idx = self.spaces.len() - 1;
        self.assign(false);
        self.switch(idx);
        idx
    }
    pub fn duplicate_space(&mut self, index: usize, name: String) -> usize {
        let mut cloned = self.spaces[index].clone();
        cloned.key = 0;
        if let Some(root) = &mut cloned.root {
            root.visit_ids(&mut |id| *id = TileId(0));
        }
        cloned.name = Some(name);
        cloned.preset = None;
        cloned.max = None;
        let insert_at = (index + 1).min(self.spaces.len());
        self.spaces.insert(insert_at, cloned);
        if self.current >= insert_at {
            self.current += 1;
        }
        self.assign(false);
        self.switch(insert_at);
        insert_at
    }
    pub fn rename_space(&mut self, index: usize, name: &str) {
        let trimmed = name.trim();
        if trimmed.is_empty() || index >= self.spaces.len() {
            return;
        }
        self.spaces[index].name = Some(trimmed.to_owned());
        self.spaces[index].preset = None;
    }
    pub fn move_space(&mut self, from: usize, to: usize) -> bool {
        if from >= self.spaces.len() || to >= self.spaces.len() || from == to {
            return false;
        }
        let item = self.spaces.remove(from);
        self.spaces.insert(to, item);
        if self.current == from {
            self.current = to;
        } else if from < self.current && self.current <= to {
            self.current -= 1;
        } else if to <= self.current && self.current < from {
            self.current += 1;
        }
        self.transition = None;
        true
    }
    #[must_use]
    pub fn export_bundle(&self, indices: &[usize]) -> LayoutBundle<P>
    where
        P: Clone,
    {
        let mut layouts = Vec::new();
        for &idx in indices {
            if let Some(space) = self.spaces.get(idx) {
                let mut root = space.root.clone();
                if let Some(node) = &mut root {
                    node.visit_ids(&mut |id| *id = TileId(0));
                }
                layouts.push(ExportedLayout {
                    name: space.name.clone(),
                    preset: space.preset,
                    root,
                    focus: space.focus,
                });
            }
        }
        LayoutBundle {
            version: 1,
            layouts,
        }
    }
    /// Validate and import a multi-layout bundle (either appending or replacing current layouts).
    /// # Errors
    /// Returns an error if the bundle version is unsupported, empty, or contains invalid trees.
    pub fn import_bundle(
        &mut self,
        bundle: LayoutBundle<P>,
        replace: bool,
    ) -> Result<usize, &'static str>
    where
        P: Copy + Eq + Hash,
    {
        if bundle.version != 1 {
            return Err("unsupported layout file version");
        }
        if bundle.layouts.is_empty() {
            return Err("layout file contains no layouts");
        }
        let mut incoming = Vec::with_capacity(bundle.layouts.len());
        for mut item in bundle.layouts {
            if let Some(root) = &mut item.root {
                if !root.valid(0) {
                    return Err("layout file contains an invalid split tree");
                }
                let mut panels = Vec::new();
                root.collect(&mut panels);
                let unique: HashSet<_> = panels.iter().copied().collect();
                if unique.len() != panels.len() {
                    return Err("layout file contains duplicate panels in one workspace");
                }
                root.visit_ids(&mut |id| *id = TileId(0));
                if item.focus.is_none_or(|f| !unique.contains(&f)) {
                    item.focus = panels.first().copied();
                }
            } else {
                item.focus = None;
            }
            incoming.push(Space {
                key: 0,
                name: item.name,
                preset: item.preset,
                root: item.root,
                focus: item.focus,
                max: None,
            });
        }
        let added = incoming.len();
        if replace {
            self.spaces = incoming;
            self.current = 0;
            self.windows.clear();
        } else {
            let start = self.spaces.len();
            self.spaces.extend(incoming);
            self.current = start;
        }
        self.assign(false);
        self.transition = None;
        self.layout_animate = true;
        self.repair();
        Ok(added)
    }
    pub fn remove_space(&mut self, index: usize) -> bool {
        if self.spaces.len() <= 1 || index >= self.spaces.len() {
            return false;
        }
        self.spaces.remove(index);
        if self.current >= self.spaces.len() {
            self.current = self.spaces.len() - 1;
        } else if index < self.current {
            self.current -= 1;
        }
        // Drop any detached window whose panel no longer belongs to any remaining space.
        let mut remaining = HashSet::new();
        for space in &self.spaces {
            if let Some(root) = &space.root {
                let mut items = vec![];
                root.collect(&mut items);
                remaining.extend(items);
            }
        }
        self.windows.retain(|w| remaining.contains(&w.panel));
        self.transition = None;
        self.layout_animate = true;
        self.repair();
        true
    }
    #[must_use]
    pub fn valid(&self) -> bool {
        let mut detached = HashSet::new();
        if self.spaces.is_empty()
            || self.current >= self.spaces.len()
            || self.windows.iter().any(|w| {
                !detached.insert(w.panel)
                    || !w.size.iter().all(|v| v.is_finite() && *v > 0.)
                    || w.position
                        .is_some_and(|pos| !pos.iter().all(|v| v.is_finite()))
            })
        {
            return false;
        }
        let mut all = HashSet::new();
        for space in &self.spaces {
            let mut items = vec![];
            if let Some(root) = &space.root {
                if !root.valid(0) {
                    return false;
                }
                root.collect(&mut items);
            }
            all.extend(items.iter().copied());
            let unique: HashSet<_> = items.iter().copied().collect();
            let visible = unique.difference(&detached);
            if unique.len() != items.len()
                || match space.focus {
                    Some(p) => !unique.contains(&p) || detached.contains(&p),
                    None => visible.count() != 0,
                }
                || space.max.is_some() && space.max != space.focus
            {
                return false;
            }
        }
        detached.is_subset(&all)
    }
}
