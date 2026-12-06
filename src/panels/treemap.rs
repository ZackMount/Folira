use super::View;
use crate::{
    browser::{Op, bytes, color, ext, fraction, name, path},
    map::{self, Block},
};
use egui::{
    CornerRadius, Mesh, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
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
fn clip_half_plane(poly: &[(Pos2, [f32; 4])], p0: Pos2, normal: Vec2) -> Vec<(Pos2, [f32; 4])> {
    if poly.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(poly.len() + 1);
    let mut prev = poly[poly.len() - 1];
    let mut prev_d = (prev.0 - p0).dot(normal);
    for &curr in poly {
        let curr_d = (curr.0 - p0).dot(normal);
        if curr_d >= 0. {
            if prev_d < 0. {
                let t = prev_d / (prev_d - curr_d);
                out.push(lerp_vertex(prev, curr, t));
            }
            out.push(curr);
        } else if prev_d >= 0. {
            let t = prev_d / (prev_d - curr_d);
            out.push(lerp_vertex(prev, curr, t));
        }
        prev = curr;
        prev_d = curr_d;
    }
    out
}

fn lerp_vertex(a: (Pos2, [f32; 4]), b: (Pos2, [f32; 4]), t: f32) -> (Pos2, [f32; 4]) {
    let pos = pos2(a.0.x + (b.0.x - a.0.x) * t, a.0.y + (b.0.y - a.0.y) * t);
    let col = [
        a.1[0] + (b.1[0] - a.1[0]) * t,
        a.1[1] + (b.1[1] - a.1[1]) * t,
        a.1[2] + (b.1[2] - a.1[2]) * t,
        a.1[3] + (b.1[3] - a.1[3]) * t,
    ];
    (pos, col)
}

fn clip_corner_arc(
    mut poly: Vec<(Pos2, [f32; 4])>,
    center: Pos2,
    radius: f32,
    start_angle: f32,
) -> Vec<(Pos2, [f32; 4])> {
    const STEPS: usize = 8;
    for step in 0..STEPS {
        let a0 = start_angle + step as f32 / STEPS as f32 * std::f32::consts::FRAC_PI_2;
        let a1 = start_angle + (step + 1) as f32 / STEPS as f32 * std::f32::consts::FRAC_PI_2;
        let p0 = center + vec2(a0.cos(), a0.sin()) * radius;
        let mid = f32::midpoint(a0, a1);
        // Point inward toward the corner center so the exterior corner triangle is trimmed cleanly.
        let inward = vec2(-mid.cos(), -mid.sin());
        poly = clip_half_plane(&poly, p0, inward);
        if poly.len() < 3 {
            break;
        }
    }
    poly
}

fn to_color32(c: [f32; 4]) -> egui::Color32 {
    egui::Color32::from_rgba_premultiplied(
        c[0].clamp(0., 255.).round() as u8,
        c[1].clamp(0., 255.).round() as u8,
        c[2].clamp(0., 255.).round() as u8,
        c[3].clamp(0., 255.).round() as u8,
    )
}

/// Concentric bottom-left and bottom-right corner radii shared by both the treemap mesh
/// clipper and hover/selection outlines so nested gutter blocks never poke out under strokes.
fn block_bottom_radii(rect: Rect, bounds: Rect, corner_r: f32) -> (f32, f32) {
    // `map::layout` reserves at most 1.5 pt of nested directory gutters (`1.0 + 0.5`) while
    // every sibling block is at least `map::MIN = 2.0 pt` wide/tall, so `< 1.95` uniquely
    // identifies true corner blocks without rounding adjacent siblings.
    const CORNER_GUTTER_LIMIT: f32 = 1.95;
    if corner_r <= 0.5 {
        return (0., 0.);
    }
    let max_r = rect.width().min(rect.height()) * 0.5;
    let dx_left = (rect.left() - bounds.left()).max(0.);
    let dx_right = (bounds.right() - rect.right()).max(0.);
    let dy_bottom = (bounds.bottom() - rect.bottom()).max(0.);
    let sw = if dx_left < CORNER_GUTTER_LIMIT && dy_bottom < CORNER_GUTTER_LIMIT {
        (corner_r - dx_left.max(dy_bottom)).clamp(0., max_r).floor()
    } else {
        0.
    };
    let se = if dx_right < CORNER_GUTTER_LIMIT && dy_bottom < CORNER_GUTTER_LIMIT {
        (corner_r - dx_right.max(dy_bottom))
            .clamp(0., max_r)
            .floor()
    } else {
        0.
    };
    (sw, se)
}

pub(crate) fn mesh(
    index: &Index,
    blocks: &[Block],
    palette_values: Palette,
    extension: Option<u16>,
    bounds: Rect,
    bottom_radius: f32,
) -> Mesh {
    let origin = bounds.min.to_vec2();
    let corner_r = bottom_radius.clamp(0., bounds.width().min(bounds.height()) * 0.5);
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
        let block_rect = block.rect.translate(origin);
        let r = block_rect.shrink(seam);
        let colors = shades(index, block, palette_values, extension);
        // Derive radii from the unshrunk block rect and subtract `seam` so the filled mesh
        // shares the exact arc center of the hover/selection stroke and never pokes underneath.
        let (left_r, right_r) = block_bottom_radii(block_rect, bounds, corner_r);
        let sw = (left_r - seam).max(0.);
        let se = (right_r - seam).max(0.);
        let touches_left_corner = corner_r > 0.5
            && r.left() < bounds.left() + corner_r
            && r.bottom() > bounds.bottom() - corner_r;
        let touches_right_corner = corner_r > 0.5
            && r.right() > bounds.right() - corner_r
            && r.bottom() > bounds.bottom() - corner_r;
        if sw <= 0.5 && se <= 0.5 && !touches_left_corner && !touches_right_corner {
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
            continue;
        }
        let mut poly: Vec<(Pos2, [f32; 4])> = [
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
        ]
        .into_iter()
        .zip(colors)
        .map(|(pt, c)| {
            let [cr, cg, cb, ca] = c.to_array();
            (
                pt,
                [f32::from(cr), f32::from(cg), f32::from(cb), f32::from(ca)],
            )
        })
        .collect();
        // Apply exact concentric block corner rounding first so corner leaf blocks hug the
        // rounded tile arc even when inset inside nested directory gutters, then trim against
        // the outer canvas arc so adjacent slivers never poke past the tile border either.
        if sw > 0.5 {
            poly = clip_corner_arc(
                poly,
                r.left_bottom() + vec2(sw, -sw),
                sw,
                std::f32::consts::FRAC_PI_2,
            );
        }
        if se > 0.5 && poly.len() >= 3 {
            poly = clip_corner_arc(poly, r.right_bottom() - vec2(se, se), se, 0.0);
        }
        if touches_left_corner && poly.len() >= 3 {
            poly = clip_corner_arc(
                poly,
                bounds.left_bottom() + vec2(corner_r, -corner_r),
                corner_r,
                std::f32::consts::FRAC_PI_2,
            );
        }
        if touches_right_corner && poly.len() >= 3 {
            poly = clip_corner_arc(
                poly,
                bounds.right_bottom() - vec2(corner_r, corner_r),
                corner_r,
                0.0,
            );
        }
        if poly.len() >= 3 {
            let start = mesh.vertices.len() as u32;
            for (pt, col) in &poly {
                mesh.colored_vertex(*pt, to_color32(*col));
            }
            for i in 1..(poly.len() as u32 - 1) {
                mesh.add_triangle(start, start + i, start + i + 1);
            }
        }
    }
    mesh
}
#[derive(Clone)]
struct PaintCache {
    blocks: Arc<Vec<Block>>,
    palette: Palette,
    extension: Option<u16>,
    bounds: Rect,
    bottom_radius_bits: u32,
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
    draw_blocks(ui, index, &blocks, rect, model, hovered);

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
fn paint(
    ui: &Ui,
    index: &Index,
    blocks: &Arc<Vec<Block>>,
    extension: Option<u16>,
    bounds: Rect,
    bottom_radius: f32,
) {
    let palette_values = palette(ui.ctx());
    let cache_id = ui.id().with("mesh");
    let cached = ui.ctx().data(|data| data.get_temp::<PaintCache>(cache_id));
    let bottom_radius_bits = bottom_radius.to_bits();
    let painted = if let Some(cache) = cached.filter(|x| {
        Arc::ptr_eq(&x.blocks, blocks)
            && x.palette == palette_values
            && x.extension == extension
            && x.bounds == bounds
            && x.bottom_radius_bits == bottom_radius_bits
    }) {
        cache.mesh
    } else {
        let mesh = Arc::new(mesh(
            index,
            blocks,
            palette_values,
            extension,
            bounds,
            bottom_radius,
        ));
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                cache_id,
                PaintCache {
                    blocks: blocks.clone(),
                    palette: palette_values,
                    extension,
                    bounds,
                    bottom_radius_bits,
                    mesh: mesh.clone(),
                },
            );
        });
        mesh
    };
    ui.painter().add(Shape::Mesh(painted));
}
fn corner_rounding(rect: Rect, bounds: Rect, bottom_radius: f32, inset: f32) -> CornerRadius {
    let corner_r = bottom_radius.clamp(0., bounds.width().min(bounds.height()) * 0.5);
    let (sw, se) = block_bottom_radii(rect, bounds, corner_r);
    CornerRadius {
        nw: 0,
        ne: 0,
        sw: (sw - inset).max(0.).round() as u8,
        se: (se - inset).max(0.).round() as u8,
    }
}
pub(crate) fn draw_blocks(
    ui: &Ui,
    index: &Index,
    blocks: &Arc<Vec<Block>>,
    bounds: Rect,
    model: &crate::browser::Model,
    hovered: Option<Block>,
) {
    let palette_values = palette(ui.ctx());
    let l = theme::look(ui.ctx());
    let bottom_radius = (l.rounding - l.border - 1.).max(0.);
    let origin = bounds.min.to_vec2();
    let disk = model.disk.as_ref().expect("active disk");
    paint(ui, index, blocks, model.extension, bounds, bottom_radius);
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
        let cr = corner_rounding(tracked, bounds, bottom_radius, 0.);
        ui.painter().rect_stroke(
            tracked,
            cr,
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
        let cr_outer = corner_rounding(tracked, bounds, bottom_radius, 0.);
        let cr_inner = corner_rounding(tracked, bounds, bottom_radius, 1.);
        ui.painter().rect_stroke(
            tracked,
            cr_outer,
            Stroke::new(3_f32, palette_values.crust.gamma_multiply(0.85)),
            StrokeKind::Inside,
        );
        ui.painter().rect_stroke(
            tracked.shrink(1.),
            cr_inner,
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
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(128., 64.));
        for dark in [true, false] {
            let palette = Palette::new(dark, Accent::Aurora);
            let result = mesh(&index, &blocks, palette, None, bounds, 0.);
            assert_eq!(result.vertices.len(), 4);
            assert_eq!(result.indices.len(), 6);
            assert_eq!(result.vertices[1].color, result.vertices[3].color);
            assert_ne!(result.vertices[0].color, result.vertices[1].color);
            assert_ne!(result.vertices[1].color, result.vertices[2].color);
            assert!(
                egui::Rgba::from(result.vertices[0].color).intensity()
                    > egui::Rgba::from(result.vertices[2].color).intensity()
            );
            // With bottom corner rounding enabled, every emitted vertex stays strictly inside
            // both concentric bottom-left and bottom-right circular arcs.
            let radius = 8.0_f32;
            let rounded = mesh(&index, &blocks, palette, None, bounds, radius);
            assert!(rounded.vertices.len() > 4);
            let left_arc_center = bounds.left_bottom() + egui::vec2(radius, -radius);
            let right_arc_center = bounds.right_bottom() - egui::vec2(radius, radius);
            for v in &rounded.vertices {
                if v.pos.x < left_arc_center.x && v.pos.y > left_arc_center.y {
                    assert!(
                        v.pos.distance(left_arc_center) <= radius + 0.15,
                        "vertex poked outside bottom-left arc: {:?}",
                        v.pos
                    );
                }
                if v.pos.x > right_arc_center.x && v.pos.y > right_arc_center.y {
                    assert!(
                        v.pos.distance(right_arc_center) <= radius + 0.15,
                        "vertex poked outside bottom-right arc: {:?}",
                        v.pos
                    );
                }
            }
        }
    }

    #[test]
    fn nested_gutter_corner_block_matches_hover_arc_and_spares_siblings() {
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
        let corner_id = index
            .insert(EntryId::ROOT, b"north.zip", Metadata::default())
            .unwrap();
        let sibling_id = index
            .insert(EntryId::ROOT, b"south.zip", Metadata::default())
            .unwrap();

        let bounds = egui::Rect::from_min_size(egui::pos2(10., 20.), egui::vec2(240., 120.));
        let bottom_radius = 9.0_f32;
        // Recreate a 2-level nested gutter block (`1.0 + 0.5 = 1.5 pt` inset from left & bottom)
        // plus an immediate right sibling (`dx_left >= 2.0`) that must not get a false notch.
        let corner_local = egui::Rect::from_min_max(egui::pos2(1.5, 86.5), egui::pos2(80., 118.5));
        let sibling_local =
            egui::Rect::from_min_max(egui::pos2(80.5, 86.5), egui::pos2(160., 118.5));
        let corner_world = corner_local.translate(bounds.min.to_vec2());
        let sibling_world = sibling_local.translate(bounds.min.to_vec2());

        let hover_cr = super::corner_rounding(corner_world, bounds, bottom_radius, 0.);
        assert_eq!(hover_cr.sw, 7);
        assert_eq!(hover_cr.se, 0);
        let sibling_cr = super::corner_rounding(sibling_world, bounds, bottom_radius, 0.);
        assert_eq!(sibling_cr.sw, 0);
        assert_eq!(sibling_cr.se, 0);

        let blocks = [Block {
            id: corner_id,
            rect: corner_local,
            aggregate: false,
            expanded: false,
            weight: 100,
        }];
        let built = mesh(
            &index,
            &blocks,
            Palette::new(true, Accent::Aurora),
            None,
            bounds,
            bottom_radius,
        );
        let stroke_r = f32::from(hover_cr.sw);
        let arc_center = corner_world.left_bottom() + egui::vec2(stroke_r, -stroke_r);
        let mut curved_vertices = 0;
        for v in &built.vertices {
            if v.pos.x < arc_center.x && v.pos.y > arc_center.y {
                curved_vertices += 1;
                assert!(
                    v.pos.distance(arc_center) <= stroke_r - 0.25,
                    "nested corner mesh vertex {:?} pokes outside hover stroke arc (center={arc_center:?}, r={stroke_r})",
                    v.pos
                );
            }
        }
        assert!(
            curved_vertices >= 6,
            "expected curved bottom-left arc vertices, got {curved_vertices}"
        );

        let sibling_mesh = mesh(
            &index,
            &[Block {
                id: sibling_id,
                rect: sibling_local,
                aggregate: false,
                expanded: false,
                weight: 100,
            }],
            Palette::new(true, Accent::Aurora),
            None,
            bounds,
            bottom_radius,
        );
        assert_eq!(sibling_mesh.vertices.len(), 4);
    }
}
