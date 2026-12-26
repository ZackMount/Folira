use super::{
    EXT_PAGE_ROWS_KEY, ExtensionsFocus, TREEMAP_BLOCKS_KEY, consume_list_key, consume_tab,
};
use crate::{
    app::{Action, App, Command, Context, Panel},
    browser::Op,
    map::Block,
    panels::treemap::viewport::{self, CameraCommand},
};
use egui::{Id, Key, Modifiers, Rect, Vec2};
use fs_index::GlobalEntryId as KeyId;
use std::sync::Arc;
use ui_kit::components::ControlKey;
use ui_kit::{components as c, tiles::NavDir};

const TREEMAP_KEY_PAN_ACTIVE: &str = "folira-treemap-key-pan-active";

pub(super) fn release_treemap_key_pan(ctx: &Context) {
    let key = Id::new(TREEMAP_KEY_PAN_ACTIVE);
    let was_active = ctx.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    if was_active {
        ctx.data_mut(|d| d.insert_temp(key, false));
        viewport::push_camera_command(ctx, CameraCommand::KeyPanRelease);
        ctx.request_repaint();
    }
}

fn handle_treemap_camera_keys(ctx: &Context, table: &[crate::commands::Spec]) -> bool {
    let zoom_in_spec = crate::commands::spec_for(table, Command::MapZoomIn);
    let zoom_in_default = zoom_in_spec.is_some_and(|s| !s.customized());
    let zoom_in = crate::commands::consume_command(ctx, table, Command::MapZoomIn, true)
        || (zoom_in_default
            && ctx.input_mut(|i| {
                i.consume_key(Modifiers::SHIFT, Key::Equals)
                    || i.consume_key(Modifiers::NONE, Key::Plus)
                    || i.consume_key(Modifiers::SHIFT, Key::Plus)
            }));
    if zoom_in {
        viewport::push_camera_command(ctx, CameraCommand::ZoomStep(1.0));
        ctx.request_repaint();
        return true;
    }
    if crate::commands::consume_command(ctx, table, Command::MapZoomOut, true) {
        viewport::push_camera_command(ctx, CameraCommand::ZoomStep(-1.0));
        ctx.request_repaint();
        return true;
    }
    if crate::commands::consume_command(ctx, table, Command::MapZoomReset, false) {
        viewport::push_camera_command(ctx, CameraCommand::Reset);
        ctx.request_repaint();
        return true;
    }

    // Customizable hold-to-pan bindings (default Shift + Arrow keys) smoothly pan the zoomed
    // camera in 8 directions with inertial coasting on release.
    let pan_bindings = [
        (Command::MapPanLeft, Vec2::new(-1.0, 0.0)),
        (Command::MapPanRight, Vec2::new(1.0, 0.0)),
        (Command::MapPanUp, Vec2::new(0.0, -1.0)),
        (Command::MapPanDown, Vec2::new(0.0, 1.0)),
    ]
    .map(|(cmd, axis)| {
        (
            crate::commands::spec_for(table, cmd).and_then(|s| s.binding),
            axis,
        )
    });
    let (pan_dir, dt) = ctx.input_mut(|i| {
        let mut dir = Vec2::ZERO;
        for (binding, axis) in pan_bindings {
            if let Some(b) = binding
                && b.is_held_and_consume(i)
            {
                dir += axis;
            }
        }
        (dir, i.unstable_dt)
    });
    if pan_dir != Vec2::ZERO && viewport::is_zoomed(ctx) {
        ctx.data_mut(|d| d.insert_temp(Id::new(TREEMAP_KEY_PAN_ACTIVE), true));
        viewport::push_camera_command(ctx, CameraCommand::KeyPan { dir: pan_dir, dt });
        ctx.request_repaint();
        return true;
    }
    release_treemap_key_pan(ctx);
    false
}

