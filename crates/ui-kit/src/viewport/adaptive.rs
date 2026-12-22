use super::AuxiliarySpec;
use crate::{
    macos,
    motion::{ScalarTrack, Spring},
};
use egui::{Context, Id, ViewportId};

#[derive(Clone)]
pub(super) struct AuxGeometry {
    /// Frozen size passed to `ViewportBuilder` while open so live resizing never fights `patch()`.
    pub(super) builder_size: [f32; 2],
    /// Frozen position passed to `ViewportBuilder` while open.
    pub(super) builder_pos: Option<[f32; 2]>,
    /// Latest observed size saved for the next open session.
    pub(super) last_size: [f32; 2],
    /// Latest observed position saved for the next open session.
    pub(super) last_pos: Option<[f32; 2]>,
    /// User's preferred baseline height restored when an adaptive `target_height` clears.
    pub(super) user_height: f32,
    /// Last height applied programmatically by the adaptive height spring.
    pub(super) last_applied_height: Option<f32>,
    /// Whether an adaptive height override is currently active.
    pub(super) auto_height_active: bool,
    pub(super) was_open: bool,
    pub(super) departing: Option<isize>,
    pub(super) presented_window: Option<isize>,
}

impl AuxGeometry {
    pub(super) fn fading(&mut self, title: &str) -> bool {
        if let Some(number) = self.departing {
            macos::is_dismissing(number)
        } else {
            self.departing = macos::dismiss_named_animated(title, self.presented_window);
            self.departing.is_some()
        }
    }
}

fn size_changed(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs() > 0.5 || (a[1] - b[1]).abs() > 0.5
}

pub(super) fn track_viewport_geometry(
    ctx: &Context,
    size: &mut [f32; 2],
    pos: &mut Option<[f32; 2]>,
) {
    ctx.input(|i| {
        if let Some(r) = i.viewport().outer_rect {
            *pos = Some(r.min.into());
        }
        if let Some(r) = i.viewport().inner_rect
            && r.is_positive()
        {
            *size = r.size().into();
        }
    });
}

pub(super) fn build_aux_viewport(
    spec: AuxiliarySpec<'_>,
    geo: &AuxGeometry,
) -> egui::ViewportBuilder {
    let mut builder = macos::window()
        .with_title(spec.window_title)
        .with_inner_size(geo.builder_size)
        .with_min_inner_size(spec.min_size)
        .with_resizable(spec.resizable);
    if !spec.resizable {
        let max_size = if spec.target_height.is_some() {
            [spec.default_size[0], 4096.]
        } else {
            spec.default_size
        };
        builder = builder.with_max_inner_size(max_size);
    }
    if spec.floating {
        builder = builder.with_always_on_top();
    }
    if let Some(pos) = geo.builder_pos {
        builder = builder.with_position(pos);
    }
    builder
}

pub(super) fn reset_adaptive_height(ctx: &Context, id_salt: &str, geo: &mut AuxGeometry) {
    if geo.auto_height_active {
        geo.last_size[1] = geo.user_height;
        geo.auto_height_active = false;
        geo.last_applied_height = None;
    }
    // A settled sheet can reopen at a different height. Never resume its
    // previous spring when a later state first needs a resize.
    ScalarTrack::clear_spring(ctx, Id::new(("aux-height-spring", id_salt)));
}

