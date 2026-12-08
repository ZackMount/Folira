use egui::{Id, Rect, Sense, Ui, pos2, vec2};
use fs_index::GlobalEntryId as Key;
use std::collections::HashMap;
use ui_kit::{
    components as c,
    motion::{Easing, WaveClock, request_repaint_if_visible, wave_ease},
    theme::{self, palette},
};

const EXIT_DURATION: f32 = 0.22;
const EXIT_STAGGER: f32 = 0.022;
const MAX_STAGGER: f32 = 0.066;
const MAX_DEPARTING_ROWS: usize = 24;

#[derive(Clone)]
pub(super) struct TrackedRow {
    pub row_index: usize,
    pub key: Key,
    pub name: String,
    pub dir: bool,
    pub in_trash: bool,
    pub indent_x: f32,
}

#[derive(Clone)]
struct DepartingRow {
    key: Key,
    anchor_row: usize,
    name: String,
    dir: bool,
    in_trash: bool,
    indent_x: f32,
    clock: WaveClock,
    delay: f32,
}

#[derive(Clone, Default)]
struct ListExitState {
    context_hash: u64,
    data_rev: u64,
    scroll_row: usize,
    visible_len: usize,
    prev_visible: Vec<TrackedRow>,
    departing: Vec<DepartingRow>,
}

/// Active per-frame handle returned by [`ListExitTracker::sync`], used to reserve smoothly
/// collapsing vertical space and paint fading ghost rows for permanently vanished entries.
pub(super) struct ListExitFrame {
    state_id: Id,
    state: ListExitState,
    ghosts: Vec<(usize, f32, f32, usize)>,
}

impl ListExitFrame {
    #[must_use]
    pub(super) fn is_active(&self) -> bool {
        !self.ghosts.is_empty()
    }

    /// Total remaining height (in points) of all collapsing departing rows anchored at or above
    /// `row_index`, used to keep the gliding selection pill aligned as surviving rows glide up.
    #[must_use]
    pub(super) fn offset_above_row(&self, row_index: usize, row_h: f32) -> f32 {
        self.ghosts
            .iter()
            .filter(|(anchor, ..)| *anchor <= row_index)
            .map(|(_, rem, ..)| rem * row_h)
            .sum()
    }

    /// Allocate and paint any collapsing departing rows anchored right before `row_index`.
    pub(super) fn paint_before_row(
        &self,
        ui: &mut Ui,
        row_index: usize,
        width: f32,
        row_h: f32,
        name_col_width: f32,
    ) {
        for &(anchor, rem, progress, idx) in &self.ghosts {
            if anchor == row_index {
                paint_ghost_row(
                    ui,
                    &self.state.departing[idx],
                    width,
                    row_h,
                    name_col_width,
                    rem,
                    progress,
                );
            }
        }
    }

    /// Allocate and paint any departing rows anchored at or past the end of the visible range
    /// (including when the last row or entire list vanishes).
    pub(super) fn paint_trailing(
        &self,
        ui: &mut Ui,
        first_unpainted_row: usize,
        width: f32,
        row_h: f32,
        name_col_width: f32,
    ) {
        for &(anchor, rem, progress, idx) in &self.ghosts {
            if anchor >= first_unpainted_row {
                paint_ghost_row(
                    ui,
                    &self.state.departing[idx],
                    width,
                    row_h,
                    name_col_width,
                    rem,
                    progress,
                );
            }
        }
    }

    pub(super) fn finish(self, ctx: &egui::Context) {
        if !self.ghosts.is_empty() {
            request_repaint_if_visible(ctx);
        }
        ctx.data_mut(|d| d.insert_temp(self.state_id, self.state));
    }
}

#[derive(Clone, Copy)]
pub(super) struct ListExitSync {
    pub id: Id,
    pub context_hash: u64,
    pub data_rev: u64,
    pub scroll_row: usize,
    pub visible_len: usize,
    pub total_rows: usize,
}

