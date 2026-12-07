use super::{Catalog, Command, Files, Id, Object, Op, Order, Strings, VolumeId};
use super::{Col, actions};
use crate::disk::Metric;
use anyhow::{Context as _, Result, ensure};
use std::collections::HashSet;

impl Files {
    pub(super) fn index_action(&mut self, op: Op, s: &Strings) -> Result<Option<Command>> {
        let catalog = self.engine.catalog.clone();
        let c = catalog
            .try_read()
            .map_err(|_| anyhow::anyhow!(s.updating))?;
        match op {
            Op::Enable(id, on) => {
                if on {
                    self.model.filter.enabled.insert(id);
                    if c.index(id).is_none() {
                        self.scan(id, false)?;
                    }
                } else {
                    self.model.filter.enabled.remove(&id);
                }
                self.query()?;
            }
            Op::Rescan(id) => {
                self.model.filter.enabled.insert(id);
                self.scan(id, true)?;
                self.query()?;
            }
            Op::Select(..)
            | Op::SelectTree(..)
            | Op::SelectSearchRange { .. }
            | Op::SelectTreeRange { .. }
            | Op::SelectEntries { .. } => self.selection_action(&c, op, s)?,
            Op::MiddleClickFile(_) | Op::DragFiles(_) => {
                unreachable!("routed by App::dispatch")
            }
            Op::Context(key, cmd) => {
                ensure!(c.epoch == self.epoch, s.changed);
                if !self.model.selected.contains(key) {
                    self.select(&c, key, None, egui::Modifiers::NONE, false)?;
                }
                return Ok(Some(cmd));
            }

            Op::Extension(id) => {
                ensure!(c.epoch == self.epoch, s.changed);
                self.model.extension = id;
            }
            Op::FindExtension(id) => {
                ensure!(c.epoch == self.epoch, s.changed);
                let d = self.model.disk.as_ref().context(s.no_volume)?;
                let v = c.index(d.volume).context(s.no_volume)?;
                let filter = &mut self.model.filter;
                filter.text = if id == 0 {
                    r#"file: regex:"^(?:[^.]*|\.[^.]*|.*\.)$""#.into()
                } else {
                    format!(
                        "ext:\"{}\"",
                        std::str::from_utf8(v.extension(id))?.replace('"', "\\\"")
                    )
                };
                filter.options = fs_query::parser::Options::default();
                filter.enabled = HashSet::from([d.volume]);
                filter.column = if d.metric == Metric::Allocated {
                    Col::AllocSize
                } else {
                    Col::LogicalSize
                };
                filter.order = Order::Desc;
                self.query()?;
                return Ok(Some(Command::FocusSearch));
            }
            Op::Confirm => {
                let pending = self.confirmation.take().context(s.changed)?;
                drop(c);
                actions::trash_items(&pending.targets)?;
                self.model.selected = crate::browser::Selection::default();
            }

            Op::Choose(id) => {
                self.choose(&c, id)?;
                self.engine.disk(self.model.disk.clone())?;
            }
            Op::JumpFolder(vol, id) => self.jump_folder(&c, vol, id)?,
            other => self.disk_action(&c, &other, s)?,
        }
        Ok(None)
    }

    fn selection_action(&mut self, c: &Catalog, op: Op, s: &Strings) -> Result<()> {
        ensure!(c.epoch == self.epoch, s.changed);
        match op {
            Op::Select(key, row, mods, reveal_in_tree) => {
                self.select(c, key, row, mods, reveal_in_tree)?;
                self.sync_quick_look(c)?;
            }
            Op::SelectTree(key, row, mods) => {
                ensure!(c.live(key), "entry removed");
                self.model.selected.select_tree(c, key, row, mods);
                self.sync_quick_look(c)?;
            }
            Op::SelectSearchRange {
                range,
                primary_row,
                additive,
                begin,
            } => {
                self.model
                    .selected
                    .select_search_range(c, range, primary_row, additive, begin);
            }
            Op::SelectTreeRange {
                range,
                primary_row,
                additive,
                begin,
            } => {
                let vol = self.model.disk.as_ref().context(s.no_volume)?.volume;
                self.model
                    .selected
                    .select_tree_range(c, vol, range, primary_row, additive, begin);
            }
            Op::SelectEntries {
                volume,
                entries,
                primary,
                additive,
                begin,
            } => {
                self.model
                    .selected
                    .select_entries(c, volume, &entries, primary, additive, begin);
            }
            _ => unreachable!("selection op"),
        }
        Ok(())
    }

