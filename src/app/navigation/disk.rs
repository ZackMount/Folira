use super::{
    ARROWS, EXT_PAGE_ROWS_KEY, ExtensionsFocus, ListNav, TREE_PAGE_ROWS_KEY, TREEMAP_BLOCKS_KEY,
    TreeFocus, consume_list_key, consume_tab,
};
use crate::{
    app::{Action, App, Command, Context},
    browser::Op,
    map::Block,
};
use egui::{Id, Key, Modifiers, Rect};
use fs_index::GlobalEntryId as KeyId;
use std::sync::Arc;
use ui_kit::{components as c, tiles::NavDir};

enum TreeKeyAction {
    Open,
    ToggleSubtree,
    Horiz(bool),
}

impl App {
    pub(super) fn handle_disk_tree_keys(&mut self, ctx: &Context, table: &[crate::commands::Spec]) {
        if let TreeFocus::Toolbar(idx) = self.nav.tree {
            self.handle_tree_toolbar_keys(ctx, idx);
            return;
        }
        if let Some(reverse) = consume_tab(ctx) {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.tree = TreeFocus::Toolbar(if reverse { 3 } else { 0 });
            ctx.request_repaint();
            return;
        }
        let page = ctx
            .data(|d| d.get_temp::<usize>(Id::new(TREE_PAGE_ROWS_KEY)))
            .unwrap_or(15)
            .max(1);
        let open_pressed = crate::commands::consume_command(ctx, table, Command::OpenItem, false);
        let expand_pressed =
            crate::commands::consume_command(ctx, table, Command::ExpandSubtree, false);
        let expand_default = crate::commands::spec_for(table, Command::ExpandSubtree)
            .is_some_and(|s| !s.customized());
        let (back_up, key_action) = ctx.input_mut(|i| {
            let back = i.consume_key(Modifiers::NONE, Key::Backspace);
            let act = if open_pressed {
                Some(TreeKeyAction::Open)
            } else if expand_pressed
                || (expand_default && i.consume_key(Modifiers::SHIFT, Key::ArrowLeft))
            {
                Some(TreeKeyAction::ToggleSubtree)
            } else if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                Some(TreeKeyAction::Horiz(true))
            } else if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                Some(TreeKeyAction::Horiz(false))
            } else {
                None
            };
            (back, act)
        });
        if back_up {
            c::set_keyboard_focus_visible(ctx, true);
            self.dispatch(ctx, Action::Browse(Op::DiskUp));
            return;
        }
        self.handle_tree_list_actions(ctx, table, page, key_action);
    }

    fn handle_tree_list_actions(
        &mut self,
        ctx: &Context,
        table: &[crate::commands::Spec],
        page: usize,
        key_action: Option<TreeKeyAction>,
    ) {
        let catalog = self.files.engine.catalog.clone();
        let Ok(c) = catalog.try_read() else {
            return;
        };
        let Some(disk) = self.files.model.disk.as_ref() else {
            return;
        };
        let disk_vol = disk.volume;
        let disk_root = disk.root.id;
        let Some(v) = c.index(disk_vol) else {
            return;
        };
        let tree = &c.disk.tree;
        if tree.is_empty() {
            return;
        }
        let current = self
            .files
            .model
            .selected
            .primary
            .filter(|k| k.volume == disk_vol)
            .and_then(|k| tree.iter().position(|(obj, _)| obj.id == k.entry));

        if let Some(act) = key_action {
            c::set_keyboard_focus_visible(ctx, true);
            match act {
                TreeKeyAction::Open => {
                    if let Some(id) = current.map(|idx| tree[idx].0.id) {
                        let op = if v.is_dir(id) {
                            Action::Browse(Op::Drill(id))
                        } else {
                            Action::Run(Command::OpenItem)
                        };
                        drop(c);
                        self.dispatch(ctx, op);
                    }
                }
                TreeKeyAction::ToggleSubtree => {
                    if let Some(id) = current
                        .map(|idx| tree[idx].0.id)
                        .filter(|&id| v.is_dir(id) && id != disk_root)
                    {
                        drop(c);
                        self.dispatch(ctx, Action::Browse(Op::ExpandSubtree(id)));
                    }
                }
                TreeKeyAction::Horiz(right) => match current {
                    Some(idx) => self.handle_tree_horiz(ctx, &c, disk_vol, disk_root, idx, right),
                    None => self.select_tree_row(
                        ctx,
                        &c,
                        KeyId {
                            volume: disk_vol,
                            entry: tree[0].0.id,
                        },
                        0,
                        false,
                    ),
                },
            }
            return;
        }
        let disk_up_overlaps = crate::commands::spec_for(table, Command::DiskUp)
            .and_then(|s| s.binding)
            == crate::commands::spec_for(table, Command::JumpTop).and_then(|s| s.binding);
        let Some(action) = consume_list_key(ctx, table, false, !disk_up_overlaps) else {
            return;
        };
        c::set_keyboard_focus_visible(ctx, true);
        if matches!(action, ListNav::Escape) {
            drop(c);
            self.files.model.selected.clear();
            ctx.request_repaint();
            return;
        }
        self.apply_tree_list_nav(ctx, &c, disk_vol, current, page, action);
    }

    fn apply_tree_list_nav(
        &mut self,
        ctx: &Context,
        c: &crate::engine::Catalog,
        disk_vol: fs_index::VolumeId,
        current: Option<usize>,
        page: usize,
        action: ListNav,
    ) {
        let tree = &c.disk.tree;
        let len = tree.len();
        let (target, shift) = match action {
            ListNav::Up(s) => (current.map_or(0, |r| r.saturating_sub(1)), s),
            ListNav::Down(s) => (current.map_or(0, |r| (r + 1).min(len - 1)), s),
            ListNav::PageUp(s) => (current.map_or(0, |r| r.saturating_sub(page)), s),
            ListNav::PageDown(s) => (current.map_or(0, |r| (r + page).min(len - 1)), s),
            ListNav::Home(s) => (0, s),
            ListNav::End(s) => (len - 1, s),
            ListNav::Escape | ListNav::Horiz(_) => return,
        };
        let key = KeyId {
            volume: disk_vol,
            entry: tree[target].0.id,
        };
        self.select_tree_row(ctx, c, key, target, shift);
    }

    fn handle_tree_toolbar_keys(&mut self, ctx: &Context, idx: u8) {
        let (tab, shift_tab, left, right, up, down, activate, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Tab),
                i.consume_key(Modifiers::SHIFT, Key::Tab),
                i.consume_key(Modifiers::NONE, Key::ArrowLeft),
                i.consume_key(Modifiers::NONE, Key::ArrowRight),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Space)
                    || i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if tab || right {
            c::set_keyboard_focus_visible(ctx, true);
            if idx < 3 {
                self.nav.tree = TreeFocus::Toolbar(idx + 1);
            } else {
                self.nav.tree = TreeFocus::List;
            }
            ctx.request_repaint();
        } else if shift_tab || left {
            c::set_keyboard_focus_visible(ctx, true);
            if idx > 0 {
                self.nav.tree = TreeFocus::Toolbar(idx - 1);
            } else {
                self.nav.tree = TreeFocus::List;
            }
            ctx.request_repaint();
        } else if down || up || esc {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.tree = TreeFocus::List;
            if down && self.files.model.selected.primary.is_none() {
                let catalog = self.files.engine.catalog.clone();
                if let Ok(c) = catalog.try_read()
                    && let Some(disk) = self.files.model.disk.as_ref()
                    && let Some((obj, _)) = c.disk.tree.first()
                {
                    let key = KeyId {
                        volume: disk.volume,
                        entry: obj.id,
                    };
                    self.select_tree_row(ctx, &c, key, 0, false);
                    return;
                }
            }
            ctx.request_repaint();
        } else if activate {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.activate = true;
            ctx.request_repaint();
        }
    }

    fn handle_tree_horiz(
        &mut self,
        ctx: &Context,
        c: &crate::engine::Catalog,
        disk_vol: fs_index::VolumeId,
        disk_root: fs_index::EntryId,
        idx: usize,
        right: bool,
    ) {
        let Some(v) = c.index(disk_vol) else {
            return;
        };
        let tree = &c.disk.tree;
        let obj = tree[idx].0;
        let is_dir = v.is_dir(obj.id);
        let expanded = obj.id == disk_root
            || self
                .files
                .model
                .disk
                .as_ref()
                .is_some_and(|d| d.expanded.contains(&obj));
        if right {
            if is_dir && !expanded {
                self.dispatch_tree_expand(ctx, obj.id);
            } else if is_dir && idx + 1 < tree.len() {
                let key = KeyId {
                    volume: disk_vol,
                    entry: tree[idx + 1].0.id,
                };
                self.select_tree_row(ctx, c, key, idx + 1, false);
            }
        } else if is_dir && obj.id != disk_root && expanded {
            self.dispatch_tree_expand(ctx, obj.id);
        } else if obj.id != disk_root {
            let parent = v.parent(obj.id);
            if let Some(p_idx) = tree.iter().position(|(o, _)| o.id == parent) {
                let key = KeyId {
                    volume: disk_vol,
                    entry: parent,
                };
                self.select_tree_row(ctx, c, key, p_idx, false);
            }
        }
    }

    fn dispatch_tree_expand(&mut self, ctx: &Context, id: fs_index::EntryId) {
        let req = {
            let catalog = self.files.engine.catalog.clone();
            let Ok(c) = catalog.try_read() else {
                return;
            };
            let Some(d) = self.files.model.disk.as_mut() else {
                return;
            };
            let Some(v) = c.index(d.volume) else {
                return;
            };
            let obj = crate::disk::Object::new(v, id);
            if !d.expanded.remove(&obj) {
                d.expanded.insert(obj);
            }
            Some(d.clone())
        };
        if let Err(e) = self.files.engine.disk(req) {
            self.error(ctx, &e);
        }
        ctx.request_repaint();
    }

    fn select_tree_row(
        &mut self,
        ctx: &Context,
        c: &crate::engine::Catalog,
        key: KeyId,
        row: usize,
        shift: bool,
    ) {
        let mods = if shift {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        };
        self.files
            .model
            .selected
            .select_tree(c, key, Some(row), mods);
        self.files.model.selected.scroll_tree_row = Some(row);
        if let Err(e) = self.files.sync_quick_look(c) {
            self.error(ctx, &e);
        }
        ctx.request_repaint();
    }

    pub(super) fn handle_treemap_keys(&mut self, ctx: &Context, table: &[crate::commands::Spec]) {
        if let Some(reverse) = consume_tab(ctx) {
            c::set_keyboard_focus_visible(ctx, true);
            self.cycle_treemap_block(ctx, reverse);
            return;
        }
        let enter_or_open = crate::commands::consume_command(ctx, table, Command::OpenItem, false);
        let (back_up, esc, arrow) = ctx.input_mut(|i| {
            let dir = ARROWS
                .into_iter()
                .find_map(|(k, d)| i.consume_key(Modifiers::NONE, k).then_some(d));
            (
                i.consume_key(Modifiers::NONE, Key::Backspace),
                i.consume_key(Modifiers::NONE, Key::Escape),
                dir,
            )
        });
        if let Some(dir) = arrow {
            c::set_keyboard_focus_visible(ctx, true);
            self.navigate_treemap_block(ctx, dir);
            return;
        }
        if back_up {
            c::set_keyboard_focus_visible(ctx, true);
            self.dispatch(ctx, Action::Browse(Op::DiskUp));
            return;
        }
        if esc {
            if self.files.model.extension.is_some() {
                self.dispatch(ctx, Action::Browse(Op::Extension(None)));
            } else {
                self.files.model.selected.clear();
                ctx.request_repaint();
            }
            return;
        }
        if enter_or_open && let Some(primary) = self.files.model.selected.primary {
            let is_dir = self
                .files
                .engine
                .catalog
                .try_read()
                .ok()
                .and_then(|c| c.index(primary.volume).map(|v| v.is_dir(primary.entry)))
                .unwrap_or(false);
            if is_dir {
                self.dispatch(ctx, Action::Browse(Op::Drill(primary.entry)));
            } else {
                self.dispatch(ctx, Action::Run(Command::OpenItem));
            }
        }
    }

    fn cycle_treemap_block(&mut self, ctx: &Context, reverse: bool) {
        let Some(blocks) = ctx.data(|d| d.get_temp::<Arc<Vec<Block>>>(Id::new(TREEMAP_BLOCKS_KEY)))
        else {
            return;
        };
        let Some(disk) = self.files.model.disk.as_ref() else {
            return;
        };
        let vol = disk.volume;
        let catalog = self.files.engine.catalog.clone();
        let Ok(c) = catalog.try_read() else {
            return;
        };
        let Some(v) = c.index(vol) else {
            return;
        };
        let leaves: Vec<Block> = blocks
            .iter()
            .copied()
            .filter(|b| b.aggregate || !v.is_dir(b.id) || !b.expanded)
            .collect();
        if leaves.is_empty() {
            return;
        }
        let len = leaves.len();
        let cur = self
            .files
            .model
            .selected
            .primary
            .filter(|k| k.volume == vol)
            .and_then(|k| leaves.iter().position(|b| b.id == k.entry));
        let next = match cur {
            Some(i) if reverse => (i + len - 1) % len,
            Some(i) => (i + 1) % len,
            None if reverse => len - 1,
            None => 0,
        };
        self.select_treemap_leaf(ctx, &c, vol, leaves[next]);
    }

    fn navigate_treemap_block(&mut self, ctx: &Context, dir: NavDir) {
        let Some(blocks) = ctx.data(|d| d.get_temp::<Arc<Vec<Block>>>(Id::new(TREEMAP_BLOCKS_KEY)))
        else {
            return;
        };
        let Some(disk) = self.files.model.disk.as_ref() else {
            return;
        };
        let vol = disk.volume;
        let catalog = self.files.engine.catalog.clone();
        let Ok(c) = catalog.try_read() else {
            return;
        };
        let Some(v) = c.index(vol) else {
            return;
        };
        let leaves: Vec<Block> = blocks
            .iter()
            .copied()
            .filter(|b| b.aggregate || !v.is_dir(b.id) || !b.expanded)
            .collect();
        if leaves.is_empty() {
            return;
        }
        let current = self
            .files
            .model
            .selected
            .primary
            .filter(|k| k.volume == vol)
            .and_then(|k| leaves.iter().find(|b| b.id == k.entry).copied());
        let target = if let Some(cur) = current {
            pick_treemap_neighbor(&leaves, cur, dir)
        } else {
            leaves.first().copied()
        };
        if let Some(picked) = target {
            self.select_treemap_leaf(ctx, &c, vol, picked);
        }
    }

    fn select_treemap_leaf(
        &mut self,
        ctx: &Context,
        c: &crate::engine::Catalog,
        vol: fs_index::VolumeId,
        picked: Block,
    ) {
        let key = KeyId {
            volume: vol,
            entry: picked.id,
        };
        self.files
            .model
            .selected
            .select(c, key, None, Modifiers::NONE);
        self.files.model.selected.scroll_tree = true;
        if let Err(e) = self.files.sync_quick_look(c) {
            self.error(ctx, &e);
        }
        ctx.request_repaint();
    }

    pub(super) fn handle_extensions_keys(
        &mut self,
        ctx: &Context,
        table: &[crate::commands::Spec],
    ) {
        if self.files.model.extension.is_none() {
            self.nav.extensions = ExtensionsFocus::List;
        }
        if let ExtensionsFocus::Control(idx) = self.nav.extensions {
            self.handle_extensions_control_keys(ctx, idx);
            return;
        }
        if let Some(reverse) = consume_tab(ctx) {
            if self.files.model.extension.is_some() {
                c::set_keyboard_focus_visible(ctx, true);
                self.nav.extensions = ExtensionsFocus::Control(u8::from(reverse));
                ctx.request_repaint();
            }
            return;
        }
        let page = ctx
            .data(|d| d.get_temp::<usize>(Id::new(EXT_PAGE_ROWS_KEY)))
            .unwrap_or(12)
            .max(1);
        let (enter, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Enter)
                    || i.consume_key(Modifiers::NONE, Key::Space),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if esc {
            self.dispatch(ctx, Action::Browse(Op::Extension(None)));
            return;
        }
        if enter {
            if let Some(ext) = self.files.model.extension {
                self.dispatch(ctx, Action::Browse(Op::FindExtension(ext)));
            }
            return;
        }
        let Some(action) = consume_list_key(ctx, table, false, true) else {
            return;
        };
        c::set_keyboard_focus_visible(ctx, true);
        let catalog = self.files.engine.catalog.clone();
        let Ok(c) = catalog.try_read() else {
            return;
        };
        let exts = &c.disk.extensions;
        if exts.is_empty() {
            return;
        }
        let current = self
            .files
            .model
            .extension
            .and_then(|id| exts.iter().position(|&e| e == id));
        let len = exts.len();
        let target = match action {
            ListNav::Up(_) => current.map_or(0, |r| r.saturating_sub(1)),
            ListNav::Down(_) => current.map_or(0, |r| (r + 1).min(len - 1)),
            ListNav::PageUp(_) => current.map_or(0, |r| r.saturating_sub(page)),
            ListNav::PageDown(_) => current.map_or(0, |r| (r + page).min(len - 1)),
            ListNav::Home(_) => 0,
            ListNav::End(_) => len - 1,
            ListNav::Escape | ListNav::Horiz(_) => return,
        };
        let picked = exts[target];
        drop(c);
        self.files.model.extension = Some(picked);
        self.files.model.selected.scroll_ext = Some(target);
        ctx.request_repaint();
    }

    fn handle_extensions_control_keys(&mut self, ctx: &Context, idx: u8) {
        let (tab, shift_tab, left, right, down, activate, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Tab),
                i.consume_key(Modifiers::SHIFT, Key::Tab),
                i.consume_key(Modifiers::NONE, Key::ArrowLeft),
                i.consume_key(Modifiers::NONE, Key::ArrowRight),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Space)
                    || i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if tab || right {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.extensions = if idx == 0 {
                ExtensionsFocus::Control(1)
            } else {
                ExtensionsFocus::List
            };
            ctx.request_repaint();
        } else if shift_tab || left {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.extensions = if idx == 1 {
                ExtensionsFocus::Control(0)
            } else {
                ExtensionsFocus::List
            };
            ctx.request_repaint();
        } else if down || esc {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.extensions = ExtensionsFocus::List;
            ctx.request_repaint();
        } else if activate {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.activate = true;
            ctx.request_repaint();
        }
    }
}