pub(super) fn step_adaptive_height(ctx: &Context, spec: AuxiliarySpec<'_>, geo: &mut AuxGeometry) {
    let spring_id = Id::new(("aux-height-spring", spec.id_salt));
    let current_h = geo.last_size[1].max(spec.min_size[1]);
    if !spec.resizable {
        let Some(req) = spec.target_height else {
            return;
        };
        let target_h = req.max(spec.min_size[1]);
        if !geo.auto_height_active && (target_h - current_h).abs() <= 1.0 {
            return;
        }
        let (anim_h, settled) =
            ScalarTrack::spring_tracked(ctx, spring_id, current_h, target_h, Spring::Layout);
        match macos::set_fixed_height_named(spec.window_title, anim_h, target_h) {
            macos::WindowHeightUpdate::Applied(actual) => {
                geo.last_size[1] = actual;
                geo.last_applied_height = Some(actual);
                let screen_capped = (actual - anim_h).abs() > 2.0 && anim_h > actual;
                if screen_capped {
                    let _ = ScalarTrack::spring_tracked_if(
                        ctx,
                        spring_id,
                        actual,
                        actual,
                        Spring::Layout,
                        false,
                    );
                }
                geo.auto_height_active = !settled && !screen_capped;
                if geo.auto_height_active {
                    ctx.request_repaint();
                    ctx.request_repaint_of(ViewportId::ROOT);
                }
            }
            macos::WindowHeightUpdate::UserControlled(live_h) => {
                geo.last_size[1] = live_h;
                geo.auto_height_active = false;
            }
            macos::WindowHeightUpdate::NotFound => {
                geo.auto_height_active = true;
                if !settled {
                    ctx.request_repaint();
                    ctx.request_repaint_of(ViewportId::ROOT);
                }
            }
        }
        return;
    }
    let desired = match spec.target_height {
        Some(req) => Some(req.max(geo.user_height).max(spec.min_size[1])),
        None if geo.auto_height_active => Some(geo.user_height.max(spec.min_size[1])),
        None => {
            geo.user_height = current_h;
            geo.last_applied_height = None;
            None
        }
    };
    let Some(target_h) = desired else {
        return;
    };
    if !geo.auto_height_active && (target_h - current_h).abs() <= 2.0 {
        geo.user_height = current_h;
        return;
    }
    let (anim_h, settled) =
        ScalarTrack::spring_tracked(ctx, spring_id, current_h, target_h, Spring::Scroll);
    let returning = spec.target_height.is_none();
    match macos::set_window_height_named(spec.window_title, anim_h, geo.last_applied_height) {
        macos::WindowHeightUpdate::Applied(actual) => {
            geo.last_size[1] = actual;
            let screen_capped = (actual - anim_h).abs() > 2.0 && anim_h > actual;
            if returning && (settled || screen_capped) {
                ScalarTrack::forget(ctx, spring_id);
                geo.auto_height_active = false;
                geo.last_applied_height = None;
            } else {
                geo.auto_height_active = true;
                geo.last_applied_height = Some(actual);
                if !settled && !screen_capped {
                    ctx.request_repaint();
                    ctx.request_repaint_of(ViewportId::ROOT);
                }
            }
        }
        macos::WindowHeightUpdate::UserControlled(live_h) => {
            ScalarTrack::forget(ctx, spring_id);
            geo.auto_height_active = false;
            geo.last_applied_height = None;
            geo.user_height = live_h.max(spec.min_size[1]);
            geo.last_size[1] = geo.user_height;
        }
        macos::WindowHeightUpdate::NotFound => {
            geo.auto_height_active = true;
            if !settled {
                ctx.request_repaint();
                ctx.request_repaint_of(ViewportId::ROOT);
            }
        }
    }
}

pub(super) fn load_aux_geometry(
    ctx: &Context,
    geo_key: Id,
    spec: AuxiliarySpec<'_>,
) -> AuxGeometry {
    ctx.data(|d| d.get_temp::<Option<AuxGeometry>>(geo_key).flatten())
        .unwrap_or(AuxGeometry {
            builder_size: spec.default_size,
            builder_pos: None,
            last_size: spec.default_size,
            last_pos: None,
            user_height: spec.default_size[1],
            last_applied_height: None,
            auto_height_active: false,
            was_open: false,
            departing: None,
            presented_window: None,
        })
}

pub(super) fn prepare_aux_geometry(geo: &mut AuxGeometry, spec: AuxiliarySpec<'_>) {
    if geo.departing.take().is_some() {
        geo.presented_window = None;
    }
    if !geo.was_open {
        geo.builder_size = if spec.resizable {
            geo.last_size
        } else {
            spec.default_size
        };
        geo.builder_pos = geo.last_pos;
        geo.user_height = geo.builder_size[1];
        geo.last_applied_height = None;
        geo.auto_height_active = false;
        // Preserve the user's preferred size when a known tall page is
        // already selected on open. Shorter pages can still restore it.
        if spec.resizable
            && let Some(target) = spec.target_height
            && target > geo.user_height + 2.
        {
            geo.builder_size[1] = target;
            geo.last_size[1] = target;
            geo.last_applied_height = Some(target);
            geo.auto_height_active = true;
        }
        geo.was_open = true;
        geo.presented_window = None;
    } else if !spec.resizable
        && spec.target_height.is_none()
        && size_changed(geo.builder_size, spec.default_size)
    {
        // Non-resizable static sheets resize directly when no adaptive height spring is active.
        geo.builder_size = spec.default_size;
    }
}

pub(super) fn close_aux_native(ctx: &Context, spec: AuxiliarySpec<'_>, geo: &mut AuxGeometry) {
    if geo.departing.take().is_none() {
        macos::prepare_named_close(spec.window_title);
    }
    reset_adaptive_height(ctx, spec.id_salt, geo);
    geo.was_open = false;
    geo.presented_window = None;
}
