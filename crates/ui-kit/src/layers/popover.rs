use super::{BlurSpec, PaintSnapshot, Z, area, blur, transform};
use crate::{
    motion::{PresenceFrame, ScalarTrack, popup_frame},
    tokens::{self, Radius, Space, palette},
};
use egui::{Context, Id, LayerId, Rect, Ui, ViewportId, layers::ShapeIdx, pos2, vec2};
use rustc_hash::FxHashMap;

#[derive(Clone, Copy)]
struct Placement {
    bounds: Rect,
    anchor: Rect,
}

impl Placement {
    fn effect(self, screen: Rect, frame: PresenceFrame) -> BlurSpec {
        let Self { bounds, anchor } = self;
        // Use the side chosen by egui after fitting the menu on screen.
        let below = bounds.center().y >= anchor.center().y;
        let pivot = pos2(
            anchor.center().x.clamp(bounds.left(), bounds.right()),
            if below { bounds.top() } else { bounds.bottom() },
        );
        let dy = if below { -frame.slide_y } else { frame.slide_y };
        let transform = transform(pivot, frame.scale, vec2(0., dy));
        let mut clip = screen;
        if frame.progress < 1. {
            let edge = transform.mul_rect(bounds);
            let span = (edge.height() + 24.) * frame.progress;
            if below {
                clip.max.y = clip.bottom().min(edge.top() + span);
            } else {
                clip.min.y = clip.top().max(edge.bottom() - span);
            }
        }
        BlurSpec::new(clip, frame.blur_radius, frame.opacity).with_transform(transform)
    }
}

struct Saved {
    layer: LayerId,
    phase: Id,
    pass: u64,
    placement: Placement,
    screen: Rect,
    paint: PaintSnapshot,
}

impl Saved {
    fn compatible(&self, ctx: &Context) -> bool {
        self.screen == ctx.content_rect() && self.paint.fresh(ctx)
    }
}

// A closing menu may lose its owner, e.g. when a selection removes a row.
// The viewport, not the button, owns the last paint. Never keep its callbacks.
#[derive(Default)]
struct Popups(FxHashMap<ViewportId, Saved>);

impl egui::Plugin for Popups {
    fn debug_name(&self) -> &'static str {
        "Folira popup transitions"
    }

    fn on_end_pass(&mut self, ctx: &Context) {
        let viewport = ctx.viewport_id();
        let Some(saved) = self.0.get(&viewport) else {
            return;
        };
        if saved.pass == ctx.cumulative_pass_nr() {
            return;
        }
        let frame = popup_frame(ctx, saved.phase, false, true);
        if !frame.alive || !saved.compatible(ctx) {
            self.clear(ctx, viewport);
            return;
        }
        // A painter has no input region. Clicks and focus immediately belong
        // to the uncovered controls, even while the old menu is still visible.
        blur::replay_cached(
            &ctx.layer_painter(saved.layer),
            &saved.paint.shapes,
            saved.placement.effect(saved.screen, frame),
        );
    }

    fn output_hook(&mut self, output: &mut egui::FullOutput) {
        self.0
            .retain(|viewport, _| output.viewport_output.contains_key(viewport));
    }
}

impl Popups {
    fn clear(&mut self, ctx: &Context, viewport: ViewportId) {
        if let Some(old) = self.0.remove(&viewport) {
            ScalarTrack::forget(ctx, old.phase);
        }
    }
}

pub(super) fn popup_departing(ctx: &Context) -> bool {
    let viewport = ctx.viewport_id();
    let pass = ctx.cumulative_pass_nr();
    ctx.with_plugin(|p: &mut Popups| p.0.get(&viewport).is_some_and(|s| s.pass != pass))
        == Some(true)
}

pub(crate) fn clear_popups(ctx: &Context) {
    let viewport = ctx.viewport_id();
    if let Some(host) = ctx.plugin_opt::<Popups>() {
        host.lock().clear(ctx, viewport);
    }
}

/// Discard a suggestion list immediately when its underlying data is cleared.
pub fn discard_popover(ctx: &Context, id: Id) {
    let viewport = ctx.viewport_id();
    if let Some(host) = ctx.plugin_opt::<Popups>() {
        let mut popups = host.lock();
        if popups.0.get(&viewport).is_some_and(|s| s.layer.id == id) {
            popups.clear(ctx, viewport);
        }
    }
}