/// Synchronize a virtualized list's visible rows against the previous frame and spawn smooth
/// collapsing exit animations for entries that permanently vanished from the same view.
///
/// Steady idle frames with no revision/scroll change and no active ghosts execute in O(1) with
/// zero allocations or string clones.
pub(super) fn sync<FBuild, FGone>(
    ctx: &egui::Context,
    spec: ListExitSync,
    build_visible: FBuild,
    mut is_gone: FGone,
) -> ListExitFrame
where
    FBuild: FnOnce() -> Vec<TrackedRow>,
    FGone: FnMut(Key) -> bool,
{
    let state_id = spec.id.with("list-exit-state");
    let mut state =
        ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<ListExitState>(state_id)));

    // O(1) steady-state fast path when nothing changed and no exit animation is running.
    if state.departing.is_empty()
        && state.context_hash == spec.context_hash
        && state.data_rev == spec.data_rev
        && state.scroll_row == spec.scroll_row
        && state.visible_len == spec.visible_len
    {
        return ListExitFrame {
            state_id,
            state,
            ghosts: Vec::new(),
        };
    }

    let same_context = state.context_hash == spec.context_hash && !state.prev_visible.is_empty();
    let small_scroll = spec.scroll_row.abs_diff(state.scroll_row) <= 2;

    if !same_context || !small_scroll {
        state.departing.clear();
    }

    let current = build_visible();
    if same_context && small_scroll {
        let mut curr_map = HashMap::with_capacity(current.len());
        for row in &current {
            curr_map.insert(row.key, row.row_index);
        }
        if let Some(clock) = WaveClock::start(ctx) {
            let mut spawned = 0usize;
            for (pos, prev) in state.prev_visible.iter().enumerate() {
                if curr_map.contains_key(&prev.key) || !is_gone(prev.key) {
                    continue;
                }
                if state.departing.iter().any(|g| g.key == prev.key) {
                    continue;
                }
                let anchor_row =
                    resolve_anchor(&state.prev_visible, pos, &curr_map, spec.scroll_row);
                let delay = (spawned as f32 * EXIT_STAGGER).min(MAX_STAGGER);
                state.departing.push(DepartingRow {
                    key: prev.key,
                    anchor_row: anchor_row.min(spec.total_rows),
                    name: prev.name.clone(),
                    dir: prev.dir,
                    in_trash: prev.in_trash,
                    indent_x: prev.indent_x,
                    clock,
                    delay,
                });
                spawned += 1;
            }
            while state.departing.len() > MAX_DEPARTING_ROWS {
                state.departing.remove(0);
            }
        }
    }

    state.context_hash = spec.context_hash;
    state.data_rev = spec.data_rev;
    state.scroll_row = spec.scroll_row;
    state.visible_len = spec.visible_len;
    state.prev_visible = current;

    let mut ghosts = Vec::new();
    let mut keep = Vec::with_capacity(state.departing.len());
    for mut g in state.departing.drain(..) {
        g.anchor_row = g.anchor_row.min(spec.total_rows);
        let Some(elapsed) = g.clock.elapsed(ctx) else {
            continue;
        };
        let t = wave_ease(elapsed, g.delay, EXIT_DURATION, Easing::EaseOutCubic);
        if t >= 1.0 {
            continue;
        }
        let idx = keep.len();
        ghosts.push((g.anchor_row, (1.0 - t).max(0.0), t, idx));
        keep.push(g);
    }
    state.departing = keep;

    ListExitFrame {
        state_id,
        state,
        ghosts,
    }
}

/// Clear any active departing row ghosts (e.g. on scroll reset or filter/root switch).
pub(super) fn forget(ctx: &egui::Context, id: Id) {
    ctx.data_mut(|d| d.remove::<ListExitState>(id.with("list-exit-state")));
}

fn resolve_anchor(
    prev_visible: &[TrackedRow],
    vanished_pos: usize,
    curr_map: &HashMap<Key, usize>,
    scroll_row: usize,
) -> usize {
    for row in &prev_visible[vanished_pos + 1..] {
        if let Some(&new_idx) = curr_map.get(&row.key) {
            return new_idx;
        }
    }
    for row in prev_visible[..vanished_pos].iter().rev() {
        if let Some(&new_idx) = curr_map.get(&row.key) {
            return new_idx + 1;
        }
    }
    scroll_row
}

