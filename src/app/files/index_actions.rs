use super::{Catalog, Command, Files, Id, Object, Op, Order, Strings, VolumeId};
use super::{Col, actions};
use crate::disk::Metric;
use anyhow::{Context as _, Result, ensure};
use std::collections::HashSet;

impl Files {
    /// Apply a read-only live selection or marquee op directly against the frame's already-held
    /// catalog guard so high-frequency drags never contend with background writer locks.
    pub(crate) fn apply_live_selection(
        &mut self,
        ctx: &egui::Context,
        c: &Catalog,
        op: Op,
        s: &Strings,
    ) -> Result<()> {
        match op {
            Op::EndMarquee => self.model.selected.end_marquee_with_catalog(c),
            Op::Extension(id) => {
                if c.epoch == self.epoch {
                    self.model.extension = id;
                }
            }
            Op::SelectSearchRange { .. }
            | Op::SelectTreeRange { .. }
            | Op::SelectEntries { .. } => {
                if c.epoch == self.epoch {
                    self.selection_action(c, op, s)?;
                }
            }
            Op::Select(..) | Op::SelectTree(..) => self.selection_action(c, op, s)?,
            _ => unreachable!("live selection ops only"),
        }
        ctx.request_repaint();
        Ok(())
    }

    pub(super) fn index_action(&mut self, op: Op, s: &Strings) -> Result<Option<Command>> {
        let catalog = self.engine.catalog.clone();
        let Ok(c) = catalog.try_read() else {
            // Live marquee range drags fire every frame; silently skip a contended frame
            // instead of raising a spurious error toast and backtrace.
            if matches!(
                op,
                Op::SelectSearchRange { .. }
                    | Op::SelectTreeRange { .. }
                    | Op::SelectEntries { .. }
                    | Op::EndMarquee
            ) {
                if matches!(op, Op::EndMarquee) {
                    self.model.selected.end_marquee();
                }
                return Ok(None);
            }
            return Err(anyhow::anyhow!(s.updating));
        };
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
                    self.select(&c, key, None, egui::Modifiers::NONE, false, s)?;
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
                let default_opts = self.default_options();
                let filter = &mut self.model.filter;
                filter.text = if id == 0 {
                    r#"file: regex:"^(?:[^.]*|\.[^.]*|.*\.)$""#.into()
                } else {
                    format!(
                        "ext:\"{}\"",
                        std::str::from_utf8(v.extension(id))?.replace('"', "\\\"")
                    )
                };
                filter.options = default_opts;
                filter.enabled = HashSet::from([d.volume]);
                let col = if d.metric == Metric::Allocated {
                    Col::AllocSize
                } else {
                    Col::LogicalSize
                };
                filter.sort = fs_query::SearchSort::Column(col, Order::Desc);
                self.last_column_sort = (col, Order::Desc);
                self.query()?;
                return Ok(Some(Command::FocusSearch));
            }
            Op::Confirm => {
                drop(c);
                self.confirm_delete(s)?;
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

    fn finish_delete_batch<T>(
        &mut self,
        scope: &str,
        outcome: &actions::BatchOutcome<T>,
        success_notice: impl FnOnce(usize) -> crate::notifications::Message,
        s: &Strings,
    ) {
        let done = outcome.succeeded.len();
        if outcome.is_complete() {
            self.model.selected.clear();
            if done > 0 {
                self.pending_notices.push(success_notice(done));
            }
        } else if done > 0 && !outcome.failed.is_empty() {
            self.pending_notices
                .push(crate::notifications::batch_partial_notice(
                    scope,
                    done,
                    &outcome.failed,
                    s,
                ));
        } else if let Some(first) = outcome.failed.first() {
            let reason = crate::notifications::failure_reason_label(first.reason, s);
            let detail = outcome
                .summary_error()
                .map_or_else(|| first.message.clone(), |e| e.to_string());
            let has_log = crate::logging::record_error_detail(scope, &detail).is_some();
            self.pending_notices
                .push(crate::notifications::Message::Error {
                    summary: reason.into(),
                    has_log,
                });
        } else if !outcome.cancelled.is_empty() {
            self.pending_notices
                .push(crate::notifications::Message::Cancelled);
        }
    }

    fn confirm_delete(&mut self, s: &Strings) -> Result<()> {
        let pending = self.confirmation.take().context(s.changed)?;
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let targets: Vec<_> = pending.items.iter().map(|i| i.target.clone()).collect();
        match pending.mode {
            super::DeleteMode::MoveToTrash => {
                let outcome = actions::trash_items_batch(&targets, &cancel);
                if !outcome.succeeded.is_empty() {
                    let marked: Vec<_> = outcome
                        .succeeded
                        .iter()
                        .filter_map(|item| {
                            pending
                                .items
                                .iter()
                                .find(|e| e.target.path == item.original_path)
                                .map(|entry| (entry.volume, item.clone()))
                        })
                        .collect();
                    if !marked.is_empty() {
                        self.engine.mark_trashed(marked)?;
                    }
                }
                self.finish_delete_batch(
                    "trash",
                    &outcome,
                    crate::notifications::Message::Trashed,
                    s,
                );
            }
            super::DeleteMode::DeletePermanently => {
                let outcome = actions::delete_permanently_batch(&targets, &cancel);
                if !outcome.succeeded.is_empty() {
                    let removed: Vec<_> = outcome
                        .succeeded
                        .iter()
                        .filter_map(|done| {
                            pending
                                .items
                                .iter()
                                .find(|e| e.target == *done)
                                .map(|entry| (entry.volume, entry.original_path.clone()))
                        })
                        .collect();
                    if !removed.is_empty() {
                        self.engine.remove_trashed(removed)?;
                    }
                }
                self.finish_delete_batch(
                    "delete",
                    &outcome,
                    crate::notifications::Message::DeletedPermanently,
                    s,
                );
            }
        }
        Ok(())
    }

    fn selection_action(&mut self, c: &Catalog, op: Op, s: &Strings) -> Result<()> {
        ensure!(c.epoch == self.epoch, s.changed);
        match op {
            Op::Select(key, row, mods, reveal_in_tree) => {
                self.select(c, key, row, mods, reveal_in_tree, s)?;
                self.sync_quick_look(c)?;
            }
            Op::SelectTree(key, row, mods) => {
                ensure!(c.live(key), s.changed);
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
            let keep_hide_folders =
                (self.model.filter.options.directories == Some(false)).then_some(false);
            let keep_fuzzy = self.model.filter.options.fuzzy;
            let keep_typo = self.model.filter.options.typo;
            self.model.filter.options = fs_query::parser::Options {
                directories: keep_hide_folders,
                fuzzy: keep_fuzzy,
                typo: keep_typo,
                ..fs_query::parser::Options::default()
            };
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
