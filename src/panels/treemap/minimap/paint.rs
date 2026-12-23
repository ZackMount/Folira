use super::{CardLayout, InteractFlags, format_zoom_label};
use crate::{
    i18n::Strings,
    panels::treemap::{geometry, viewport::CameraView},
};
use egui::{Align, Mesh, Rect, Shape, Stroke, StrokeKind, Ui, epaint::Shadow, pos2, vec2};
use std::sync::Arc;
use ui_kit::{
    layers::{TooltipContent, canvas_overlay, offer_tooltip},
    motion::PresenceFrame,
    text,
    theme::{self, Palette, TextRole, palette},
};

const MIN_LENS_DIM: f32 = 5.0;

#[derive(Clone, Copy)]
pub(super) struct PaintCard<'a> {
    pub bounds: Rect,
    pub card_rect: Rect,
    pub layout: CardLayout,
    pub cam: CameraView,
    pub static_mesh: &'a Arc<Mesh>,
    pub presence: PresenceFrame,
    pub interact: InteractFlags,
    pub strings: &'a Strings,
}

fn hairline_ink(p: Palette) -> egui::Color32 {
    if p.dark {
        p.text.gamma_multiply(0.85)
    } else {
        theme::contrast_ink(p.elevated_control)
    }
}

pub(super) fn paint_minimap_card(ui: &Ui, spec: PaintCard<'_>) {
    let ctx = ui.ctx();
    let p = palette(ctx);
    canvas_overlay(ui, spec.bounds, spec.card_rect, spec.presence, || {
        let painter = ui.painter().with_clip_rect(spec.bounds);

        let card = spec.card_rect;
        let (shadow_y, shadow_blur, shadow_mul) = if spec.interact.dragging_card {
            (5, 14, if p.dark { 0.72 } else { 0.42 })
        } else {
            (2, 8, if p.dark { 0.50 } else { 0.26 })
        };
        painter.add(
            Shadow {
                offset: [0, shadow_y],
                blur: shadow_blur,
                spread: 0,
                color: p.scrim.gamma_multiply(shadow_mul),
            }
            .as_shape(card, 0.0),
        );

        if spec.layout.compact {
            painter.rect_filled(card, 0.0, p.base);
            paint_zoom_tag(ui, &painter, spec, p);
        } else {
            if let Some(preview_rel) = spec.layout.preview_rel {
                let preview_rect = preview_rel.translate(card.min.to_vec2());
                paint_preview(ui, &painter, preview_rect, spec, p);
            }
            paint_zoom_tag(ui, &painter, spec, p);
        }

        let border = if spec.interact.dragging_card {
            p.accent[0]
        } else {
            hairline_ink(p).gamma_multiply(if p.dark { 0.70 } else { 0.88 })
        };
        painter.rect_stroke(card, 0.0, Stroke::new(1.0_f32, border), StrokeKind::Inside);
    });
}

fn paint_zoom_tag(ui: &Ui, painter: &egui::Painter, spec: PaintCard<'_>, p: Palette) {
    let pill = spec.layout.pill_rel.translate(spec.card_rect.min.to_vec2());
    let bg = if spec.interact.pill_hovered {
        theme::mix(p.base, p.accent[0], if p.dark { 0.22 } else { 0.14 })
    } else {
        p.base
            .gamma_multiply(if spec.layout.compact { 1.0 } else { 0.88 })
    };
    let ink = if spec.interact.pill_hovered {
        p.accent[0]
    } else {
        p.text
    };
    if !spec.layout.compact {
        painter.rect_filled(pill, 0.0, bg);
        let div = Stroke::new(1.0_f32, hairline_ink(p).gamma_multiply(0.32));
        painter.line_segment([pill.left_top(), pill.right_top()], div);
        painter.line_segment([pill.left_top(), pill.left_bottom()], div);
    }
    let label = if spec.interact.pill_hovered && !spec.layout.compact {
        "1×".to_owned()
    } else {
        format_zoom_label(spec.cam.zoom_f64())
    };
    text::paint_line_sized(
        painter,
        pill,
        Align::Center,
        &label,
        text::SizedSpec {
            size: TextRole::MonoSmall.id(painter.ctx()).size.min(9.5),
            mono: true,
            strong: true,
            truncate_width: None,
        },
        ink,
    );
    if spec.interact.pill_hovered {
        let pill_res = ui.interact(
            pill,
            ui.id().with("treemap-minimap-reset-pill"),
            egui::Sense::hover(),
        );
        offer_tooltip(&pill_res, 0, || {
            TooltipContent::Plain(spec.strings.map_zoom_reset.to_owned())
        });
    }
}

#[derive(Clone)]
struct Preview {
    source: std::sync::Weak<Mesh>,
    bounds: Rect,
    rect: Rect,
    mesh: Arc<Mesh>,
}