fn present(ctx: &Context, layer: LayerId, placement: Placement, closing: bool) {
    let viewport = ctx.viewport_id();
    let look = tokens::look(ctx);
    if look.reduce_motion || !look.motion.overlays.overlays {
        clear_popups(ctx);
        return;
    }
    let host = ctx.plugin_or_default::<Popups>();
    let mut popups = host.lock();
    let phase = Id::new(("floating-list", viewport, layer));
    let previous = popups.0.get(&viewport);
    let changed_layout = previous.is_some_and(|s| s.layer == layer && !s.compatible(ctx));
    if previous.is_some_and(|s| s.layer != layer) || changed_layout {
        popups.clear(ctx, viewport);
    }
    if !popups.0.contains_key(&viewport) {
        ScalarTrack::forget(ctx, phase);
    } else if closing {
        // Escape handlers may return before painting any rows. Use the last
        // complete menu instead of briefly showing a collapsed empty frame.
        ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            for i in 0..list.next_idx().0 {
                list.reset_shape(ShapeIdx(i));
            }
        });
        ctx.request_repaint();
        return;
    }
    let screen = ctx.content_rect();
    let (end, paint) =
        PaintSnapshot::capture(ctx, layer, ShapeIdx(0), placement.bounds.min, screen);
    // Changing screen or zoom must not restart a settled list from opacity zero.
    let frame = popup_frame(ctx, phase, true, !changed_layout);
    if frame.opacity < 1. {
        blur::composite_range(
            ctx,
            layer,
            ShapeIdx(0),
            end,
            placement.effect(screen, frame),
            || paint.shapes.clone(),
        );
    }
    popups.0.insert(
        viewport,
        Saved {
            phase,
            layer,
            placement,
            screen,
            pass: ctx.cumulative_pass_nr(),
            paint,
        },
    );
}

pub fn context_menu(response: &egui::Response, body: impl FnOnce(&mut Ui)) -> bool {
    let mut popup = egui::Popup::context_menu(response);
    if response.secondary_clicked() {
        // Another secondary click can re-anchor the same menu.
        popup = popup.close_behavior(egui::PopupCloseBehavior::IgnoreClicks);
    }
    show_popup(popup, body).is_some() && response.context_menu_opened()
}

/// Retain egui's positioning, menu navigation, and dismissal semantics.
pub fn show_popup<R>(
    popup: egui::Popup<'_>,
    body: impl FnOnce(&mut Ui) -> R,
) -> Option<egui::InnerResponse<R>> {
    let id = popup.get_id();
    let anchor = popup.get_anchor();
    let mut sizing = false;
    let shown = popup.frame(egui::Frame::NONE).show(|ui| {
        sizing = ui.is_sizing_pass();
        // Area has its own entrance-only opacity. Paint frame and rows at
        // full strength so a reversal samples a single animation clock.
        ui.set_opacity(1.);
        egui::Frame::popup(ui.style()).show(ui, body).inner
    })?;
    let response = &shown.response;
    let ctx = &response.ctx;
    if !sizing && response.rect.is_positive() {
        let placement = Placement {
            bounds: response.rect,
            anchor: anchor
                .rect(id, ctx)
                .unwrap_or_else(|| Rect::from_pos(response.rect.left_top())),
        };
        present(ctx, response.layer_id, placement, response.should_close());
    }
    Some(shown)
}

/// Anchored non-focus-stealing floating list for search suggestions.
pub fn popover(ctx: &Context, id: Id, anchor: Rect, width: f32, body: impl FnOnce(&mut Ui)) {
    let screen = ctx.content_rect().shrink(Space::MD);
    if !screen.is_positive() {
        return;
    }
    let w = width.min(screen.width());
    let x = anchor
        .left()
        .clamp(screen.left(), (screen.right() - w).max(screen.left()));
    let down = screen.bottom() - anchor.bottom() - Space::XS;
    let up = anchor.top() - screen.top() - Space::XS;
    // A scroll area reports its clipped height. Choosing the side from
    // that value can trap suggestions below a field with only a few pixels left.
    let above = up > down;
    let room = if above { up } else { down };
    if room <= 2. * tokens::FOCUS_RING_BLEED {
        return;
    }
    let y = if above {
        anchor.top() - Space::XS
    } else {
        anchor.bottom() + Space::XS
    };
    let pivot = if above {
        egui::Align2::LEFT_BOTTOM
    } else {
        egui::Align2::LEFT_TOP
    };
    let p = palette(ctx);
    let mut sizing = false;
    let resp = area(id, Z::OverlayHost)
        .pivot(pivot)
        .fixed_pos(pos2(x, y))
        .show(ctx, |ui| {
            sizing = ui.is_sizing_pass();
            ui.set_width(w);
            ui.set_max_width(w);
            egui::Frame::new()
                .fill(p.base)
                .stroke((1., p.surface1))
                .corner_radius(Radius::CARD)
                .shadow(ui.visuals().popup_shadow)
                .show(ui, |ui| {
                    ui.set_width((w - 2.).max(1.));
                    egui::ScrollArea::vertical()
                        .max_height(room - 2.)
                        .min_scrolled_height(0.)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            egui::Frame::NONE
                                .inner_margin(egui::Margin::same(tokens::FOCUS_RING_BLEED as i8))
                                .show(ui, body);
                        });
                });
        });
    if !sizing {
        present(
            ctx,
            resp.response.layer_id,
            Placement {
                bounds: resp.response.rect,
                anchor,
            },
            false,
        );
    }
}

#[cfg(test)]
mod tests;
