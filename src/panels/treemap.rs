use super::View;
use crate::{
    browser::{Op, bytes, color, ext, fraction, name, path},
    map::{self, Block},
};
use egui::{Mesh, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};
use fs_index::{GlobalEntryId as Key, VolumeIndex as Index};
use std::sync::Arc;
use ui_kit::{
    components as c,
    motion::{RectTrack, Spring},
    text,
    theme::{self, Palette, palette},
};

fn shades(index: &Index, b: Block, p: Palette, extension: Option<u16>) -> [egui::Color32; 4] {
    if b.aggregate {
        return p.cushion(p.no_extension, extension.is_some());
    }
    if index.is_dir(b.id) {
        if b.expanded {
            return [p.gutter(); 4];
        }
        // Unexpanded leaf directory (children below 2 px or budget reached): fill softly
        // instead of painting an empty dark gutter hole.
        return p.cushion(p.no_extension, extension.is_some());
    }
    let ext = index.ext(b.id);
    p.cushion(
        color(p, index.extension(ext)),
        extension.is_some_and(|selected| selected != ext),
    )
}
pub(crate) fn mesh(
    index: &Index,
    blocks: &[Block],
    palette_values: Palette,
    extension: Option<u16>,
    origin: Vec2,
) -> Mesh {
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(blocks.len() * 4);
    mesh.reserve_triangles(blocks.len() * 2);
    for &block in blocks {
        let container = index.is_dir(block.id) && !block.aggregate && block.expanded;
        let seam = if container || block.rect.width() < 6. || block.rect.height() < 6. {
            0.
        } else {
            0.35
        };
        let r = block.rect.translate(origin).shrink(seam);
        let colors = shades(index, block, palette_values, extension);
        let start = mesh.vertices.len() as u32;
        for (point, ink) in [
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
        ]
        .into_iter()
        .zip(colors)
        {
            mesh.colored_vertex(point, ink);
        }
        mesh.add_triangle(start, start + 1, start + 2);
        mesh.add_triangle(start, start + 2, start + 3);
    }
    mesh
}
#[derive(Clone)]
struct PaintCache {
    blocks: Arc<Vec<Block>>,
    palette: Palette,
    extension: Option<u16>,
    origin: Vec2,
    mesh: Arc<Mesh>,
}
pub fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    c::surface(ui, c::SurfaceKind::Canvas, 0., |ui| canvas(view, ui, out));
}
fn canvas(view: &View, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let (rect, res) = ui.allocate_exact_size(ui.available_size(), Sense::click());
    let disk = model.disk.as_ref().expect("published request");
    let catalog = view.catalog.expect("ready");
    let index = catalog.volumes[&disk.volume].index();
    let blocks = visible(ui, &catalog.disk, index, rect.size());
    if blocks.is_empty() {
        c::empty_state(ui, c::Icon::Grid, strings.map, strings.empty_disk, None);
        return;
    }
    let origin = rect.min.to_vec2();
    let menu_target_id = res.id.with("context-target");
    let own_menu_open = res.context_menu_opened();
    let any_popup_open = egui::Popup::is_any_open(ui.ctx());
    let pointer_pos = if res.secondary_clicked() || res.clicked() || res.double_clicked() {
        res.interact_pointer_pos().or_else(|| res.hover_pos())
    } else {
        res.hover_pos()
    };
    let hit = pointer_pos.and_then(|pos| map::hit(&blocks, pos - origin));
    // Freeze live hover focus and tooltips while a popup/context menu is open so moving the
    // cursor toward menu items never hijacks the target or pops up a competing tooltip card.
    let hovered = if any_popup_open || res.secondary_clicked() {
        None
    } else {
        hit
    };
    draw_blocks(ui, index, &blocks, origin, model, hovered);

    let mut menu_key = if own_menu_open && !res.secondary_clicked() {
        ui.ctx().data(|d| d.get_temp::<Key>(menu_target_id))
    } else {
        None
    };
    if let Some(b) = hit {
        let key = Key {
            volume: disk.volume,
            entry: b.id,
        };
        if res.secondary_clicked() {
            if !model.selected.items.contains_key(&key) {
                out.push(Op::Select(key, None, egui::Modifiers::NONE, false));
            }
            menu_key = Some(key);
            ui.ctx().data_mut(|d| d.insert_temp(menu_target_id, key));
        } else if !any_popup_open {
            out.push(Op::Hover(Some(key)));
            if res.clicked() {
                out.push(Op::Select(key, None, ui.input(|i| i.modifiers), true));
            }
            if res.double_clicked() && index.is_dir(b.id) {
                out.push(Op::Drill(b.id));
            }
            c::tooltip_card(res.clone(), u64::from(b.id.0), || {
                let title = path(index, b.id).display().to_string();
                let subtitle = b
                    .aggregate
                    .then(|| format!("{} · {}", strings.remainder, bytes(b.weight)));
                let rows = vec![
                    (strings.logical.to_owned(), bytes(index.logical(b.id))),
                    (strings.allocated.to_owned(), bytes(index.allocated(b.id))),
                    (
                        strings.disk_share.to_owned(),
                        format!(
                            "{:.2}%",
                            100. * fraction(
                                b.weight,
                                disk.metric.bytes(index, fs_index::EntryId::ROOT)
                            )
                        ),
                    ),
                    (
                        strings.extension.to_owned(),
                        ext(index, index.ext(b.id), strings),
                    ),
                ];
                (title, subtitle, rows)
            });
        }
    }
    if let Some(key) = menu_key.or_else(|| {
        (own_menu_open && !res.secondary_clicked())
            .then_some(model.selected.primary)
            .flatten()
    }) {
        view.menu(crate::commands::Panel::Map, &res, key, out);
    }
    if !res.context_menu_opened() {
        ui.ctx().data_mut(|d| d.remove::<Key>(menu_target_id));
    }
}
#[derive(Clone)]
struct Visible {
    source: Arc<Vec<Block>>,
    revision: (u64, u64),
    size: Vec2,
    blocks: Arc<Vec<Block>>,
}
fn visible(ui: &Ui, disk: &crate::disk::Projection, index: &Index, size: Vec2) -> Arc<Vec<Block>> {
    let key = ui.id().with("visible-blocks");
    let revision = index.revision();
    if let Some(hit) = ui.ctx().data(|d| d.get_temp::<Visible>(key))
        && Arc::ptr_eq(&hit.source, &disk.blocks)
        && hit.revision == revision
        && hit.size == size
    {
        return hit.blocks;
    }
    let blocks = disk.visible_blocks(index, size);
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            key,
            Visible {
                source: disk.blocks.clone(),
                revision,
                size,
                blocks: blocks.clone(),
            },
        );
    });
    blocks
}
fn paint(ui: &Ui, index: &Index, blocks: &Arc<Vec<Block>>, extension: Option<u16>, origin: Vec2) {
    let palette_values = palette(ui.ctx());
    let cache_id = ui.id().with("mesh");
    let cached = ui.ctx().data(|data| data.get_temp::<PaintCache>(cache_id));
    let painted = if let Some(cache) = cached.filter(|x| {
        Arc::ptr_eq(&x.blocks, blocks)
            && x.palette == palette_values
            && x.extension == extension
            && x.origin == origin
    }) {
        cache.mesh
    } else {
        let mesh = Arc::new(mesh(index, blocks, palette_values, extension, origin));
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                cache_id,
                PaintCache {
                    blocks: blocks.clone(),
                    palette: palette_values,
                    extension,
                    origin,
                    mesh: mesh.clone(),
                },
            );
        });
        mesh
    };
    ui.painter().add(Shape::Mesh(painted));
}
pub(crate) fn draw_blocks(
    ui: &Ui,
    index: &Index,
    blocks: &Arc<Vec<Block>>,
    origin: Vec2,
    model: &crate::browser::Model,
    hovered: Option<Block>,
) {
    let palette_values = palette(ui.ctx());
    let disk = model.disk.as_ref().expect("active disk");
    paint(ui, index, blocks, model.extension, origin);
    let mut selected = None;
    for b in blocks.iter() {
        let rect = b.rect.translate(origin);
        let key = Key {
            volume: disk.volume,
            entry: b.id,
        };
        if model.selected.items.contains_key(&key) || model.hover == Some(key) {
            selected = Some(rect);
        }
        let is_leaf = b.aggregate || !index.is_dir(b.id) || !b.expanded;
        if rect.width() >= 34. && rect.height() >= 14. && is_leaf {
            let label = name(index, b.id);
            let corners = shades(index, *b, palette_values, model.extension);
            leaf_label(ui, rect, &label, b.weight, corners[1]);
        }
    }
    if let Some(rect) = selected {
        let tracked = RectTrack::spring(
            ui.ctx(),
            ui.id().with("map-selected"),
            rect.translate(-origin),
            true,
            Spring::Snappy,
        )
        .translate(origin);
        ui.painter().rect_stroke(
            tracked,
            0.,
            Stroke::new(2_f32, palette_values.text),
            StrokeKind::Inside,
        );
    }
    if let Some(b) = hovered {
        let tracked = RectTrack::spring(
            ui.ctx(),
            ui.id().with("map-hovered"),
            b.rect,
            true,
            Spring::Snappy,
        )
        .translate(origin);
        ui.painter().rect_stroke(
            tracked,
            0.,
            Stroke::new(3_f32, palette_values.crust.gamma_multiply(0.85)),
            StrokeKind::Inside,
        );
        ui.painter().rect_stroke(
            tracked.shrink(1.),
            0.,
            Stroke::new(1.75_f32, palette_values.accent[0]),
            StrokeKind::Inside,
        );
    }
}

