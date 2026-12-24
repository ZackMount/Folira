use super::{
    geometry::{ExtBlend, shades_blended},
    motion,
    viewport::CameraView,
};
use crate::{
    browser::{bytes, name},
    map::Block,
};
use egui::{Rect, Ui};
use fs_index::VolumeIndex as Index;
use ui_kit::{
    text,
    theme::{self, TreemapColorTable, palette},
};

const LABEL_W: f32 = 34.;
const LABEL_H: f32 = 14.;

fn overview_weight(zoom: f32) -> f32 {
    1. - ui_kit::motion::smoothstep((zoom - 1.).abs(), 0., 0.08)
}

fn label_reveal_alpha(visible: Rect, base: Rect, overview: f32) -> f32 {
    let w = ((visible.width() - LABEL_W) / 12.).clamp(0., 1.);
    let h = ((visible.height() - LABEL_H) / 6.).clamp(0., 1.);
    let reveal = w.min(h);
    // Labels that fit at rest must reach full opacity before the last camera frame.
    if base.width() >= LABEL_W && base.height() >= LABEL_H {
        reveal + (1. - reveal) * overview
    } else {
        reveal
    }
}

pub(super) struct LabelPass<'a> {
    pub index: &'a Index,
    pub base_blocks: &'a [Block],
    pub lod: &'a super::lod::LodFrame,
    pub cam: CameraView,
    pub frame_windows: Option<[Rect; 2]>,
    pub animated: Option<Vec<motion::AnimatedLabel>>,
    pub color_table: &'a TreemapColorTable,
    pub ext_blend: ExtBlend,
}

pub(super) fn paint_leaf_labels(ui: &Ui, pass: LabelPass<'_>) {
    let LabelPass {
        index,
        base_blocks,
        lod,
        cam,
        frame_windows,
        animated,
        color_table,
        ext_blend,
    } = pass;
    let bounds = cam.bounds;
    let palette_values = palette(ui.ctx());
    let bounds_painter = ui.painter().with_clip_rect(bounds);
    if let Some(animated_labels) = animated {
        for al in animated_labels {
            let b = base_blocks[al.block_index];
            let settled_rect = cam.rect_to_screen(b.rect);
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
        let overview = overview_weight(cam.zoom);
        let min_scale = cam.zoom.min(1.);
        let windows = frame_windows.map(|windows| {
            windows.map(|window| {
                Rect::from_min_max(
                    (window.min.to_vec2() * bounds.size()).to_pos2(),
                    (window.max.to_vec2() * bounds.size()).to_pos2(),
                )
            })
        });
        for lb in lod.blocks.iter() {
            let b = lb.block;
            if b.expanded {
                continue;
            }
            let rect = cam.rect64_to_screen(lb.rect64);
            if !rect.intersects(bounds) {
                continue;
            }
            // When zoomed deep inside a large block, pin its label cleanly inside the visible
            // slice of the viewport so the user can still read what block they are inspecting.
            let vis = rect.intersect(bounds);
            if vis.width() < LABEL_W * min_scale || vis.height() < LABEL_H * min_scale {
                continue;
            }
            // Don't shape and rasterize hundreds of transient filenames for tiles
            // that are too small or offscreen in both the starting and final views.
            if let Some(views) = &windows
                && !views.iter().any(|window| {
                    let visible = b.rect.intersect(*window);
                    visible.width() * bounds.width() >= LABEL_W * window.width()
                        && visible.height() * bounds.height() >= LABEL_H * window.height()
                })
            {
                continue;
            }
            let lod_alpha = lod.alpha_for(lb.lod_group);
            if lod_alpha <= 0.02 {
                continue;
            }
            let block_ext = (!b.aggregate && !index.is_dir(b.id)).then(|| index.ext(b.id));
            let reveal = label_reveal_alpha(vis, b.rect, overview);
            let alpha = (1.0 - 0.30 * ext_blend.mute_for(block_ext)) * reveal * lod_alpha;
            if alpha <= 0.02 {
                continue;
            }
            let label = name(index, b.id);
            let corners = shades_blended(index, b, palette_values, color_table, ext_blend);
            leaf_label(
                &bounds_painter,
                &label,
                LeafLabelSpec {
                    rect: vis,
                    layout_rect: vis,
                    weight: b.weight,
                    body_fill: corners[1],
                    alpha,
                    in_trash: crate::browser::is_in_trash(index, b.id),
                },
            );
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
    let two_lines = layout_rect.width() >= 52. && layout_rect.height() >= 28.;
    if !two_lines {
        let inner = rect.shrink2(egui::vec2(4.5, 2.));
        let layout_inner = layout_rect.shrink2(egui::vec2(4.5, 2.));
        let size = theme::TextRole::Caption
            .id(ctx)
            .size
            .min((layout_inner.height() - 1.).max(8.5))
            .clamp(8.5, 11.5);
        let with_size;
        let text_line = if !in_trash && layout_inner.width() >= 112. {
            with_size = format!("{name_str} · {}", bytes(weight));
            &with_size
        } else {
            name_str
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
        paint_label_line(paint, line_box, text_line, sized, name_ink, in_trash);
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
        &bytes(weight),
        text::SizedSpec {
            size: mono_size,
            mono: true,
            strong: false,
            truncate_width: Some(second.width()),
        },
        base_ink.gamma_multiply(0.88),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_labels_converge_to_their_resting_visibility_from_both_sides() {
        for (width, expected) in [(35., 1.), (33., 0.)] {
            let base = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 15.));
            for zoom in [0.999, 1., 1.001] {
                let visible = Rect::from_min_size(base.min, base.size() * zoom);
                let alpha = label_reveal_alpha(visible, base, overview_weight(zoom));
                assert!((alpha - expected).abs() < 0.001, "{width} pt at {zoom}×");
            }
        }
    }
}