impl App {
    pub(super) fn handle_treemap_keys(&mut self, ctx: &Context, table: &[crate::commands::Spec]) {
        if handle_treemap_camera_keys(ctx, table) {
            return;
        }
        if let Some(reverse) = consume_tab(ctx) {
            c::set_keyboard_focus_visible(ctx, true);
            self.cycle_treemap_block(ctx, reverse);
            return;
        }
        let enter_or_open = crate::commands::consume_command(ctx, table, Command::OpenItem, false);
        let (back_up, esc, arrow) = ctx.input_mut(|i| {
            let dir = c::ARROWS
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
            if self.files.model.insights.picked.is_some() {
                self.dispatch(ctx, Action::Browse(Op::Extension(None)));
            } else if viewport::is_zoomed(ctx) {
                viewport::push_camera_command(ctx, CameraCommand::Reset);
                ctx.request_repaint();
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
        self.move_in_treemap(ctx, |leaves, current| {
            let len = leaves.len();
            let next = match current {
                Some(i) if reverse => (i + len - 1) % len,
                Some(i) => (i + 1) % len,
                None if reverse => len - 1,
                None => 0,
            };
            Some(leaves[next])
        });
    }

    fn navigate_treemap_block(&mut self, ctx: &Context, dir: NavDir) {
        self.move_in_treemap(ctx, |leaves, current| match current {
            Some(i) => pick_treemap_neighbor(leaves, leaves[i], dir),
            None => leaves.first().copied(),
        });
    }

    fn move_in_treemap(
        &mut self,
        ctx: &Context,
        select: impl FnOnce(&[Block], Option<usize>) -> Option<Block>,
    ) {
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
        if c.index(vol).is_none() {
            return;
        }
        let leaves: Vec<Block> = blocks.iter().copied().filter(|b| !b.expanded).collect();
        if leaves.is_empty() {
            return;
        }
        let cur = self
            .files
            .model
            .selected
            .primary
            .filter(|k| k.volume == vol)
            .and_then(|k| leaves.iter().position(|b| b.id == k.entry));
        if let Some(picked) = select(&leaves, cur) {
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
        let s = self.state.locale.strings();
        if let Err(e) = self
            .files
            .select(c, key, None, Modifiers::NONE, true, s)
            .and_then(|()| self.files.sync_quick_look(c))
        {
            self.error(ctx, &e);
        }
        viewport::push_camera_command(ctx, CameraCommand::FollowBlock(picked.id));
        ctx.request_repaint();
    }

    pub(super) fn handle_extensions_keys(
        &mut self,
        ctx: &Context,
        table: &[crate::commands::Spec],
    ) {
        let controls = if self.files.model.insights.picked.is_some() {
            4
        } else {
            2
        };
        if let ExtensionsFocus::Control(idx) = self.nav.extensions {
            if idx < controls {
                self.handle_extensions_control_keys(ctx, idx, controls);
                return;
            }
            self.nav.extensions = ExtensionsFocus::List;
        }
        if let Some(reverse) = consume_tab(ctx) {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.extensions = ExtensionsFocus::Control(if reverse { controls - 1 } else { 0 });
            ctx.request_repaint();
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
            if let Some(ext) = self.files.model.insights.picked.clone() {
                self.dispatch(
                    ctx,
                    Action::Browse(crate::app::search::Action::FindExtension(ext).op()),
                );
            }
            return;
        }
        let Some(action) = consume_list_key(ctx, table, Panel::Extensions, false, true) else {
            return;
        };
        c::set_keyboard_focus_visible(ctx, true);
        let Some(catalog) = crate::app::frame_read(ctx, &self.files.engine.catalog) else {
            return;
        };
        let Some((exts, _)) = crate::panels::extensions::distribution(&self.files.model, &catalog)
        else {
            return;
        };
        if exts.len() == 0 {
            return;
        }
        let current = self
            .files
            .model
            .insights
            .picked
            .as_ref()
            .and_then(|value| (0..exts.len()).find(|&i| exts.value(i) == value));
        let Some((target, ..)) = action.target(current, page, exts.len(), 0) else {
            return;
        };
        let picked = exts.value(target).to_vec();
        drop(catalog);
        self.files.model.insights.pick(Some(picked));
        self.files.model.selected.scroll_ext = Some(target);
        ctx.request_repaint();
    }

    fn handle_extensions_control_keys(&mut self, ctx: &Context, idx: u8, controls: u8) {
        let Some(key) = c::toolbar_key(ctx) else {
            return;
        };
        if key == ControlKey::Tab(false) {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.extensions = if idx + 1 < controls {
                ExtensionsFocus::Control(idx + 1)
            } else {
                ExtensionsFocus::List
            };
            ctx.request_repaint();
        } else if key == ControlKey::Tab(true) {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.extensions = if idx > 0 {
                ExtensionsFocus::Control(idx - 1)
            } else {
                ExtensionsFocus::List
            };
            ctx.request_repaint();
        } else if matches!(key, ControlKey::Arrow(c::NavDir::Down) | ControlKey::Esc) {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.extensions = ExtensionsFocus::List;
            ctx.request_repaint();
        } else if key == ControlKey::Activate {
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