fn leaf_label(ui: &Ui, rect: egui::Rect, name_str: &str, weight: u64, body_fill: egui::Color32) {
    let ink = theme::contrast_ink(body_fill);
    let amount = bytes(weight);
    let paint = ui.painter_at(rect.shrink(0.5));
    let two_lines = rect.width() >= 52. && rect.height() >= 28.;
    if !two_lines {
        let inner = rect.shrink2(egui::vec2(3., 1.));
        let size = theme::TextRole::Caption
            .id(ui.ctx())
            .size
            .min((inner.height() - 1.).max(8.5))
            .clamp(8.5, 11.5);
        let text_line = if inner.width() >= 112. {
            format!("{name_str} · {amount}")
        } else {
            name_str.to_owned()
        };
        let line_box = egui::Rect::from_min_size(
            inner.min,
            egui::vec2(inner.width(), (size + 4.).min(inner.height())),
        );
        text::paint_line_sized(
            &paint,
            line_box,
            egui::Align::Min,
            &text_line,
            text::SizedSpec {
                size,
                mono: false,
                strong: true,
                truncate_width: Some(line_box.width()),
            },
            ink,
        );
        return;
    }
    let height = (rect.height() - 5.).min(32.);
    let limit = height * 0.44;
    let title_size = theme::TextRole::Caption
        .id(ui.ctx())
        .size
        .min(limit)
        .max(9.);
    let mono_size = theme::TextRole::MonoSmall
        .id(ui.ctx())
        .size
        .min(limit)
        .max(8.5);
    let inner = rect.shrink2(egui::vec2(4., 2.5));
    let label_box = egui::Rect::from_min_size(inner.min, egui::vec2(inner.width(), height));
    let (first, second) = label_box.split_top_bottom_at_y(label_box.center().y);
    text::paint_line_sized(
        &paint,
        first,
        egui::Align::Min,
        name_str,
        text::SizedSpec {
            size: title_size,
            mono: false,
            strong: true,
            truncate_width: Some(first.width()),
        },
        ink,
    );
    text::paint_line_sized(
        &paint,
        second,
        egui::Align::Min,
        &amount,
        text::SizedSpec {
            size: mono_size,
            mono: true,
            strong: false,
            truncate_width: Some(second.width()),
        },
        ink.gamma_multiply(0.88),
    );
}

