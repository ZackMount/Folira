use egui::{Id, Rect, Sense, Ui, pos2, vec2};
use fs_index::GlobalEntryId as Key;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};
use ui_kit::{
    components as c,
    motion::{Easing, WaveClock, request_repaint_if_visible, wave_ease},
    theme::{self, palette},
};

const EXIT_DURATION: f32 = 0.20;
const EXIT_STAGGER: f32 = 0.018;
const MAX_EXIT_STAGGER: f32 = 0.056;
const ENTER_DURATION: f32 = 0.21;
const ENTER_STAGGER: f32 = 0.013;
const MAX_ENTER_STAGGER: f32 = 0.090;
const MAX_DEPARTING_ROWS: usize = 24;
const MAX_ENTERING_ROWS: usize = 48;

#[derive(Clone)]
pub(super) struct TrackedRow {
    pub row_index: usize,
    pub key: Key,
    pub name: String,
    pub path: PathBuf,
    pub dir: bool,
    pub in_trash: bool,
    pub indent_x: f32,
}

#[derive(Clone)]
struct DepartingRow {
    key: Key,
    anchor_row: usize,
    name: String,
    path: PathBuf,
    dir: bool,
    in_trash: bool,
    indent_x: f32,
    clock: WaveClock,
    delay: f32,
}

#[derive(Clone, Copy)]
struct EnteringRow {
    clock: WaveClock,
    delay: f32,
    travel_y: f32,
}

#[derive(Clone, Default)]
struct ListExitState {
    context_hash: u64,
    data_rev: u64,
    scroll_row: usize,
    visible_len: usize,
    wholesale_epoch: u64,
    prev_visible: Vec<TrackedRow>,
    departing: Vec<DepartingRow>,
    entering: HashMap<Key, EnteringRow>,
}

/// Active per-frame handle returned by [`sync`], animating smooth row collapse on removal/narrowing,
/// staggered fade/slide-in on widening/restore/expand, and wholesale crossfade epochs when a list
/// replaces its visible viewport completely.
pub(super) struct ListExitFrame {
    state_id: Id,
    state: ListExitState,
    ghosts: Vec<(usize, f32, f32, usize)>,
    entering: HashMap<Key, (f32, f32)>,
}

impl ListExitFrame {
    #[must_use]
    pub(super) fn is_active(&self) -> bool {
        !self.ghosts.is_empty()
    }

    #[cfg(test)]
    #[must_use]
    pub(super) fn has_entering(&self) -> bool {
        !self.entering.is_empty()
    }

    /// Monotonic epoch incremented only on wholesale viewport replacements (`overlap == 0`),
    /// driving a single-pass crossfade on the list container without per-row blur overhead.
    #[cfg(test)]
    #[must_use]
    pub(super) fn wholesale_epoch(&self) -> u64 {
        self.state.wholesale_epoch
    }

    /// Returns `(opacity, vertical_offset_pt)` for an entering visible row (`(1.0, 0.0)` at rest).
    #[must_use]
    pub(super) fn enter_sample(&self, key: Key) -> (f32, f32) {
        self.entering.get(&key).copied().unwrap_or((1.0, 0.0))
    }

    /// Total remaining height (in points) of all collapsing departing rows anchored at or above
    /// `row_index`, keeping the gliding selection pill aligned as surviving rows glide up.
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

