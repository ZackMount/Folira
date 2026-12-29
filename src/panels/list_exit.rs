use egui::{Id, Rect, Sense, Ui, pos2, vec2};
use fs_index::GlobalEntryId as EntryKey;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};
use ui_kit::{
    components as c,
    motion::{RowDeparture, WaveClock, request_repaint_if_visible},
    theme::{self, palette},
};

const MAX_DEPARTING_ROWS: usize = 24;
const MAX_ENTERING_ROWS: usize = 48;

// Only the caller's stable file identity should register an interactive widget.
pub(super) fn allocate_row(ui: &mut Ui, size: egui::Vec2) -> Rect {
    let (_, rect) = ui.allocate_space(size);
    ui.layout().align_size_within_rect(size, rect)
}

#[cfg(test)]
pub(super) fn record_row(ctx: &egui::Context, key: EntryKey, rect: Rect) {
    let id = Id::new("deletion-test-rects");
    ctx.data_mut(|d| {
        if let Some(rows) = d.get_temp_mut_or_insert_with::<Option<Vec<(u32, Rect)>>>(id, || None) {
            rows.push((key.entry.0, rect));
        }
    });
}

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
pub(super) enum Key {
    Entry(EntryKey),
    Extension(Id),
}

impl Key {
    pub(super) fn gone(self, catalog: &crate::engine::Catalog) -> bool {
        matches!(self, Self::Entry(k) if !catalog.live(k))
    }
}

#[derive(Clone)]
pub(super) enum RowIcon {
    File(PathBuf, bool),
    Swatch(egui::Color32),
}

#[derive(Clone)]
pub(super) struct TrackedRow {
    pub row_index: usize,
    pub key: Key,
    pub name: String,
    pub icon: RowIcon,
    pub in_trash: bool,
    pub indent_x: f32,
}

#[derive(Clone)]
struct DepartingRow {
    key: Key,
    anchor_row: usize,
    name: String,
    icon: RowIcon,
    in_trash: bool,
    indent_x: f32,
    clock: WaveClock,
    rank: usize,
}

#[derive(Clone, Copy)]
struct EnteringRow {
    clock: WaveClock,
    rank: usize,
    travel_y: f32,
}

#[derive(Clone, Default)]
struct ListExitState {
    context_hash: u64,
    data_rev: u64,
    scroll_row: usize,
    visible_len: usize,
    total_rows: usize,
    wholesale_epoch: u64,
    prev_visible: Vec<TrackedRow>,
    departing: Vec<DepartingRow>,
    painted: Vec<(usize, RowDeparture)>,
    entering: HashMap<Key, EnteringRow>,
}

/// Active per-frame handle returned by [`sync`], animating smooth row collapse on removal/narrowing,
/// staggered fade/slide-in on widening/restore/expand, and wholesale crossfade epochs when a list
/// replaces its visible viewport completely.
pub(super) struct ListExitFrame {
    state_id: Id,
    state: ListExitState,
    ghosts: Vec<(usize, RowDeparture)>,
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
            .map(|(_, frame)| frame.remaining * row_h)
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
        self.paint_matching(ui, width, row_h, name_col_width, |anchor| {
            anchor == row_index
        });
    }

    pub(super) fn paint_trailing(
        &self,
        ui: &mut Ui,
        first_unpainted_row: usize,
        width: f32,
        row_h: f32,
        name_col_width: f32,
    ) {
        self.paint_matching(ui, width, row_h, name_col_width, |anchor| {
            anchor >= first_unpainted_row
        });
    }

    fn paint_matching(
        &self,
        ui: &mut Ui,
        width: f32,
        row_h: f32,
        name_col_width: f32,
        matches: impl Fn(usize) -> bool,
    ) {
        for (&(anchor, frame), ghost) in self.ghosts.iter().zip(&self.state.departing) {
            if matches(anchor) {
                paint_ghost_row(ui, ghost, width, row_h, name_col_width, frame);
            }
        }
    }

    pub(super) fn finish(mut self, ctx: &egui::Context) {
        if !self.ghosts.is_empty() || !self.entering.is_empty() {
            request_repaint_if_visible(ctx);
        }
        self.state.painted = self.ghosts;
        ctx.data_mut(|d| d.insert_temp(self.state_id, self.state));
    }
}