#[cfg(test)]
mod tests {
    use super::{Block, Index, mesh};
    use fs_index::{EntryFlags as F, EntryId, Metadata, Volume, VolumeId};
    use ui_kit::tokens::{Accent, Palette};

    #[test]
    fn top_extensions_have_distinct_non_grey_colors() {
        for dark in [true, false] {
            let p = Palette::new(dark, Accent::Aurora);
            let mut seen = std::collections::HashSet::new();
            for ext in [
                "hds", "qcow2", "gguf", "pak", "bin", "mp4", "png", "zip", "rlib",
            ] {
                let color = super::color(p, ext.as_bytes());
                assert!(seen.insert(color), "{ext}");
                assert_ne!(color, p.overlay);
                let [r, g, b, _] = color.to_array();
                assert!(r.max(g).max(b) - r.min(g).min(b) > 24);
            }
            assert_ne!(super::color(p, b""), p.overlay);
            let ring: std::collections::HashSet<_> = (0..256)
                .map(|i| super::color(p, format!("unknown{i}").as_bytes()))
                .collect();
            assert_eq!(ring.len(), 12);
            for tint in ring {
                let fill = p.cushion(tint, false)[1];
                let lum = |color| {
                    let rgb = egui::Rgba::from(color);
                    0.2126 * rgb.r() + 0.7152 * rgb.g() + 0.0722 * rgb.b() + 0.05
                };
                let ratio = lum(fill) / lum(ui_kit::tokens::contrast_ink(fill));
                assert!(ratio.max(1. / ratio) >= 4.5);
            }
        }
    }

