use super::{Atlas, cache, label_key, text, tokens};
use egui::{Align, Color32, Mesh, Rect, Shape, Ui, vec2};
use std::borrow::Cow;

/// Paint adjacent right-aligned cells with a common font, tint and opacity.
/// Hidden columns don't invoke the formatter.
///
/// # Panics
/// A previous panic while building text geometry poisoned the line cache.
pub fn value_cells<'a, const N: usize>(
    ui: &Ui,
    rects: [Rect; N],
    role: tokens::TextRole,
    color: Color32,
    label: impl Fn(usize) -> Cow<'a, str>,
) {
    let ctx = ui.ctx();
    let paint = ui.painter();
    let scale = ctx.pixels_per_point().clamp(1., 4.);
    let font = text::resolve_role(ctx, role, false);
    let dark = tokens::palette(ctx).dark;
    let cells: [_; N] = std::array::from_fn(|i| {
        let rect = rects[i].shrink2(vec2(super::super::cells::PADDING, 0.));
        (rect.is_positive() && ui.is_rect_visible(rect)).then(|| (rect, label(i)))
    });
    let cache = cache(ctx);
    let lines = Atlas::with(ctx, "folira-table-glyphs", |atlas| {
        let mut cache = cache.lock().expect("table glyph cache");
        cells.each_ref().map(|cell| {
            let (rect, label) = cell.as_ref()?;
            if rect.width() < 1. {
                return None;
            }
            let key = label_key(label, font, Some(rect.width()), dark, scale)?;
            cache.line(ctx, atlas, key, true)
        })
    });
    // A fallback or atlas rollover must keep its original paint order.
    let mut mesh = Mesh::default();
    let flush = |mesh: &mut Mesh| {
        if !mesh.is_empty() {
            paint.add(Shape::mesh(std::mem::take(mesh)));
        }
    };
    for (cell, line) in cells.into_iter().zip(lines) {
        let Some((rect, label)) = cell else { continue };
        let Some(line) = line else {
            flush(&mut mesh);
            text::paint_truncated(paint, rect, Align::Max, &label, role, false, color);
            continue;
        };
        text::record_label(paint, &label);
        if mesh.texture_id != line.texture {
            flush(&mut mesh);
            mesh.texture_id = line.texture;
        }
        let origin = line.origin(rect, Align::Max, scale);
        line.append(&mut mesh, origin, color);
    }
    flush(&mut mesh);
}

#[test]
fn batched_values_keep_cell_geometry_clipping_fallback_and_parent_opacity() {
    use crate::components::cell_role;
    use egui::{Context, RawInput, pos2};
    let labels = [
        "2.0 KB",
        "5",
        "0",
        "2026-12-29 16:24",
        "—",
        "9.9 GB",
        "不可见",
    ];
    for (scale, opacity) in [(1., 1.), (1.5, 0.45), (2., 0.8)] {
        let ctx = Context::default();
        let look = tokens::Look::default();
        tokens::apply(&ctx, look, tokens::Palette::new(true, look.accent));
        ctx.set_pixels_per_point(scale);
        let draw = |batch| {
            let frame = ctx.run(RawInput::default(), |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        ui.set_opacity(opacity);
                        ui.set_clip_rect(Rect::from_min_size(pos2(0., 0.), vec2(538., 64.)));
                        let cells = std::array::from_fn::<_, 7, _>(|i| {
                            Rect::from_min_size(pos2(i as f32 * 90., 8.5), vec2(90., 26.))
                        });
                        let role = tokens::TextRole::MonoSmall;
                        let ink = Color32::from_gray(181);
                        if batch {
                            value_cells(ui, cells, role, ink, |i| {
                                assert!(i < 6, "clipped cell was formatted");
                                labels[i].into()
                            });
                        } else {
                            for (rect, label) in cells.into_iter().zip(labels) {
                                cell_role(ui, rect, label, ink, true, role);
                            }
                        }
                    });
            });
            ctx.tessellate(frame.shapes, frame.pixels_per_point)
                .into_iter()
                .map(|job| {
                    let egui::epaint::Primitive::Mesh(mesh) = job.primitive else {
                        panic!("unexpected callback")
                    };
                    (job.clip_rect, mesh)
                })
                .collect::<Vec<_>>()
        };
        let original = draw(false);
        assert!(original.iter().any(|(_, mesh)| mesh.vertices.len() >= 4));
        assert_eq!(draw(true), original);
    }
}