/// Map a drag spanning animated rows back to the compact, selectable content.
/// A collapsing row has no selectable area, even before its opacity reaches zero.
pub(super) fn live_span(
    ctx: &egui::Context,
    id: Id,
    row_h: f64,
    start: f64,
    end: f64,
) -> (f64, f64) {
    ctx.data_mut(|d| {
        let s = d.get_temp_mut_or_default::<ListExitState>(id.with("list-exit-state"));
        let map = |mut y: f64| {
            for (anchor, frame) in &s.painted {
                let top = *anchor as f64 * row_h;
                if y <= top {
                    break;
                }
                y = (y - f64::from(frame.remaining) * row_h).max(top);
            }
            y
        };
        (map(start), map(end))
    })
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

/// Read only the generation. Cloning this state would also clone all
/// visible names, paths, and in-flight exits on every repaint.
#[must_use]
pub(super) fn current_wholesale_epoch(ctx: &egui::Context, id: Id) -> u64 {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<ListExitState>(id.with("list-exit-state"))
            .wholesale_epoch
    })
}

/// Preserve the first visible item and its fractional offset when rows disappear
/// above it. Search only the range that can have shifted into this viewport.
pub(super) fn anchored_offset(
    ctx: &egui::Context,
    id: Id,
    context: u64,
    total: usize,
    offset: f64,
    row_h: f32,
    find: impl FnOnce(EntryKey, std::ops::Range<usize>) -> Option<usize>,
) -> Option<f64> {
    if offset < f64::from(row_h)
        || ctx.input(|i| i.pointer.any_down() || i.raw_scroll_delta != egui::Vec2::ZERO)
    {
        return None;
    }
    let (key, index, count) = ctx.data_mut(|d| {
        let s = d.get_temp_mut_or_default::<ListExitState>(id.with("list-exit-state"));
        let row = s.prev_visible.first()?;
        let Key::Entry(key) = row.key else {
            return None;
        };
        (context == s.context_hash && s.total_rows > total).then_some((
            key,
            row.row_index,
            s.total_rows,
        ))
    })?;
    let left = index.saturating_sub(count - total);
    let after = find(key, left..(index + 1).min(total))?;
    (after < index).then(|| (offset - (index - after) as f64 * f64::from(row_h)).max(0.))
}

