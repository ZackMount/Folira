use super::{
    geometry::{ExtBlend, shades_blended},
    motion,
};
use crate::{
    browser::{bytes, name},
    map::Block,
};
use egui::Ui;
use fs_index::VolumeIndex as Index;
use ui_kit::{
    text,
    theme::{self, TreemapColorTable, palette},
};

pub(super) fn paint_leaf_labels(
    ui: &Ui,
    index: &Index,
    blocks: &[Block],
    bounds: egui::Rect,
    animated: Option<Vec<motion::AnimatedLabel>>,
    color_table: &TreemapColorTable,
    ext_blend: ExtBlend,
) {
    let palette_values = palette(ui.ctx());
    let origin = bounds.min.to_vec2();
    let bounds_painter = ui.painter().with_clip_rect(bounds);
    if let Some(animated_labels) = animated {
        for al in animated_labels {
            let b = blocks[al.block_index];
            let settled_rect = b.rect.translate(origin);
            let label = name(index, b.id);
            let in_trash = crate::browser::is_in_trash(index, b.id);
            let spec = LeafLabelSpec {
                rect: al.screen_rect,
                layout_rect: settled_rect,
                weight: b.weight,
                body_fill: al.body_fill,
                alpha: al.alpha,
                in_trash,
            };
            if al.screen_rect.width() + 4. < settled_rect.width() {
                let clipped = ui.painter_at(al.screen_rect.intersect(bounds));
                leaf_label(&clipped, &label, spec);
            } else {
                leaf_label(&bounds_painter, &label, spec);
            }
        }
    } else {
        for b in blocks {
            let rect = b.rect.translate(origin);
            let is_leaf = b.aggregate || !index.is_dir(b.id) || !b.expanded;
            if rect.width() >= 34. && rect.height() >= 14. && is_leaf {
                let label = name(index, b.id);
                let corners = shades_blended(index, *b, palette_values, color_table, ext_blend);
                let block_ext = (!b.aggregate && !index.is_dir(b.id)).then(|| index.ext(b.id));
                let alpha = 1.0 - 0.30 * ext_blend.mute_for(block_ext);
                leaf_label(
                    &bounds_painter,
                    &label,
                    LeafLabelSpec {
                        rect,
                        layout_rect: rect,
                        weight: b.weight,
                        body_fill: corners[1],
                        alpha,
                        in_trash: crate::browser::is_in_trash(index, b.id),
                    },
                );
            }
        }
    }
}

pub(super) fn paint_departing_label(
    ui: &Ui,
    bounds_painter: &egui::Painter,
    bounds: egui::Rect,
    dl: &motion::DepartingLabelFrame,
) {
    let spec = LeafLabelSpec {
        rect: dl.screen_rect,
        layout_rect: dl.layout_rect,
        weight: dl.label.weight,
        body_fill: dl.body_fill,
        alpha: dl.alpha,
        in_trash: dl.label.in_trash,
    };
    if dl.screen_rect.width() + 4. < dl.layout_rect.width() {
        let clip = dl.screen_rect.intersect(bounds);
        if clip.is_positive() {
            let clipped = ui.painter_at(clip);
            leaf_label(&clipped, &dl.label.name, spec);
        }
    } else {
        leaf_label(bounds_painter, &dl.label.name, spec);
    }
}

#[derive(Clone, Copy)]
struct LeafLabelSpec {
    rect: egui::Rect,
    layout_rect: egui::Rect,
    weight: u64,
    body_fill: egui::Color32,
    alpha: f32,
    in_trash: bool,
}

fn paint_label_line(
    paint: &egui::Painter,
    rect: egui::Rect,
    label: &str,
    spec: text::SizedSpec,
    ink: egui::Color32,
    strikethrough: bool,
) {
    if strikethrough {
        text::paint_line_sized_strikethrough(paint, rect, egui::Align::Min, label, spec, ink);
    } else {
        text::paint_line_sized(paint, rect, egui::Align::Min, label, spec, ink);
    }
}

fn leaf_label(paint: &egui::Painter, name_str: &str, spec: LeafLabelSpec) {
    let ctx = paint.ctx();
    let LeafLabelSpec {
        rect,
        layout_rect,
        weight,
        body_fill,
        alpha,
        in_trash,
    } = spec;
    let base_ink = theme::contrast_ink(body_fill).gamma_multiply(alpha);
    let name_ink = if in_trash {
        theme::contrast_danger_ink(body_fill, palette(ctx).red).gamma_multiply(alpha)
    } else {
        base_ink
    };
    let amount = bytes(weight);
    let two_lines = layout_rect.width() >= 52. && layout_rect.height() >= 28.;
    if !two_lines {
        let inner = rect.shrink2(egui::vec2(4.5, 2.));
        let layout_inner = layout_rect.shrink2(egui::vec2(4.5, 2.));
        let size = theme::TextRole::Caption
            .id(ctx)
            .size
            .min((layout_inner.height() - 1.).max(8.5))
            .clamp(8.5, 11.5);
        let text_line = if !in_trash && layout_inner.width() >= 112. {
            format!("{name_str} · {amount}")
        } else {
            name_str.to_owned()
        };
        let line_box = egui::Rect::from_min_size(
            inner.min,
            egui::vec2(layout_inner.width(), (size + 4.).min(layout_inner.height())),
        );
        let sized = text::SizedSpec {
            size,
            mono: false,
            strong: true,
            truncate_width: Some(line_box.width()),
        };
        paint_label_line(paint, line_box, &text_line, sized, name_ink, in_trash);
        return;
    }
    let height = (layout_rect.height() - 6.).min(32.);
    let limit = height * 0.44;
    let title_size = theme::TextRole::Caption.id(ctx).size.min(limit).max(9.);
    let mono_size = theme::TextRole::MonoSmall.id(ctx).size.min(limit).max(8.5);
    let inner = rect.shrink2(egui::vec2(5.5, 3.5));
    let layout_inner = layout_rect.shrink2(egui::vec2(5.5, 3.5));
    let label_box = egui::Rect::from_min_size(inner.min, egui::vec2(layout_inner.width(), height));
    let (first, second) = label_box.split_top_bottom_at_y(label_box.center().y);
    let title_spec = text::SizedSpec {
        size: title_size,
        mono: false,
        strong: true,
        truncate_width: Some(first.width()),
    };
    paint_label_line(paint, first, name_str, title_spec, name_ink, in_trash);
    text::paint_line_sized(
        paint,
        second,
        egui::Align::Min,
        &amount,
        text::SizedSpec {
            size: mono_size,
            mono: true,
            strong: false,
            truncate_width: Some(second.width()),
        },
        base_ink.gamma_multiply(0.88),
    );
}
