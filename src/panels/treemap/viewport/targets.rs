use super::{CameraInput, CameraView, HARD_ZOOM_LIMIT, ViewportState};
use crate::map::Rect64;
use egui::{Pos2, pos2};
use fs_index::EntryId;

// A camera pass can apply input, coast, or zoom before the final presentation.
// Lookup results are valid only within that pass and the same index borrow.
impl CameraInput<'_> {
    /// Cap zoom only when a single indivisible leaf covers the viewport.
    pub(super) fn zoom_limit(&self, view: CameraView) -> f64 {
        let index = self.index;
        let blocks = self.blocks;
        let sx = f64::from(view.bounds.width());
        let sy = f64::from(view.bounds.height());
        if sx < 1.0 || sy < 1.0 {
            return HARD_ZOOM_LIMIT;
        }
        let vis = view.visible_canvas_rect64();
        let center_x = view.center_f64.0 * sx;
        let center_y = view.center_f64.1 * sy;
        let Some(hit) = crate::map::hit_lod(blocks, center_x, center_y) else {
            return HARD_ZOOM_LIMIT;
        };
        let b = hit.block;
        let indivisible = !b.expanded
            && !b.aggregate
            && (b.id.0 as usize) < index.slots()
            && index.live(b.id)
            && (!index.is_dir(b.id) || index.children(b.id).next().is_none());
        if !indivisible {
            return HARD_ZOOM_LIMIT;
        }
        let eps = (vis.width().max(vis.height()) * 1e-4).max(1e-9);
        let padded_block = Rect64 {
            min_x: hit.rect64.min_x - eps,
            min_y: hit.rect64.min_y - eps,
            max_x: hit.rect64.max_x + eps,
            max_y: hit.rect64.max_y + eps,
        };
        if !padded_block.contains_rect(vis) {
            return HARD_ZOOM_LIMIT;
        }
        let dx = (center_x - hit.rect64.min_x).min(hit.rect64.max_x - center_x);
        let dy = (center_y - hit.rect64.min_y).min(hit.rect64.max_y - center_y);
        if dx <= 0.0 || dy <= 0.0 {
            return view.zoom_f64.clamp(1.0, HARD_ZOOM_LIMIT);
        }
        let exact_cover = (0.5 * sx / dx).max(0.5 * sy / dy);
        exact_cover.clamp(1.0, HARD_ZOOM_LIMIT)
    }

    fn leaf_rect(&self, entry: EntryId) -> Option<Rect64> {
        self.blocks
            .iter()
            .rev()
            .find(|lb| lb.block.id == entry && !(lb.block.aggregate && lb.block.expanded))
            .map(|lb| lb.rect64)
    }
}

pub(super) fn selected_anchor_norm(
    state: &ViewportState,
    input_ctx: &CameraInput<'_>,
) -> Option<Pos2> {
    let key = input_ctx
        .selected
        .filter(|k| k.volume == input_ctx.disk.volume)?;
    let block = input_ctx.leaf_rect(key.entry)?;
    let view = CameraView::from_motion(input_ctx.bounds, &state.motion);
    let screen = view.rect64_to_screen(block);
    input_ctx
        .bounds
        .contains(screen.center())
        .then(|| view.screen_to_norm(screen.center()))
}

pub(super) fn follow_block_into_view(
    state: &mut ViewportState,
    entry: EntryId,
    input_ctx: &CameraInput<'_>,
    animate: bool,
) {
    let Some(block) = input_ctx.leaf_rect(entry) else {
        return;
    };
    let sx = f64::from(input_ctx.bounds.width());
    let sy = f64::from(input_ctx.bounds.height());
    if sx < 1. || sy < 1. {
        return;
    }
    let cx = (f64::midpoint(block.min_x, block.max_x) / sx) as f32;
    let cy = (f64::midpoint(block.min_y, block.max_y) / sy) as f32;
    let center = pos2(cx, cy);
    let view = state.motion.view_rect();
    let safe = view.shrink2(view.size() * 0.14);
    if safe.is_positive() && safe.contains(center) {
        return;
    }
    state.direct_source = None;
    state.trackpad.rebounding = false;
    state.motion.fly_to_center(center, animate);
}

impl ViewportState {
    pub(super) fn begin_view(
        &mut self,
        input: &CameraInput<'_>,
        frame: u64,
        requested: bool,
    ) -> Option<CameraView> {
        let root = super::RootId::from_disk(input.disk);
        let changed = self
            .last_root
            .replace(root)
            .is_some_and(|prev| prev != root);
        let resumed = self
            .last_frame
            .replace(frame)
            .is_some_and(|n| frame.saturating_sub(n) > 1);
        if self.last_selected != input.selected && !requested {
            self.motion.cancel_frame();
        }
        let handoff = (changed && !requested && !self.motion.is_identity())
            .then(|| CameraView::from_motion(input.bounds, &self.motion));
        if changed || (resumed && requested && self.last_selected != input.selected) {
            self.motion.snap_identity();
            self.motion.set_max_zoom(HARD_ZOOM_LIMIT);
            self.direct_source = None;
            self.trackpad = super::TrackpadMomentum::default();
            self.pan_drag = None;
            self.key_pan_hold = 0.;
            self.key_pan_vel = egui::Vec2::ZERO;
        }
        handoff
    }
}