    pub(super) fn jump_folder(&mut self, c: &Catalog, vol: VolumeId, id: Id) -> Result<()> {
        let Some(v) = c.index(vol) else {
            return Ok(());
        };
        if (id.0 as usize) >= v.slots() || !v.live(id) {
            return Ok(());
        }
        let dir = if v.is_dir(id) { id } else { v.parent(id) };
        if self.model.disk.as_ref().is_none_or(|d| d.volume != vol) {
            self.choose(c, vol)?;
        }
        if let Some(d) = self.model.disk.as_mut() {
            if d.root.id != dir {
                self.model.history.push((d.volume, d.root));
            }
            d.root = Object::new(v, dir);
            d.expanded.clear();
            self.engine.disk(Some(d.clone()))?;
        }
        let dir_path = crate::browser::path(v, dir);
        if let Some(text) = dir_path.to_str() {
            self.model.filter.text = if dir == Id::ROOT {
                String::new()
            } else {
                format!("path:\"{}\"", text.replace('"', "\\\""))
            };
            self.model.filter.options = fs_query::parser::Options::default();
            self.model.filter.enabled = HashSet::from([vol]);
            self.query()?;
        }
        Ok(())
    }

    pub(super) fn disk_action(&mut self, c: &Catalog, op: &Op, s: &Strings) -> Result<()> {
        let d = self.model.disk.as_mut().context(s.no_volume)?;
        let v = c.index(d.volume).context(s.no_volume)?;
        ensure!(self.epoch == c.epoch, s.changed);
        match *op {
            Op::Metric(metric) => {
                d.metric = metric;
                if matches!(
                    d.tree_sort,
                    crate::disk::TreeSort::Allocated | crate::disk::TreeSort::Logical
                ) {
                    d.tree_sort = if metric == Metric::Allocated {
                        crate::disk::TreeSort::Allocated
                    } else {
                        crate::disk::TreeSort::Logical
                    };
                }
            }
            Op::TreeSort(col) => {
                if d.tree_sort == col {
                    d.tree_order = flip_order(d.tree_order);
                } else {
                    d.tree_sort = col;
                    d.tree_order = if col == crate::disk::TreeSort::Name {
                        Order::Asc
                    } else {
                        Order::Desc
                    };
                }
            }
            Op::ExtSort(col) => {
                if d.ext_sort == col {
                    d.ext_order = flip_order(d.ext_order);
                } else {
                    d.ext_sort = col;
                    d.ext_order = if col == crate::disk::ExtSort::Name {
                        Order::Asc
                    } else {
                        Order::Desc
                    };
                }
            }
            Op::Expand(id) => {
                let item = Object::new(v, id);
                if !d.expanded.remove(&item) {
                    d.expanded.insert(item);
                }
            }
            Op::ExpandSubtree(id) => {
                toggle_subtree(v, id, &mut d.expanded);
            }
            Op::Drill(id) => {
                if d.root.id != id {
                    self.model.history.push((d.volume, d.root));
                    d.root = Object::new(v, id);
                    d.expanded.clear();
                }
            }
            Op::DiskUp => {
                if d.root.id != Id::ROOT {
                    self.model.history.push((d.volume, d.root));
                    d.root = Object::new(v, v.parent(d.root.id));
                    d.expanded.clear();
                }
            }
            Op::DiskBack => {
                let cur = (d.volume, d.root);
                if let Some((vol, obj)) = self.model.history.back(cur)
                    && let Some(target_v) = c.index(vol)
                    && obj.current(target_v)
                    && target_v.is_dir(obj.id)
                {
                    let mut next = self.model.request_for(target_v);
                    next.root = obj;
                    self.model.disk = Some(next);
                    self.model.extension = None;
                    return self.engine.disk(self.model.disk.clone());
                }
                return Ok(());
            }
            Op::DiskForward => {
                let cur = (d.volume, d.root);
                if let Some((vol, obj)) = self.model.history.forward(cur)
                    && let Some(target_v) = c.index(vol)
                    && obj.current(target_v)
                    && target_v.is_dir(obj.id)
                {
                    let mut next = self.model.request_for(target_v);
                    next.root = obj;
                    self.model.disk = Some(next);
                    self.model.extension = None;
                    return self.engine.disk(self.model.disk.clone());
                }
                return Ok(());
            }
            _ => unreachable!(),
        }
        self.engine.disk(Some(d.clone()))
    }
}

fn toggle_subtree(v: &fs_index::VolumeIndex, root: Id, expanded: &mut HashSet<Object>) {
    const MAX_EXPAND: usize = 512;
    let obj = Object::new(v, root);
    let mut stack = vec![root];
    if expanded.contains(&obj) {
        while let Some(id) = stack.pop() {
            expanded.remove(&Object::new(v, id));
            for child in v.children(id) {
                if v.is_dir(child) {
                    stack.push(child);
                }
            }
        }
        return;
    }
    let mut added = 0usize;
    let mut queue = std::collections::VecDeque::from([root]);
    while let Some(id) = queue.pop_front() {
        if added >= MAX_EXPAND {
            break;
        }
        if v.is_dir(id) {
            expanded.insert(Object::new(v, id));
            added += 1;
            for child in v.children(id) {
                if v.is_dir(child) {
                    queue.push_back(child);
                }
            }
        }
    }
}

fn flip_order(order: Order) -> Order {
    if order == Order::Asc {
        Order::Desc
    } else {
        Order::Asc
    }
}