    /// Allocate and paint any departing rows anchored at or past the end of the visible range.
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
        if !self.ghosts.is_empty() || !self.entering.is_empty() {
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

/// Current wholesale replacement epoch stored for `id` (used before rendering rows so the parent
/// container crossfades cleanly on full result swaps such as Files <-> Folders or Clear All).
#[must_use]
pub(super) fn current_wholesale_epoch(ctx: &egui::Context, id: Id) -> u64 {
    ctx.data(|d| {
        d.get_temp::<ListExitState>(id.with("list-exit-state"))
            .map_or(0, |s| s.wholesale_epoch)
    })
}

/// Synchronize a virtualized list's visible rows against the previous frame and drive low-cost
/// enter/exit animations:
/// - Live deletion or incremental query/filter narrowing (`overlap > 0`): vanished rows collapse
///   smoothly while surviving rows glide into place.
/// - Query widening, clear-all restore, or folder expand: newly visible rows stagger-fade in.
/// - Wholesale viewport swap (`overlap == 0`): bumps `wholesale_epoch` for a single departing
///   blur-fade crossfade while incoming rows cascade in cleanly.
/// - Steady frames and pure scrolling run in O(1) with zero allocations.
pub(super) fn sync<FBuild>(
    ctx: &egui::Context,
    spec: ListExitSync,
    build_visible: FBuild,
    live_exit: Option<&dyn Fn(Key) -> bool>,
) -> ListExitFrame
where
    FBuild: FnOnce() -> Vec<TrackedRow>,
{
    let state_id = spec.id.with("list-exit-state");
    let mut state =
        ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<ListExitState>(state_id)));

    // O(1) steady-state fast path when nothing changed and no row animation is active.
    if state.departing.is_empty()
        && state.entering.is_empty()
        && state.context_hash == spec.context_hash
        && state.data_rev == spec.data_rev
        && state.scroll_row == spec.scroll_row
        && state.visible_len == spec.visible_len
    {
        return ListExitFrame {
            state_id,
            state,
            ghosts: Vec::new(),
            entering: HashMap::new(),
        };
    }

    let had_prev = !state.prev_visible.is_empty();
    let same_context = state.context_hash == spec.context_hash && had_prev;
    let context_changed = had_prev && state.context_hash != spec.context_hash;
    let small_scroll = spec.scroll_row.abs_diff(state.scroll_row) <= 2;
    let motion_on = theme::look(ctx).motion.lists.selection_glide;

    let current = build_visible();
    let mut curr_map = HashMap::with_capacity(current.len());
    for row in &current {
        curr_map.insert(row.key, row.row_index);
    }

    // Cancel any departing ghost whose entry immediately re-entered (e.g. type then backspace).
    state.departing.retain(|g| !curr_map.contains_key(&g.key));

    if !context_changed && !small_scroll {
        // Pure fast scroll: keep 1:1 locked to viewport with zero ghost or enter lag.
        state.departing.clear();
        state.entering.clear();
    } else if motion_on && let Some(clock) = WaveClock::start(ctx) {
        if same_context
            && small_scroll
            && let Some(is_gone) = live_exit
        {
            spawn_departing(
                &mut state,
                &curr_map,
                spec.scroll_row,
                spec.total_rows,
                clock,
                is_gone,
            );
            if state.data_rev != spec.data_rev && spec.scroll_row == state.scroll_row {
                spawn_entering(&mut state, &current, clock, -6.0);
            }
        } else if context_changed {
            let overlap = state
                .prev_visible
                .iter()
                .filter(|p| curr_map.contains_key(&p.key))
                .count();
            if overlap > 0 {
                spawn_departing(
                    &mut state,
                    &curr_map,
                    spec.scroll_row,
                    spec.total_rows,
                    clock,
                    &mut |_| true,
                );
                let travel = if current.len() >= state.prev_visible.len() {
                    7.0
                } else {
                    -5.0
                };
                spawn_entering(&mut state, &current, clock, travel);
            } else {
                // Wholesale swap (e.g. Files <-> Folders, sort change, clear-all to different top rows):
                // never spawn fake individual deletion ghosts; bump epoch for 1 container crossfade.
                state.departing.clear();
                state.entering.clear();
                if !current.is_empty() {
                    state.wholesale_epoch = state.wholesale_epoch.wrapping_add(1);
                    spawn_entering(&mut state, &current, clock, 8.0);
                }
            }
        }
    } else if context_changed {
        state.departing.clear();
        state.entering.clear();
    }

    state.context_hash = spec.context_hash;
    state.data_rev = spec.data_rev;
    state.scroll_row = spec.scroll_row;
    state.visible_len = spec.visible_len;
    state.prev_visible = current;

    let ghosts = advance_departing(ctx, &mut state.departing, spec.total_rows);
    let entering = advance_entering(ctx, &mut state.entering);

