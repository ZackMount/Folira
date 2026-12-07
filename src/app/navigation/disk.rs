use super::{ListNav, TREE_PAGE_ROWS_KEY, TreeFocus, consume_list_key, consume_tab};
use crate::{
    app::{Action, App, Command, Context, Panel},
    browser::Op,
};
use egui::{Id, Key, Modifiers};
use fs_index::GlobalEntryId as KeyId;
use ui_kit::components as c;

enum TreeKeyAction {
    Open,
    ToggleSubtree,
    Horiz(bool),
}

impl App {
    pub(super) fn handle_disk_tree_keys(&mut self, ctx: &Context, table: &[crate::commands::Spec]) {
        if matches!(self.nav.tree, TreeFocus::Toolbar(_)) {
            self.handle_tree_toolbar_keys(ctx);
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
        let Some(action) = consume_list_key(ctx, table, Panel::Tree, false, !disk_up_overlaps)
        else {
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
        let (target, shift, fast_repeat) = match action {
            ListNav::Up(mv) => {
                let step = mv.step(page, len);
                (
                    current.map_or(0, |r| r.saturating_sub(step)),
                    mv.shift,
                    mv.repeat && step > 1,
                )
            }
            ListNav::Down(mv) => {
                let step = mv.step(page, len);
                (
                    current.map_or(0, |r| (r + step).min(len - 1)),
                    mv.shift,
                    mv.repeat && step > 1,
                )
            }
            ListNav::PageUp(s) => (current.map_or(0, |r| r.saturating_sub(page)), s, false),
            ListNav::PageDown(s) => (current.map_or(0, |r| (r + page).min(len - 1)), s, false),
            ListNav::Home(s) => (0, s, false),
            ListNav::End(s) => (len - 1, s, false),
            ListNav::Escape | ListNav::Horiz(_) => return,
        };
        let key = KeyId {
            volume: disk_vol,
            entry: tree[target].0.id,
        };
        self.select_tree_row_opts(ctx, c, key, target, shift, fast_repeat);
    }

    fn handle_tree_toolbar_keys(&mut self, ctx: &Context) {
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
            self.nav.tree = match self.nav.tree {
                TreeFocus::Toolbar(0) => TreeFocus::Toolbar(1),
                TreeFocus::Toolbar(1) => TreeFocus::Toolbar(2),
                TreeFocus::Toolbar(2) => TreeFocus::Toolbar(3),
                TreeFocus::Toolbar(_) | TreeFocus::List => TreeFocus::List,
            };
            ctx.request_repaint();
        } else if shift_tab || left {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.tree = match self.nav.tree {
                TreeFocus::Toolbar(3) => TreeFocus::Toolbar(2),
                TreeFocus::Toolbar(2) => TreeFocus::Toolbar(1),
                TreeFocus::Toolbar(1) => TreeFocus::Toolbar(0),
                TreeFocus::Toolbar(_) | TreeFocus::List => TreeFocus::List,
            };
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
        self.select_tree_row_opts(ctx, c, key, row, shift, false);
    }

    fn select_tree_row_opts(
        &mut self,
        ctx: &Context,
        c: &crate::engine::Catalog,
        key: KeyId,
        row: usize,
        shift: bool,
        fast_repeat: bool,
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
        if fast_repeat {
            self.nav.quick_look_deferred = true;
        } else {
            self.nav.quick_look_deferred = false;
            if let Err(e) = self.files.sync_quick_look(c) {
                self.error(ctx, &e);
            }
        }
        ctx.request_repaint();
    }
}