fn preview_mesh(ui: &Ui, src: &Arc<Mesh>, bounds: Rect, rect: Rect) -> Arc<Mesh> {
    let key = ui.id().with("map-preview-mesh");
    let source = Arc::downgrade(src);
    if let Some(hit) = ui.ctx().data(|data| data.get_temp::<Preview>(key))
        && hit.source.ptr_eq(&source)
        && hit.bounds == bounds
        && hit.rect == rect
    {
        return hit.mesh;
    }
    let mesh = Arc::new(geometry::remap_mesh_rect(src, bounds, rect));
    ui.ctx().data_mut(|data| {
        data.insert_temp(
            key,
            Preview {
                source,
                bounds,
                rect,
                mesh: mesh.clone(),
            },
        );
    });
    mesh
}

fn paint_preview(
    ui: &Ui,
    painter: &egui::Painter,
    preview_rect: Rect,
    spec: PaintCard<'_>,
    p: Palette,
) {
    let preview_painter = painter.with_clip_rect(preview_rect.intersect(spec.bounds));
    preview_painter.rect_filled(preview_rect, 0.0, p.gutter());

    let mini_mesh = preview_mesh(ui, spec.static_mesh, spec.bounds, preview_rect);
    if !mini_mesh.vertices.is_empty() {
        preview_painter.add(Shape::Mesh(mini_mesh));
    }

    let v = spec.cam.view_rect_norm();
    let raw_lens = Rect::from_min_max(
        pos2(
            preview_rect.left() + v.left().clamp(0.0, 1.0) * preview_rect.width(),
            preview_rect.top() + v.top().clamp(0.0, 1.0) * preview_rect.height(),
        ),
        pos2(
            preview_rect.left() + v.right().clamp(0.0, 1.0) * preview_rect.width(),
            preview_rect.top() + v.bottom().clamp(0.0, 1.0) * preview_rect.height(),
        ),
    )
    .intersect(preview_rect);

    let vis_w = raw_lens.width().max(MIN_LENS_DIM).min(preview_rect.width());
    let vis_h = raw_lens
        .height()
        .max(MIN_LENS_DIM)
        .min(preview_rect.height());
    let cx = raw_lens.center().x.clamp(
        preview_rect.left() + vis_w * 0.5,
        preview_rect.right() - vis_w * 0.5,
    );
    let cy = raw_lens.center().y.clamp(
        preview_rect.top() + vis_h * 0.5,
        preview_rect.bottom() - vis_h * 0.5,
    );
    let lens = Rect::from_center_size(pos2(cx, cy), vec2(vis_w, vis_h));

    let scrim = p.scrim.gamma_multiply(if p.dark { 0.85 } else { 0.62 });
    let strips = [
        Rect::from_min_max(
            preview_rect.left_top(),
            pos2(preview_rect.right(), lens.top()),
        ),
        Rect::from_min_max(
            pos2(preview_rect.left(), lens.bottom()),
            preview_rect.right_bottom(),
        ),
        Rect::from_min_max(
            pos2(preview_rect.left(), lens.top()),
            pos2(lens.left(), lens.bottom()),
        ),
        Rect::from_min_max(
            pos2(lens.right(), lens.top()),
            pos2(preview_rect.right(), lens.bottom()),
        ),
    ];
    for strip in strips {
        if strip.is_positive() {
            preview_painter.rect_filled(strip, 0.0, scrim);
        }
    }

    if lens.is_positive() {
        let ink = hairline_ink(p);
        preview_painter.rect_stroke(lens, 0.0, Stroke::new(1.0_f32, ink), StrokeKind::Inside);
        if raw_lens.width() < 8.0 || raw_lens.height() < 8.0 {
            paint_reticle_ticks(&preview_painter, lens, ink.gamma_multiply(0.75));
        }
    }
}

fn paint_reticle_ticks(painter: &egui::Painter, lens: Rect, color: egui::Color32) {
    let gap = 1.5_f32;
    let tick = 3.5_f32;
    let stroke = Stroke::new(0.85_f32, color);
    let c = lens.center();
    painter.line_segment(
        [
            pos2(c.x, lens.top() - gap),
            pos2(c.x, lens.top() - gap - tick),
        ],
        stroke,
    );
    painter.line_segment(
        [
            pos2(c.x, lens.bottom() + gap),
            pos2(c.x, lens.bottom() + gap + tick),
        ],
        stroke,
    );
    painter.line_segment(
        [
            pos2(lens.left() - gap, c.y),
            pos2(lens.left() - gap - tick, c.y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            pos2(lens.right() + gap, c.y),
            pos2(lens.right() + gap + tick, c.y),
        ],
        stroke,
    );
}