/// Synchronize a virtualized list's visible rows against the previous frame and drive low-cost
/// enter/exit animations:
/// - Live deletion or incremental query/filter narrowing (`overlap > 0`): vanished rows collapse
///   smoothly while surviving rows glide into place.
/// - Query widening, clear-all restore, or folder expand: newly visible rows stagger-fade in.
/// - Wholesale viewport swap (`overlap == 0`): bumps `wholesale_epoch` for a single departing
///   blur-fade crossfade while incoming rows cascade in cleanly.
/// - Idle frames reuse the previous visible rows. Scrolling only touches the new viewport.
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

    // Display-link ticks move existing rows without rebuilding file paths.
    let motion_on = theme::look(ctx).motion.lists.selection_glide;
    if state.context_hash == spec.context_hash
        && state.data_rev == spec.data_rev
        && state.scroll_row == spec.scroll_row
        && state.visible_len == spec.visible_len
        && state.total_rows == spec.total_rows
    {
        return sample(ctx, state_id, state, spec.total_rows, motion_on);
    }

    let had_prev = !state.prev_visible.is_empty();
    let same_context = state.context_hash == spec.context_hash && had_prev;
    let context_changed = had_prev && state.context_hash != spec.context_hash;
    let small_scroll = spec.scroll_row.abs_diff(state.scroll_row) <= 2;
    let current = build_visible();
    // Ordinary scrolling still refreshes the snapshot for the next deletion.
    // Only changed rows and existing ghosts need a key-to-position lookup.
    let mut curr_map = HashMap::new();
    if context_changed || state.data_rev != spec.data_rev || !state.departing.is_empty() {
        curr_map.extend(current.iter().map(|row| (row.key, row.row_index)));
    }

    // Keep in-flight exits attached to their surviving neighbour across rapid
    // deletes. Reusing the previous absolute slot can open a second gap.
    state.departing.retain_mut(|g| {
        if curr_map.contains_key(&g.key) || g.anchor_row < spec.scroll_row {
            return false;
        }
        let pos = state
            .prev_visible
            .partition_point(|p| p.row_index < g.anchor_row);
        g.anchor_row = resolve_anchor(&state.prev_visible, pos, &curr_map, spec.scroll_row);
        true
    });

    if !context_changed && !small_scroll {
        // Pure fast scroll: keep 1:1 locked to viewport with zero ghost or enter lag.
        state.departing.clear();
        state.entering.clear();
    } else if motion_on && let Some(clock) = WaveClock::start(ctx) {
        if same_context
            && small_scroll
            && state.data_rev != spec.data_rev
            && let Some(is_gone) = live_exit
        {
            let shrinking = spec.total_rows < state.total_rows;
            spawn_departing(
                &mut state,
                &curr_map,
                spec.scroll_row,
                spec.total_rows,
                clock,
                |key| (!matches!(key, Key::Extension(_)) || shrinking) && is_gone(key),
            );
            if spec.scroll_row == state.scroll_row {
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
    state.total_rows = spec.total_rows;
    state.prev_visible = current;

    sample(ctx, state_id, state, spec.total_rows, motion_on)
}

fn sample(
    ctx: &egui::Context,
    state_id: Id,
    mut state: ListExitState,
    total: usize,
    motion_on: bool,
) -> ListExitFrame {
    if !motion_on {
        state.departing.clear();
        state.entering.clear();
    }
    state.departing.sort_by_key(|g| g.anchor_row);
    let ghosts = advance_departing(
        ctx,
        &mut state.departing,
        total,
        std::mem::take(&mut state.painted),
    );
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
        state.departing.push(DepartingRow {
            key: prev.key,
            anchor_row: anchor_row.min(total_rows),
            name: prev.name.clone(),
            icon: prev.icon.clone(),
            in_trash: prev.in_trash,
            indent_x: prev.indent_x,
            clock,
            rank: spawned,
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
        state.entering.insert(
            row.key,
            EnteringRow {
                clock,
                rank,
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
    mut ghosts: Vec<(usize, RowDeparture)>,
) -> Vec<(usize, RowDeparture)> {
    ghosts.clear();
    if departing.is_empty() {
        return ghosts;
    }
    departing.retain_mut(|g| {
        g.anchor_row = g.anchor_row.min(total_rows);
        let Some(frame) = g.clock.row_departure(ctx, g.rank) else {
            return false;
        };
        ghosts.push((g.anchor_row, frame));
        true
    });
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
        let Some(sample) = e.clock.row_arrival(ctx, e.rank, e.travel_y) else {
            return false;
        };
        active.insert(key, sample);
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
    for row in &prev_visible[vanished_pos..] {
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
    frame: RowDeparture,
) {
    let height = row_h * frame.remaining;
    if height <= 0.25 {
        return;
    }
    let (slot, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    c::departing_row(ui, slot, row_h, frame, |child, virtual_row| {
        let p = palette(child.ctx());
        let wash = if ghost.in_trash {
            p.red.gamma_multiply(0.11)
        } else {
            p.surface1.gamma_multiply(0.35)
        };
        child.painter().rect_filled(slot, 0., wash);

        let icon_center = pos2(
            virtual_row.left() + ghost.indent_x + theme::PAD,
            virtual_row.center().y,
        );
        let icon_rect = Rect::from_center_size(icon_center, egui::Vec2::splat(theme::ICON));
        match &ghost.icon {
            RowIcon::File(path, dir) => {
                c::paint_entry_icon(child.painter(), icon_rect, path, *dir, ghost.in_trash);
            }
            RowIcon::Swatch(color) => c::swatch(
                child,
                Rect::from_center_size(icon_center, egui::Vec2::splat(theme::SWATCH)),
                *color,
            ),
        }
        let text_left = icon_center.x + theme::ICON * 0.5 + 4.;
        let text_right = (virtual_row.left() + name_col_width).max(text_left + 16.);
        let text_rect = Rect::from_min_max(
            pos2(text_left, virtual_row.top()),
            pos2(text_right.min(virtual_row.right()), virtual_row.bottom()),
        );
        if text_rect.is_positive() {
            let ink = if ghost.in_trash { p.red } else { p.text };
            if ghost.in_trash {
                c::table_cell_strikethrough(child, text_rect, &ghost.name, ink, false);
            } else {
                c::table_cell(child, text_rect, &ghost.name, ink, false);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs_index::{EntryId, VolumeId};

    fn key(id: u32) -> Key {
        Key::Entry(EntryKey {
            volume: VolumeId(1),
            entry: EntryId(id),
        })
    }

    fn row(idx: usize, id: u32, name: &str) -> TrackedRow {
        TrackedRow {
            row_index: idx,
            key: key(id),
            name: name.to_owned(),
            icon: RowIcon::File(PathBuf::from(format!("/tmp/{name}")), false),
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
    fn deletion_above_a_deep_view_preserves_the_fractional_scroll_anchor() {
        let ctx = egui::Context::default();
        let id = Id::new("anchor");
        let first = 3_000_000;
        ctx.data_mut(|d| {
            d.insert_temp(
                id.with("list-exit-state"),
                ListExitState {
                    context_hash: 8,
                    scroll_row: first,
                    prev_visible: vec![row(first, 42, "main.rs")],
                    total_rows: first + 50,
                    ..ListExitState::default()
                },
            );
        });
        let offset = first as f64 * 26. + 0.875;
        let next = anchored_offset(&ctx, id, 8, first + 40, offset, 26., |key, range| {
            assert_eq!(key.entry.0, 42);
            assert_eq!(range, first - 10..first + 1);
            Some(first - 8)
        });
        assert_eq!(next, Some(offset - 8. * 26.));
        assert_eq!(
            anchored_offset(&ctx, id, 9, first + 40, offset, 26., |_, _| unreachable!()),
            None
        );
    }

    #[test]
    fn collapsing_rows_are_excluded_from_marquee_hit_testing() {
        let ctx = egui::Context::default();
        let look = theme::Look::default();
        theme::apply(&ctx, look, theme::Palette::new(false, look.accent));
        let id = Id::new("drag");
        let initial = [
            row(0, 1, "a"),
            row(1, 2, "b"),
            row(2, 3, "c"),
            row(3, 4, "d"),
        ];
        sync_at(&ctx, id, 0., 3, 1, &initial, key(0));
        let after = [row(0, 1, "a"), row(1, 3, "c"), row(2, 4, "d")];
        let (_, _, _, _, offset) = sync_at(&ctx, id, 0.03, 3, 2, &after, key(2));
        let (near, far) = live_span(&ctx, id, 26., 28., 52. + f64::from(offset));
        assert_eq!(near, 26.);
        assert!((far - 52.).abs() < 0.01);
        let end = [row(0, 3, "c"), row(1, 4, "d")];
        let (_, _, _, above, shift) = sync_at(&ctx, id, 0.06, 3, 3, &end, key(1));
        let anchors = ctx
            .data(|d| d.get_temp::<ListExitState>(id.with("list-exit-state")))
            .unwrap();
        assert_eq!(anchors.painted.len(), 2);
        assert!(anchors.painted.iter().all(|(row, _)| *row == 0));
        assert!(above > offset && above < 2. * offset && (above - shift).abs() < 0.01);
        sync_at(&ctx, id, 0.7, 3, 3, &end, key(1));
        assert_eq!(live_span(&ctx, id, 26., 10., 39.), (10., 39.));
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

    #[test]
    fn scrolling_refreshes_the_snapshot_before_a_visible_row_disappears() {
        let ctx = egui::Context::default();
        let look = theme::Look::default();
        theme::apply(&ctx, look, theme::Palette::new(false, look.accent));
        let id = Id::new("scroll-then-delete");
        for (time, first, revision, visible, exiting) in [
            (1.00, 0, 1, [0, 1, 2], false),
            (1.01, 20, 1, [20, 21, 22], false),
            (1.02, 21, 1, [21, 22, 23], false),
            (1.03, 21, 2, [21, 22, 24], true),
            (1.04, 22, 2, [22, 24, 25], true),
            (1.60, 22, 2, [22, 24, 25], false),
        ] {
            drop(ctx.run(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| {
                    let frame = sync(
                        ctx,
                        ListExitSync {
                            id,
                            context_hash: 1,
                            data_rev: revision,
                            scroll_row: first,
                            visible_len: visible.len(),
                            total_rows: if revision == 1 { 100 } else { 99 },
                        },
                        || {
                            visible
                                .iter()
                                .enumerate()
                                .map(|(i, &k)| row(first + i, k, "item"))
                                .collect()
                        },
                        Some(&|k| k == key(23)),
                    );
                    assert_eq!(frame.is_active(), exiting);
                    if exiting {
                        assert!(frame.state.departing[0].key == key(23));
                        assert_eq!(frame.ghosts[0].0, 23);
                    }
                    frame.finish(ctx);
                },
            ));
        }
    }

    #[test]
    fn motion_ticks_reuse_paths_and_expose_replacement_generation_immediately() {
        let ctx = egui::Context::default();
        let l = theme::Look::default();
        theme::apply(&ctx, l, theme::Palette::new(false, l.accent));
        let id = Id::new("visible-row-cache");
        let built = std::cell::Cell::new(0);
        let tick = |time: f64, context: u64, ids: &[u32]| {
            let mut result = (0, false, false);
            drop(ctx.run(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| {
                    let frame = sync(
                        ctx,
                        ListExitSync {
                            id,
                            context_hash: context,
                            data_rev: context,
                            scroll_row: 0,
                            visible_len: ids.len(),
                            total_rows: ids.len(),
                        },
                        || {
                            built.set(built.get() + 1);
                            ids.iter()
                                .enumerate()
                                .map(|(i, k)| row(i, *k, "file"))
                                .collect()
                        },
                        None,
                    );
                    let outgoing = frame.is_active();
                    let incoming = frame.has_entering();
                    frame.finish(ctx);
                    result = (current_wholesale_epoch(ctx, id), outgoing, incoming);
                },
            ));
            result
        };
        assert_eq!(tick(1., 1, &[1, 2, 3]), (0, false, false));
        assert_eq!(tick(1.4, 2, &[1, 3]), (0, true, false));
        for n in 1..=30 {
            assert_eq!(
                tick(1.4 + f64::from(n) / 300., 2, &[1, 3]),
                (0, true, false)
            );
        }
        assert_eq!(built.get(), 2);
        assert_eq!(tick(1.8, 2, &[1, 3]), (0, false, false));
        assert_eq!(tick(2., 3, &[4, 5]), (1, false, true));
        for n in 1..=12 {
            assert_eq!(tick(2. + f64::from(n) / 160., 3, &[4, 5]), (1, false, true));
        }
        assert_eq!(tick(2.5, 3, &[4, 5]), (1, false, false));
        assert_eq!(built.get(), 3);
    }
}