    ListExitFrame {
        state_id,
        state,
        ghosts,
        entering,
    }
}

fn spawn_departing(
    state: &mut ListExitState,
    curr_map: &HashMap<Key, usize>,
    scroll_row: usize,
    total_rows: usize,
    clock: WaveClock,
    mut allow_exit: impl FnMut(Key) -> bool,
) {
    let mut spawned = 0usize;
    for (pos, prev) in state.prev_visible.iter().enumerate() {
        if curr_map.contains_key(&prev.key) || !allow_exit(prev.key) {
            continue;
        }
        if state.departing.iter().any(|g| g.key == prev.key) {
            continue;
        }
        let anchor_row = resolve_anchor(&state.prev_visible, pos, curr_map, scroll_row);
        let delay = (spawned as f32 * EXIT_STAGGER).min(MAX_EXIT_STAGGER);
        state.departing.push(DepartingRow {
            key: prev.key,
            anchor_row: anchor_row.min(total_rows),
            name: prev.name.clone(),
            path: prev.path.clone(),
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

fn spawn_entering(
    state: &mut ListExitState,
    current: &[TrackedRow],
    clock: WaveClock,
    travel_y: f32,
) {
    let prev_keys: HashSet<Key> = state.prev_visible.iter().map(|r| r.key).collect();
    let mut rank = 0usize;
    for row in current {
        if prev_keys.contains(&row.key) || state.entering.contains_key(&row.key) {
            continue;
        }
        if state.entering.len() >= MAX_ENTERING_ROWS {
            break;
        }
        let delay = (rank as f32 * ENTER_STAGGER).min(MAX_ENTER_STAGGER);
        state.entering.insert(
            row.key,
            EnteringRow {
                clock,
                delay,
                travel_y,
            },
        );
        rank += 1;
    }
}

fn advance_departing(
    ctx: &egui::Context,
    departing: &mut Vec<DepartingRow>,
    total_rows: usize,
) -> Vec<(usize, f32, f32, usize)> {
    let mut ghosts = Vec::new();
    let mut keep = Vec::with_capacity(departing.len());
    for mut g in departing.drain(..) {
        g.anchor_row = g.anchor_row.min(total_rows);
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
    *departing = keep;
    ghosts
}

fn advance_entering(
    ctx: &egui::Context,
    entering: &mut HashMap<Key, EnteringRow>,
) -> HashMap<Key, (f32, f32)> {
    if entering.is_empty() {
        return HashMap::new();
    }
    let mut active = HashMap::with_capacity(entering.len());
    entering.retain(|&key, e| {
        let Some(elapsed) = e.clock.elapsed(ctx) else {
            return false;
        };
        let t = wave_ease(elapsed, e.delay, ENTER_DURATION, Easing::EaseOutCubic);
        if t >= 1.0 {
            return false;
        }
        let alpha = t.clamp(0.0, 1.0);
        let dy = e.travel_y * (1.0 - alpha);
        active.insert(key, (alpha, dy));
        true
    });
    active
}

/// Clear any active departing/entering row animations (e.g. on volume/root change).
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

/// Render a collapsing departing row using pure alpha + translation (zero extra GPU blur passes
/// so collapsing 20 filtered rows stays locked at 120 FPS with minimal GPU work).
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
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let clip = slot.intersect(ui.clip_rect());
    if !clip.is_positive() {
        return;
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(slot));
    child.set_clip_rect(clip);
    child.set_opacity(alpha);
    let wash = if ghost.in_trash {
        p.red.gamma_multiply(0.11)
    } else {
        p.surface1.gamma_multiply(0.35)
    };
    child.painter().rect_filled(slot, 0., wash);

    let dx = -8.0 * progress;
    let virtual_row = Rect::from_min_size(
        pos2(slot.left() + dx, slot.center().y - row_h * 0.5),
        vec2(width, row_h),
    );
    let icon_center = pos2(
        virtual_row.left() + ghost.indent_x + theme::PAD,
        virtual_row.center().y,
    );
    let icon_rect = Rect::from_center_size(icon_center, egui::Vec2::splat(theme::ICON));
    c::paint_entry_icon(
        child.painter(),
        icon_rect,
        &ghost.path,
        ghost.dir,
        ghost.in_trash,
    );

    let text_left = icon_center.x + theme::ICON * 0.5 + 4.;
    let text_right = (virtual_row.left() + name_col_width).max(text_left + 16.);
    let text_rect = Rect::from_min_max(
        pos2(text_left, virtual_row.top()),
        pos2(text_right.min(virtual_row.right()), virtual_row.bottom()),
    );
    if text_rect.is_positive() {
        let ink = if ghost.in_trash { p.red } else { p.text };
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
            path: PathBuf::from(format!("/tmp/{name}")),
            dir: false,
            in_trash: false,
            indent_x: 0.,
        }
    }

    fn sync_at(
        ctx: &egui::Context,
        list_id: Id,
        time: f64,
        context_hash: u64,
        data_rev: u64,
        rows: &[TrackedRow],
        gone: Key,
    ) -> (bool, bool, u64, f32, f32) {
        let mut res = (false, false, 0, 0.0, 0.0);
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
                        context_hash,
                        data_rev,
                        scroll_row: 0,
                        visible_len: len,
                        total_rows: len,
                    },
                    || rows.to_vec(),
                    Some(&|k| k == gone),
                );
                res = (
                    frame.is_active(),
                    frame.has_entering(),
                    frame.wholesale_epoch(),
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

        let (active0, ..) = sync_at(&ctx, list_id, 0.0, 42, 1, &initial, key(99));
        assert!(!active0);

        let (active1, _, _, off0, start_offset) =
            sync_at(&ctx, list_id, 0.05, 42, 2, &after, key(2));
        assert!(active1, "deleted visible row should spawn ghost");
        assert_eq!(off0, 0.0);
        assert!(
            start_offset > row_h * 0.45 && start_offset < row_h,
            "initial collapse offset should launch smoothly below row_h, got {start_offset}"
        );

        let (active_mid, _, _, _, mid_offset) = sync_at(&ctx, list_id, 0.14, 42, 2, &after, key(2));
        assert!(active_mid);
        assert!(mid_offset > 0.25 && mid_offset < start_offset - 1.0);

        let (active_end, _, _, _, end_offset) = sync_at(&ctx, list_id, 0.50, 42, 2, &after, key(2));
        assert!(!active_end);
        assert_eq!(end_offset, 0.0);
    }

    #[test]
    fn query_narrowing_widening_and_wholesale_swaps_animate_distinctly() {
        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look::default();
        ui_kit::tokens::apply(&ctx, look, ui_kit::tokens::Palette::new(false, look.accent));
        let list_id = Id::new("query-transition-list");

        let full = [
            row(0, 1, "alpha.rs"),
            row(1, 2, "beta.rs"),
            row(2, 3, "apex.rs"),
        ];
        let narrowed = [row(0, 1, "alpha.rs"), row(1, 3, "apex.rs")];
        let swapped = [row(0, 9, "folder_only")];

        let _ = sync_at(&ctx, list_id, 0.0, 100, 1, &full, key(99));

        // Typing narrows (overlap > 0): beta.rs smoothly collapses out, epoch stays 0.
        let (exiting, entering, epoch_n, _, off1) =
            sync_at(&ctx, list_id, 0.05, 101, 2, &narrowed, key(99));
        assert!(exiting && !entering && epoch_n == 0 && off1 > 1.0);

        // Backspacing widens (overlap > 0): beta.rs cancels its exit ghost and enters smoothly!
        let (_, entering_w, epoch_w, _, _) = sync_at(&ctx, list_id, 0.10, 100, 3, &full, key(99));
        assert!(entering_w && epoch_w == 0);

        // Wholesale swap (overlap == 0, e.g. Files -> Folders): no fake collapse ghosts, bumps epoch.
        let (exiting_s, entering_s, epoch_s, _, _) =
            sync_at(&ctx, list_id, 0.20, 200, 4, &swapped, key(99));
        assert!(!exiting_s && entering_s && epoch_s == 1);
    }
}