fn paint_ghost_row(
    ui: &mut Ui,
    ghost: &DepartingRow,
    width: f32,
    row_h: f32,
    name_col_width: f32,
    rem: f32,
    progress: f32,
) {
    let height = (row_h * rem).max(0.0);
    if height <= 0.25 {
        return;
    }
    let (slot, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let alpha = (1.0 - progress).powf(1.35);
    if alpha <= 0.01 {
        return;
    }
    let p = palette(ui.ctx());
    let clip = slot.intersect(ui.clip_rect());
    if !clip.is_positive() {
        return;
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(slot));
    child.set_clip_rect(clip);
    let wash = if ghost.in_trash {
        p.red.gamma_multiply(0.11 * alpha)
    } else {
        p.surface1.gamma_multiply(0.45 * alpha)
    };
    child.painter().rect_filled(slot, 0., wash);

    let dx = -10.0 * progress;
    let virtual_row = Rect::from_min_size(
        pos2(slot.left() + dx, slot.center().y - row_h * 0.5),
        vec2(width, row_h),
    );
    let icon_center = pos2(
        virtual_row.left() + ghost.indent_x + theme::PAD,
        virtual_row.center().y,
    );
    let icon_rect = Rect::from_center_size(icon_center, egui::Vec2::splat(theme::ICON));
    let icon_color = if ghost.in_trash {
        p.red
    } else if ghost.dir {
        p.blue
    } else {
        p.overlay
    }
    .gamma_multiply(alpha);
    c::icon_at(
        &child,
        icon_rect,
        if ghost.dir {
            c::Icon::Folder
        } else {
            c::Icon::File
        },
        icon_color,
    );

    let text_left = icon_center.x + theme::ICON * 0.5 + 4.;
    let text_right = (virtual_row.left() + name_col_width).max(text_left + 16.);
    let text_rect = Rect::from_min_max(
        pos2(text_left, virtual_row.top()),
        pos2(text_right.min(virtual_row.right()), virtual_row.bottom()),
    );
    if text_rect.is_positive() {
        let ink = if ghost.in_trash { p.red } else { p.text }.gamma_multiply(alpha);
        if ghost.in_trash {
            c::table_cell_strikethrough(&child, text_rect, &ghost.name, ink, false);
        } else {
            c::table_cell(&child, text_rect, &ghost.name, ink, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs_index::{EntryId, VolumeId};

    fn key(id: u32) -> Key {
        Key {
            volume: VolumeId(1),
            entry: EntryId(id),
        }
    }

    fn row(idx: usize, id: u32, name: &str) -> TrackedRow {
        TrackedRow {
            row_index: idx,
            key: key(id),
            name: name.to_owned(),
            dir: false,
            in_trash: false,
            indent_x: 0.,
        }
    }

    fn sync_at(
        ctx: &egui::Context,
        list_id: Id,
        time: f64,
        data_rev: u64,
        rows: &[TrackedRow],
        gone: Key,
    ) -> (bool, f32, f32) {
        let mut res = (false, 0.0, 0.0);
        let len = rows.len();
        let _ = ctx.run(
            egui::RawInput {
                time: Some(time),
                ..Default::default()
            },
            |ctx| {
                let frame = sync(
                    ctx,
                    ListExitSync {
                        id: list_id,
                        context_hash: 42,
                        data_rev,
                        scroll_row: 0,
                        visible_len: len,
                        total_rows: len,
                    },
                    || rows.to_vec(),
                    |k| k == gone,
                );
                res = (
                    frame.is_active(),
                    frame.offset_above_row(0, 26.0),
                    frame.offset_above_row(1, 26.0),
                );
                frame.finish(ctx);
            },
        );
        res
    }

    #[test]
    fn vanished_live_rows_spawn_collapsing_ghosts_and_settle_to_idle() {
        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look::default();
        ui_kit::tokens::apply(&ctx, look, ui_kit::tokens::Palette::new(false, look.accent));
        let list_id = Id::new("exit-test-list");
        let row_h = 26.0_f32;
        let initial = [
            row(0, 1, "a.txt"),
            row(1, 2, "b.txt"),
            row(2, 3, "c.txt"),
            row(3, 4, "d.txt"),
        ];
        let after = [row(0, 1, "a.txt"), row(1, 3, "c.txt"), row(2, 4, "d.txt")];

        let (active0, _, _) = sync_at(&ctx, list_id, 0.0, 1, &initial, key(99));
        assert!(!active0);

        let (active1, off0, start_offset) = sync_at(&ctx, list_id, 0.05, 2, &after, key(2));
        assert!(active1, "deleted visible row should spawn ghost");
        assert_eq!(off0, 0.0);
        assert!(
            start_offset > row_h * 0.45 && start_offset < row_h,
            "initial collapse offset should launch smoothly below row_h, got {start_offset}"
        );

        let (active_mid, _, mid_offset) = sync_at(&ctx, list_id, 0.14, 2, &after, key(2));
        assert!(active_mid);
        assert!(
            mid_offset > 0.25 && mid_offset < start_offset - 1.0,
            "expected smooth partial collapse mid-flight, got mid={mid_offset} start={start_offset}"
        );

        let (active_end, _, end_offset) = sync_at(&ctx, list_id, 0.50, 2, &after, key(2));
        assert!(
            !active_end,
            "ghost must settle completely after EXIT_DURATION"
        );
        assert_eq!(end_offset, 0.0);
    }

    #[test]
    fn changing_query_or_sort_context_never_spawns_fake_exit_ghosts() {
        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look::default();
        ui_kit::tokens::apply(&ctx, look, ui_kit::tokens::Palette::new(false, look.accent));
        let list_id = Id::new("exit-context-switch");

        let _ = ctx.run(
            egui::RawInput {
                time: Some(0.0),
                ..Default::default()
            },
            |ctx| {
                let frame = sync(
                    ctx,
                    ListExitSync {
                        id: list_id,
                        context_hash: 100,
                        data_rev: 1,
                        scroll_row: 0,
                        visible_len: 2,
                        total_rows: 2,
                    },
                    || vec![row(0, 1, "a.txt"), row(1, 2, "b.txt")],
                    |_| false,
                );
                frame.finish(ctx);
            },
        );

        let _ = ctx.run(
            egui::RawInput {
                time: Some(0.05),
                ..Default::default()
            },
            |ctx| {
                let frame = sync(
                    ctx,
                    ListExitSync {
                        id: list_id,
                        context_hash: 200,
                        data_rev: 2,
                        scroll_row: 0,
                        visible_len: 1,
                        total_rows: 1,
                    },
                    || vec![row(0, 9, "other.txt")],
                    |_| true,
                );
                assert!(
                    !frame.is_active(),
                    "switching query/sort/root context must never produce fake deletion ghosts"
                );
                frame.finish(ctx);
            },
        );
    }
}