pub(crate) fn pick_treemap_neighbor(leaves: &[Block], cur: Block, dir: NavDir) -> Option<Block> {
    let cur_c = cur.rect.center();
    leaves
        .iter()
        .copied()
        .filter(|b| b.id != cur.id)
        .filter_map(|b| {
            let score = treemap_score(cur.rect, cur_c, b.rect, dir)?;
            Some((b, score))
        })
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(b, _)| b)
}

fn treemap_score(cur: Rect, cur_c: egui::Pos2, cand: Rect, dir: NavDir) -> Option<(f32, f32, f32)> {
    const EPS: f32 = 1.0;
    let cand_c = cand.center();
    let (primary, overlap, perp) = match dir {
        NavDir::Right => {
            if cand_c.x <= cur_c.x + EPS || cand.left() < cur.right() - 2.0 {
                return None;
            }
            let gap = (cand.left() - cur.right()).max(0.);
            let ov = (cur.bottom().min(cand.bottom()) - cur.top().max(cand.top())).max(0.);
            (gap, ov, (cand_c.y - cur_c.y).abs())
        }
        NavDir::Left => {
            if cand_c.x >= cur_c.x - EPS || cand.right() > cur.left() + 2.0 {
                return None;
            }
            let gap = (cur.left() - cand.right()).max(0.);
            let ov = (cur.bottom().min(cand.bottom()) - cur.top().max(cand.top())).max(0.);
            (gap, ov, (cand_c.y - cur_c.y).abs())
        }
        NavDir::Down => {
            if cand_c.y <= cur_c.y + EPS || cand.top() < cur.bottom() - 2.0 {
                return None;
            }
            let gap = (cand.top() - cur.bottom()).max(0.);
            let ov = (cur.right().min(cand.right()) - cur.left().max(cand.left())).max(0.);
            (gap, ov, (cand_c.x - cur_c.x).abs())
        }
        NavDir::Up => {
            if cand_c.y >= cur_c.y - EPS || cand.bottom() > cur.top() + 2.0 {
                return None;
            }
            let gap = (cur.top() - cand.bottom()).max(0.);
            let ov = (cur.right().min(cand.right()) - cur.left().max(cand.left())).max(0.);
            (gap, ov, (cand_c.x - cur_c.x).abs())
        }
    };
    let overlap_rank = if overlap > 0.5 { 0. } else { 1. };
    Some((overlap_rank, primary, perp))
}
