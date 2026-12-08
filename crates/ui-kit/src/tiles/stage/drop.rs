use super::{Interaction, Placed, child, primary};
use crate::tiles::{Intent, Side, Tiles};
use crate::{
    layers, text,
    tokens::{TextRole, look},
};
use egui::{Align, Context, Id, Layout, Pos2, Rect, vec2};
use std::hash::Hash;

fn target(r: Rect, pos: Pos2) -> (Side, Rect) {
    let t = (pos - r.min) / r.size();
    if t.x < 0.26 {
        (Side::Left, r.split_left_right_at_fraction(0.5).0)
    } else if t.x > 0.74 {
        (Side::Right, r.split_left_right_at_fraction(0.5).1)
    } else if t.y < 0.26 {
        (Side::Top, r.split_top_bottom_at_fraction(0.5).0)
    } else if t.y > 0.74 {
        (Side::Bottom, r.split_top_bottom_at_fraction(0.5).1)
    } else {
        (Side::Center, r)
    }
}

impl<P: Copy + Eq + Hash + Send + Sync + 'static> Tiles<P> {
    pub(super) fn drop_target(
        &mut self,
        ctx: &Context,
        key: Id,
        r: Rect,
        placed: &[Placed<P>],
        interaction: &mut Interaction<'_, P>,
    ) {
        let drag_id = key.with("drag");
        let l = look(ctx);
        let mut dragging = interaction.dragging;
        let mut drew_drag = false;
        if let Some((panel, start)) = dragging {
            let release = primary(ctx, false);
            let released = release.is_some();
            if let Some(pos) = release.or_else(|| ctx.pointer_interact_pos())
                && pos.distance(start) > ctx.options(|o| o.input_options.max_click_dist)
            {
                let (caption, _glyph) = (interaction.describe)(panel);
                let mut drop_rect = None;
                let over = placed.iter().find(|t| t.rect.contains(pos));
                if let Some(tile) = over
                    && let Some(&other) = tile.tabs.iter().find(|&&x| x != panel)
                {
                    let (side, preview) = target(tile.rect, pos);
                    drop_rect = Some(preview.shrink(l.border));
                    if released {
                        self.relocate(panel, other, side);
                    }
                } else if released && !r.contains(pos) {
                    interaction.actions.push(Intent::Detach(panel));
                }
                drew_drag = true;
                layers::drag(
                    ctx,
                    drag_id,
                    r,
                    if released { None } else { drop_rect },
                    |ui| {
                        if !released {
                            let m =
                                text::measure_line(ui.ctx(), caption, TextRole::MonoSmall, false);
                            let badge_w = (m.width_pt.ceil() + 20.).max(160.);
                            let badge_h = (m.height_pt.ceil() + 10.).max(26.);
                            let rect =
                                Rect::from_min_size(pos + vec2(14., 16.), vec2(badge_w, badge_h));
                            let mut label = child(
                                ui,
                                drag_id.with("label"),
                                rect,
                                Layout::left_to_right(Align::Center),
                            );
                            crate::components::badge(
                                &mut label,
                                caption,
                                crate::tokens::Tone::Accent,
                            );
                        }
                    },
                );
            }
            if released || !ctx.input(|i| i.pointer.primary_down()) {
                dragging = None;
            }
        }
        if !drew_drag && layers::drag_preview_alive(ctx, drag_id) {
            layers::drag(ctx, drag_id, r, None, |_| {});
        }
        ctx.data_mut(|d| {
            if let Some(panel) = dragging {
                d.insert_temp(drag_id, panel);
            } else {
                d.remove::<(P, Pos2)>(drag_id);
            }
        });
    }
}
