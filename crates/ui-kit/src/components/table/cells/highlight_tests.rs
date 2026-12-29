use super::{PADDING, TextRole, highlighted_cell, paint_highlighted_text, text};
use crate::tokens::{self, Look, Palette};
use egui::{CentralPanel, Context, Frame, RawInput, Rect, Shape, pos2, vec2};

#[test]
fn cached_highlights_keep_cell_bounds_after_resizing_and_switching_themes() {
    let ctx = Context::default();
    let label = "文件夹/AppKit/InspectorPanel.swift";
    let hit = 0..label.len();
    let matches = std::slice::from_ref(&hit);
    for (width, scale, dark) in [(56., 1., false), (116., 2., true), (72., 1.5, false)] {
        let look = Look::default();
        let colors = Palette::new(dark, look.accent);
        tokens::apply(&ctx, look, colors);
        ctx.set_pixels_per_point(scale);
        let area = Rect::from_min_size(pos2(12., 5.), vec2(width, 30.));
        let bold_area = area.translate(vec2(0., 36.));
        let output = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(260., 140.))),
                ..RawInput::default()
            },
            |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    highlighted_cell(ui, area, label, matches);
                    paint_highlighted_text(
                        ui.painter(),
                        bold_area,
                        label,
                        TextRole::Body,
                        true,
                        colors.text,
                        matches,
                    );
                });
            },
        );
        let (bg, border) = super::highlight_pill_colors(colors);
        let rects: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Rect(r) if r.fill == bg && r.stroke.color == border => Some(r.rect),
                _ => None,
            })
            .collect();
        assert_eq!(rects.len(), 2);
        for (rect, target, strong, pad, add) in [
            (rects[0], area, false, PADDING, 6.),
            (rects[1], bold_area, true, 0., 5.),
        ] {
            let original = text::measure_line(&ctx, label, TextRole::Body, strong).cap_height_pt;
            assert!((rect.height() - original - add).abs() < 0.01);
            assert!((target.center().y - rect.center().y).abs() < 0.01);
            assert!((rect.left() - target.left() - pad).abs() < 0.01);
            assert!((rect.right() - target.right() + pad).abs() < 0.01);
        }
    }
}