    #[test]
    fn unexpanded_leaf_directories_do_not_render_as_gutter_voids() {
        let mut index = Index::new(
            Volume {
                id: VolumeId(0),
                mount: "/".into(),
                uuid: String::new(),
                name: String::new(),
            },
            Metadata::default(),
        )
        .unwrap();
        let dir = index
            .insert(
                EntryId::ROOT,
                b"dense",
                Metadata {
                    inode: 2,
                    flags: F::IS_DIR,
                    ..Metadata::default()
                },
            )
            .unwrap();
        let block = Block {
            id: dir,
            rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(120., 80.)),
            aggregate: false,
            expanded: false,
            weight: 1024,
        };
        for dark in [true, false] {
            let p = Palette::new(dark, Accent::Aurora);
            let colors = super::shades(&index, block, p, None);
            assert_ne!(colors[1], p.gutter());
            assert_ne!(colors[0], colors[2]);
        }
    }

    #[test]
    fn cushion_uses_four_vertices_per_block_in_both_themes() {
        let mut index = Index::new(
            Volume {
                id: VolumeId(0),
                mount: "/".into(),
                uuid: String::new(),
                name: String::new(),
            },
            Metadata::default(),
        )
        .unwrap();
        let id = index
            .insert(EntryId::ROOT, b"photo.png", Metadata::default())
            .unwrap();
        let blocks = [Block {
            id,
            rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(128., 64.)),
            aggregate: false,
            expanded: false,
            weight: 1,
        }];
        for dark in [true, false] {
            let palette = Palette::new(dark, Accent::Aurora);
            let result = mesh(&index, &blocks, palette, None, egui::Vec2::ZERO);
            assert_eq!(result.vertices.len(), 4);
            assert_eq!(result.indices.len(), 6);
            assert_eq!(result.vertices[1].color, result.vertices[3].color);
            assert_ne!(result.vertices[0].color, result.vertices[1].color);
            assert_ne!(result.vertices[1].color, result.vertices[2].color);
            assert!(
                egui::Rgba::from(result.vertices[0].color).intensity()
                    > egui::Rgba::from(result.vertices[2].color).intensity()
            );
        }
    }
}
