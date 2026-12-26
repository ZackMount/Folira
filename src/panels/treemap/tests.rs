use super::{
    Block, Index, Key,
    geometry::{ExtBlend, mesh, shades_blended},
    highlights as hl,
};
use crate::disk::Request;
use egui::Rect;
use fs_index::{EntryFlags as F, EntryId, Metadata, Volume, VolumeId};
use std::sync::Arc;
use ui_kit::tokens::{Accent, Palette, TreemapColorTable, TreemapColors};

fn default_table(p: Palette) -> TreemapColorTable {
    TreemapColorTable::from_palette(p.treemap, &TreemapColors::default())
}

#[test]
fn top_extensions_have_distinct_non_grey_colors() {
    for dark in [true, false] {
        let p = Palette::new(dark, Accent::Aurora);
        let table = default_table(p);
        let mut seen = std::collections::HashSet::new();
        for ext in [
            "hds", "qcow2", "gguf", "pak", "bin", "mp4", "png", "zip", "rlib",
        ] {
            let color = table.color_for(ext.as_bytes());
            assert!(seen.insert(color), "{ext}");
            assert_ne!(color, p.overlay);
            let [r, g, b, _] = color.to_array();
            assert!(r.max(g).max(b) - r.min(g).min(b) > 24);
        }
        assert_ne!(table.color_for(b""), p.overlay);
        let ring: std::collections::HashSet<_> = (0..256)
            .map(|i| table.color_for(format!("unknown{i}").as_bytes()))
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
        let table = default_table(p);
        let colors = shades_blended(&index, block, p, &table, ExtBlend::settled(None));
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
        let table = default_table(palette);
        let result = mesh(&index, &blocks, palette, &table, None, bounds, 0.);
        assert_eq!(result.vertices.len(), 4);
        assert_eq!(result.indices.len(), 6);
        assert_eq!(result.vertices[1].color, result.vertices[3].color);
        assert_ne!(result.vertices[0].color, result.vertices[1].color);
        assert_ne!(result.vertices[1].color, result.vertices[2].color);
        assert!(
            egui::Rgba::from(result.vertices[0].color).intensity()
                > egui::Rgba::from(result.vertices[2].color).intensity()
        );
        let radius = 8.0_f32;
        let rounded = mesh(&index, &blocks, palette, &table, None, bounds, radius);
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
fn nested_gutter_corner_block_adapts_past_15pt_and_spares_siblings() {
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
    let bottom_radius = 17.0_f32;
    let corner_local = egui::Rect::from_min_max(egui::pos2(1.5, 96.5), egui::pos2(80., 118.5));
    let sibling_local = egui::Rect::from_min_max(egui::pos2(80.5, 96.5), egui::pos2(160., 118.5));

    let blocks = [Block {
        id: corner_id,
        rect: corner_local,
        aggregate: false,
        expanded: false,
        weight: 100,
    }];
    let pal = Palette::new(true, Accent::Aurora);
    let table = default_table(pal);
    let built = mesh(&index, &blocks, pal, &table, None, bounds, bottom_radius);
    let arc_center = bounds.left_bottom() + egui::vec2(bottom_radius, -bottom_radius);
    let expected_r = bottom_radius - 1.5 - 0.35;
    let mut curved_vertices = 0;
    let mut min_arc_y = f32::INFINITY;
    for v in &built.vertices {
        if v.pos.x < arc_center.x && v.pos.y > arc_center.y {
            curved_vertices += 1;
            min_arc_y = min_arc_y.min(v.pos.y);
            assert!(
                v.pos.distance(arc_center) <= expected_r + 0.15,
                "corner vertex {:?} poked outside concentric 17 pt arc (center={arc_center:?}, r={expected_r})",
                v.pos
            );
        }
    }
    assert!(
        curved_vertices >= 12,
        "expected smooth 16-step arc vertices, got {curved_vertices}"
    );
    assert!(
        bounds.bottom() - min_arc_y > 14.5,
        "corner curve plateaued at {} pt above bottom instead of adapting to 17 pt",
        bounds.bottom() - min_arc_y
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
        pal,
        &table,
        None,
        bounds,
        bottom_radius,
    );
    assert_eq!(sibling_mesh.vertices.len(), 4);
}

#[test]
fn selected_and_hover_highlight_rects_stay_strictly_independent() {
    let vol = VolumeId(0);
    let mut index = Index::new(
        Volume {
            id: vol,
            mount: "/".into(),
            uuid: String::new(),
            name: String::new(),
        },
        Metadata::default(),
    )
    .unwrap();
    let id1 = index
        .insert(EntryId::ROOT, b"a.bin", Metadata::default())
        .unwrap();
    let id2 = index
        .insert(EntryId::ROOT, b"b.bin", Metadata::default())
        .unwrap();
    let first = Block {
        id: id1,
        rect: egui::Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(50., 50.)),
        aggregate: false,
        expanded: false,
        weight: 100,
    };
    let second = Block {
        id: id2,
        rect: egui::Rect::from_min_size(egui::pos2(60., 0.), egui::vec2(50., 50.)),
        aggregate: false,
        expanded: false,
        weight: 100,
    };
    let blocks = [first, second];
    let k1 = Key {
        volume: vol,
        entry: first.id,
    };
    let k2 = Key {
        volume: vol,
        entry: second.id,
    };
    let mut model = crate::browser::Model::default();
    model.selected.select_single_for_test(k1, &index);
    model.hover = Some(k2);
    let h_direct =
        hl::resolve_highlight_rects(&blocks, vol, egui::Vec2::ZERO, &model, Some(second));
    assert_eq!(h_direct.selected, Some((k1, first.rect)));
    assert_eq!(h_direct.hover, Some((k2, second.rect)));

    let h_cross = hl::resolve_highlight_rects(&blocks, vol, egui::Vec2::ZERO, &model, None);
    assert_eq!(h_cross.selected, Some((k1, first.rect)));
    assert_eq!(h_cross.hover, Some((k2, second.rect)));
}

struct HighlightSample {
    fills: Vec<(egui::Rect, egui::Color32)>,
    strokes: Vec<(egui::Rect, egui::Color32, f32)>,
}

fn sample_treemap_highlights(
    ctx: &egui::Context,
    bounds: egui::Rect,
    t: f64,
    highlights: hl::Highlights,
) -> HighlightSample {
    let out = ctx.run(
        egui::RawInput {
            time: Some(t),
            screen_rect: Some(bounds),
            ..egui::RawInput::default()
        },
        |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    let animate = hl::canvas_size_stable(ui, bounds);
                    let tracked = hl::track_treemap_hover(ui, bounds, highlights, animate);
                    let single_samples =
                        hl::step_single_selection(ui, bounds, highlights.selected, animate);
                    let cam = super::viewport::CameraView::identity(bounds);
                    hl::paint_treemap_hover_wash(ui, cam, 0., tracked);
                    let chrome = hl::CanvasChrome {
                        bounds,
                        camera: cam,
                        bottom_radius: 0.,
                        panel_focused: true,
                        animate,
                    };
                    hl::paint_treemap_highlights(ui, chrome, highlights, &single_samples, tracked);
                });
        },
    );
    let mut fills = Vec::new();
    let mut strokes = Vec::new();
    for s in &out.shapes {
        if let egui::Shape::Rect(r) = &s.shape {
            if r.fill != egui::Color32::TRANSPARENT {
                fills.push((r.rect, r.fill));
            }
            if r.stroke.width > 0. {
                strokes.push((r.rect, r.stroke.color, r.stroke.width));
            }
        }
    }
    HighlightSample { fills, strokes }
}

#[test]
fn treemap_hover_glides_full_perimeter_and_matches_theme_without_inward_clipping() {
    let vol = VolumeId(0);
    let k1 = Key {
        volume: vol,
        entry: EntryId(1),
    };
    let k2 = Key {
        volume: vol,
        entry: EntryId(2),
    };
    let first = egui::Rect::from_min_size(egui::pos2(10., 10.), egui::vec2(80., 60.));
    let second = egui::Rect::from_min_size(egui::pos2(120., 10.), egui::vec2(80., 60.));
    let bounds = egui::Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(240., 120.));
    let ctx = egui::Context::default();
    let pal = Palette::new(false, Accent::Monochrome);
    ui_kit::tokens::apply(&ctx, ui_kit::tokens::Look::default(), pal);
    let mk = |sel, hov| hl::Highlights {
        selected: Some(sel),
        hover: Some(hov),
    };

    let f0 = sample_treemap_highlights(&ctx, bounds, 0.0, mk((k1, first), (k1, first)));
    let sel0 = f0
        .strokes
        .iter()
        .find(|(_, c, w)| *c == pal.accent[0] && (*w - 2.0).abs() < 0.1)
        .expect("outer selected stroke");
    assert!((sel0.0.width() - (first.width() - 1.0)).abs() < 0.25);
    assert!((sel0.0.height() - (first.height() - 1.0)).abs() < 0.25);
    assert!(f0.strokes.iter().all(|(_, _, w)| (*w - 1.5).abs() > 0.1));
    assert!(f0.fills.iter().any(|(r, _)| *r == first));

    let _ = sample_treemap_highlights(&ctx, bounds, 0.016, mk((k1, first), (k2, second)));
    let f_mid = sample_treemap_highlights(&ctx, bounds, 0.048, mk((k1, first), (k2, second)));
    let sel_mid = f_mid
        .strokes
        .iter()
        .find(|(_, c, w)| *c == pal.accent[0] && (*w - 2.0).abs() < 0.1)
        .expect("selected stroke locked on first");
    let hov_mid = f_mid
        .strokes
        .iter()
        .find(|(_, c, w)| *c == pal.switch_knob && (*w - 1.5).abs() < 0.1)
        .expect("theme-aligned monochrome hover stroke");
    assert!((sel_mid.0.center().x - first.center().x).abs() < 0.5);
    assert!(hov_mid.0.left() > first.left() + 10. && hov_mid.0.left() < second.left() - 10.);
    assert!((hov_mid.0.width() - (second.width() - 1.0)).abs() < 0.5);
    assert!((hov_mid.0.height() - (second.height() - 1.0)).abs() < 0.5);

    let _ = sample_treemap_highlights(&ctx, bounds, 0.064, mk((k2, second), (k2, second)));
    let f_settled = sample_treemap_highlights(&ctx, bounds, 0.70, mk((k2, second), (k2, second)));
    let sel_settled = f_settled
        .strokes
        .iter()
        .find(|(_, c, w)| *c == pal.accent[0] && (*w - 2.0).abs() < 0.1)
        .expect("settled selected stroke on second");
    assert!((sel_settled.0.center().x - second.center().x).abs() < 0.5);
    assert!((sel_settled.0.width() - (second.width() - 1.0)).abs() < 0.5);

    let aurora = Palette::new(true, Accent::Aurora);
    let style = hl::treemap_hover_style(aurora);
    assert_eq!(style.stroke, aurora.accent[1]);
    assert!(!style.monochrome);
}

#[test]
fn treemap_single_selection_and_hover_fade_in_and_out_cleanly() {
    let vol = VolumeId(0);
    let k1 = Key {
        volume: vol,
        entry: EntryId(1),
    };
    let k2 = Key {
        volume: vol,
        entry: EntryId(2),
    };
    let first = egui::Rect::from_min_size(egui::pos2(10., 10.), egui::vec2(80., 60.));
    let second = egui::Rect::from_min_size(egui::pos2(120., 10.), egui::vec2(80., 60.));
    let bounds = egui::Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(240., 120.));
    let ctx = egui::Context::default();
    let pal = Palette::new(false, Accent::Aurora);
    ui_kit::tokens::apply(&ctx, ui_kit::tokens::Look::default(), pal);
    let mk = |sel, hov| hl::Highlights {
        selected: sel,
        hover: hov,
    };

    let _ = sample_treemap_highlights(&ctx, bounds, 0.0, mk(None, None));
    let f_enter = sample_treemap_highlights(&ctx, bounds, 0.05, mk(Some((k1, first)), None));
    let enter_s = f_enter
        .strokes
        .iter()
        .find(|(r, _, w)| (r.center().x - first.center().x).abs() < 2.0 && *w >= 1.8 && *w <= 2.6)
        .expect("single selection fades in");
    assert!(enter_s.1.a() > 10 && enter_s.1.a() < pal.accent[0].a());
    let _ = sample_treemap_highlights(&ctx, bounds, 0.70, mk(Some((k1, first)), None));

    let f_switch = sample_treemap_highlights(
        &ctx,
        bounds,
        0.75,
        mk(Some((k2, second)), Some((k2, second))),
    );
    let exit_k1 = f_switch
        .strokes
        .iter()
        .find(|(r, _, w)| (r.center().x - first.center().x).abs() < 2.0 && (*w - 2.0).abs() < 0.2)
        .expect("departing k1 must fade out");
    assert!(exit_k1.1.a() > 20 && exit_k1.1.a() < pal.accent[0].a());
    assert!(
        f_switch
            .strokes
            .iter()
            .any(|(r, c, w)| (r.center().x - second.center().x).abs() < 2.0
                && *w >= 1.8
                && *w <= 2.6
                && c.a() > 10
                && c.a() < pal.accent[0].a())
    );

    let _ = sample_treemap_highlights(
        &ctx,
        bounds,
        1.40,
        mk(Some((k2, second)), Some((k2, second))),
    );
    let f_clear = sample_treemap_highlights(&ctx, bounds, 1.45, mk(None, None));
    assert!(
        f_clear
            .strokes
            .iter()
            .any(|(r, c, w)| (r.center().x - second.center().x).abs() < 2.0
                && (*w - 2.0).abs() < 0.2
                && c.a() > 15
                && c.a() < pal.accent[0].a()),
        "clearing single selection must fade out cleanly"
    );
    assert!(
        f_clear
            .fills
            .iter()
            .any(|(r, c)| (r.center().x - second.center().x).abs() < 2.0 && c.a() > 0),
        "leaving canvas must fade hover wash out cleanly"
    );
}

#[test]
fn extension_highlight_cross_fades_smoothly_and_handles_interruption() {
    use egui::{Rect, pos2, vec2};
    use ui_kit::theme;

    let ctx = egui::Context::default();
    let look = theme::Look::default();
    theme::apply(&ctx, look, Palette::new(false, look.accent));
    let run = |time: f64, target: Option<u32>| -> ExtBlend {
        let mut blend = ExtBlend::settled(None);
        let _ = ctx.run(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(400., 300.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    blend = ExtBlend::step(ui, (1, 0), target, true);
                });
            },
        );
        blend
    };

    let b0 = run(0.0, None);
    assert!(!b0.is_animating());
    assert_eq!(b0.mute_for(Some(1)), 0.0);
    assert_eq!(b0.mute_for(Some(2)), 0.0);

    let _ = run(0.10, Some(1));
    let b_mid = run(0.16, Some(1));
    assert!(b_mid.is_animating());
    assert_eq!(b_mid.mute_for(Some(1)), 0.0);
    assert!(
        b_mid.mute_for(Some(2)) > 0.05 && b_mid.mute_for(Some(2)) < 0.95,
        "expected smooth mid-fade for non-matching ext, got {}",
        b_mid.mute_for(Some(2))
    );

    let b1 = run(0.60, Some(1));
    assert!(!b1.is_animating());
    assert_eq!(b1.mute_for(Some(1)), 0.0);
    assert_eq!(b1.mute_for(Some(2)), 1.0);

    let _ = run(0.70, Some(2));
    let b_swap = run(0.76, Some(2));
    assert!(b_swap.is_animating());
    let m1 = b_swap.mute_for(Some(1));
    let m2 = b_swap.mute_for(Some(2));
    assert!(m1 > 0.05 && m1 < 0.95, "ext 1 should fade out: {m1}");
    assert!(m2 > 0.05 && m2 < 0.95, "ext 2 should fade in: {m2}");

    let b_int = run(0.77, None);
    assert!((b_int.mute_for(Some(1)) - m1).abs() < 0.25);
    let b_done = run(1.30, None);
    assert!(!b_done.is_animating());
    assert_eq!(b_done.mute_for(Some(1)), 0.0);
    assert_eq!(b_done.mute_for(Some(2)), 0.0);
}

#[test]
fn empty_treemap_state_centers_icon_and_text_inside_allocated_canvas() {
    use egui::{Rect, Sense, pos2, vec2};
    use ui_kit::{components as c, theme};

    let ctx = egui::Context::default();
    let look = theme::Look::default();
    theme::apply(&ctx, look, Palette::new(false, look.accent));
    let bounds = Rect::from_min_size(pos2(0., 0.), vec2(800., 360.));
    let s = crate::i18n::Locale::default().strings();

    let out = ctx.run(
        egui::RawInput {
            screen_rect: Some(bounds),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                        c::empty_state(ui, c::Icon::Grid, s.map, s.empty_disk, None);
                    });
                });
        },
    );

    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut painted = 0usize;
    for clipped in &out.shapes {
        let r = clipped.shape.visual_bounding_rect();
        if r.is_positive() {
            min_y = min_y.min(r.top());
            max_y = max_y.max(r.bottom());
            painted += 1;
        }
    }
    assert!(
        painted >= 3,
        "expected icon, title, and description shapes; got {painted}"
    );
    let center_y = f32::midpoint(min_y, max_y);
    assert!(
        (center_y - bounds.center().y).abs() < 24.0,
        "empty state must be centered around y={}, got [{min_y:.1}..{max_y:.1}] (center={center_y:.1})",
        bounds.center().y
    );
    assert!(
        max_y < bounds.bottom() - 40.0,
        "empty state text must never clip near bottom edge: max_y={max_y:.1}"
    );
}

struct ZoomRig {
    ctx: egui::Context,
    index: Index,
    disk: Request,
    blocks: Arc<Vec<Block>>,
    static_mesh: Arc<egui::Mesh>,
    bounds: Rect,
    time: f64,
}

impl ZoomRig {
    fn new() -> Self {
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
        let a = index
            .insert(EntryId::ROOT, b"alpha.dmg", Metadata::default())
            .unwrap();
        let b = index
            .insert(EntryId::ROOT, b"beta.mov", Metadata::default())
            .unwrap();
        let c = index
            .insert(EntryId::ROOT, b"corner.bin", Metadata::default())
            .unwrap();
        let bounds = Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(800., 500.));
        let blocks = Arc::new(vec![
            Block {
                id: a,
                rect: Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(400., 500.)),
                aggregate: false,
                expanded: false,
                weight: 1000,
            },
            Block {
                id: b,
                rect: Rect::from_min_size(egui::pos2(400., 0.), egui::vec2(400., 250.)),
                aggregate: false,
                expanded: false,
                weight: 600,
            },
            // Small block positioned right under the default BottomRight minimap at 4x centered.
            Block {
                id: c,
                rect: Rect::from_min_size(egui::pos2(475., 300.), egui::vec2(25., 18.)),
                aggregate: false,
                expanded: false,
                weight: 400,
            },
        ]);
        let ctx = egui::Context::default();
        let look = ui_kit::theme::Look::default();
        let pal = Palette::new(true, look.accent);
        ui_kit::theme::apply(&ctx, look, pal);
        let static_mesh = Arc::new(super::mesh(
            &index,
            &blocks,
            pal,
            &default_table(pal),
            None,
            bounds,
            0.,
        ));
        let disk = Request::new(&index);
        Self {
            ctx,
            index,
            disk,
            blocks,
            static_mesh,
            bounds,
            time: 1.0,
        }
    }

    fn frame(
        &mut self,
        dt: f64,
        events: Vec<egui::Event>,
        selected: Option<Key>,
    ) -> (super::viewport::CameraStep, Option<(egui::Pos2, Rect)>) {
        self.time += dt;
        let mut step_out = None;
        let mut mini_out = None;
        let s = crate::i18n::Locale::EN.strings();
        let _ = self.ctx.run(
            egui::RawInput {
                time: Some(self.time),
                screen_rect: Some(self.bounds),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let peek = super::minimap::peek_state(ui, self.bounds);
                        let lod_blocks: Vec<_> = self
                            .blocks
                            .iter()
                            .copied()
                            .map(crate::map::LodBlock::from_base)
                            .collect();
                        let step = super::viewport::step_camera(
                            ui,
                            &super::viewport::CameraInput {
                                index: &self.index,
                                bounds: self.bounds,
                                disk: &self.disk,
                                blocks: &lod_blocks,
                                selected,
                                animate: true,
                                any_popup_open: false,
                                marquee_active: false,
                                minimap: peek,
                            },
                        );
                        super::minimap::show(
                            ui,
                            &super::minimap::MinimapInput {
                                show: step.show_minimap,
                                camera: step.view,
                                static_mesh: &self.static_mesh,
                                animate: true,
                                any_popup_open: false,
                                strings: s,
                            },
                        );
                        step_out = Some(step);
                        mini_out = super::minimap::probe_rect(ui);
                    });
            },
        );
        (step_out.expect("step ran"), mini_out)
    }

    fn click_primary(&mut self, pos: egui::Pos2) {
        use egui::{Event, Modifiers, PointerButton};
        let _ = self.frame(
            0.016,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
            None,
        );
        let _ = self.frame(
            0.016,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
            None,
        );
    }
}

#[test]
fn treemap_pinch_wheel_right_drag_pan_and_right_click_stay_distinct() {
    use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, pos2, vec2};

    let mut rig = ZoomRig::new();
    let _ = rig.frame(0.016, vec![Event::PointerMoved(pos2(400., 250.))], None);

    // 1. Trackpad pinch zooms cleanly and activates minimap.
    let (s, _) = rig.frame(0.016, vec![Event::Zoom(3.0)], None);
    assert!(s.view.zoom > 2.8 && s.show_minimap);

    // 2. Pure one-handed mouse Right-drag pans and blocks context menu on release.
    let _ = rig.frame(
        0.016,
        vec![
            Event::PointerMoved(pos2(360., 240.)),
            Event::PointerButton {
                pos: pos2(360., 240.),
                button: PointerButton::Secondary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        None,
    );
    let (drag_s, _) = rig.frame(0.016, vec![Event::PointerMoved(pos2(280., 200.))], None);
    assert!(
        drag_s.pan_active(),
        "right-drag > 3.5px must enter pan mode"
    );
    assert!(
        drag_s.view.center.x > 0.51,
        "dragging left pans viewport right"
    );

    let (rel_s, _) = rig.frame(
        0.016,
        vec![Event::PointerButton {
            pos: pos2(280., 200.),
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        None,
    );
    assert!(
        rel_s.pan_just_ended(),
        "right-drag release must suppress context menu"
    );
    let after_release_x = rel_s.view.center.x;
    let (coast_s, _) = rig.frame(0.032, vec![], None);
    assert!(
        coast_s.view.center.x > after_release_x + 0.002,
        "right-drag release must coast smoothly with inertia"
    );

    // 3. Short Right-click (< 3.5px) must NOT trigger pan so context menu works normally.
    let _ = rig.frame(
        0.02,
        vec![
            Event::PointerMoved(pos2(300., 200.)),
            Event::PointerButton {
                pos: pos2(300., 200.),
                button: PointerButton::Secondary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        None,
    );
    let (click_s, _) = rig.frame(
        0.02,
        vec![Event::PointerButton {
            pos: pos2(301., 200.),
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        None,
    );
    assert!(
        !click_s.pan_active() && !click_s.pan_just_ended(),
        "short right-click must pass through to context menu"
    );

    // 4. Discrete mouse wheel zooms smoothly anchored at cursor.
    let before_z = click_s.view.zoom;
    let _ = rig.frame(
        0.02,
        vec![
            Event::PointerMoved(pos2(240., 180.)),
            Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0., 2.0),
                modifiers: Modifiers::NONE,
            },
        ],
        None,
    );
    let (wheel_s, _) = rig.frame(0.05, vec![], None);
    assert!(wheel_s.view.zoom > before_z + 0.1);
}

#[test]
fn treemap_pinch_returns_through_one_and_reverses_from_the_displayed_zoom() {
    use egui::{Event, pos2};

    let mut rig = ZoomRig::new();
    let mut tick = |events| rig.frame(1. / 60., events, None).0;
    let center = pos2(400., 250.);
    // The left file now fills the viewport, lowering the live zoom limit.
    let first = tick(vec![Event::PointerMoved(pos2(150., 380.)), Event::Zoom(3.)]);
    let near = tick(vec![
        Event::PointerMoved(pos2(440., 230.)),
        Event::Zoom(1.005 / first.view.zoom),
    ]);
    let under = tick(vec![Event::Zoom(0.984)]);
    assert!(
        near.view.zoom > 1. && under.view.zoom < 1.,
        "{:?} → {:?}",
        near.view,
        under.view
    );
    let shift = near.view.canvas_to_screen(center) - under.view.canvas_to_screen(center);
    assert!(shift.length() < 3., "center jumped by {shift:?}");
    assert_eq!(under.view.canvas_to_screen(center), center);

    // A quiet frame can occur between trackpad samples. A second one should
    // already be returning, and fresh input must take over the live camera.
    assert_eq!(tick(vec![]).view, under.view);
    let returning = tick(vec![]);
    assert!(returning.view.zoom > under.view.zoom && returning.view.zoom < 1.);
    let reversed = tick(vec![Event::Zoom(1.1)]);
    assert!(reversed.view.zoom > 1. && reversed.view.zoom < 1.1);
    assert_eq!(tick(vec![]).view, reversed.view);
}

#[test]
fn treemap_minimap_stays_put_drags_freely_and_resets_via_pill() {
    use egui::{Event, Modifiers, PointerButton, pos2};

    let mut rig = ZoomRig::new();
    let _ = rig.frame(0.016, vec![Event::PointerMoved(pos2(400., 250.))], None);
    let (_, mini0) = rig.frame(0.016, vec![Event::Zoom(4.0)], None);
    let (anchor0, rect0) = mini0.expect("minimap appears once zoomed");
    assert_eq!(anchor0, pos2(1.0, 1.0), "defaults to bottom-right");

    // Selecting a block under the minimap must NOT auto-jump the minimap away.
    let corner_key = Some(Key {
        volume: VolumeId(0),
        entry: rig.blocks[2].id,
    });
    let (_, mini_still) = rig.frame(
        0.30,
        vec![Event::PointerMoved(pos2(200., 120.))],
        corner_key,
    );
    let (anchor_still, _) = mini_still.expect("minimap remains visible");
    assert_eq!(
        anchor_still,
        pos2(1.0, 1.0),
        "minimap must stay wherever the user placed it without auto-avoidance"
    );

    // Right-dragging anywhere on the minimap relocates it cleanly to top-left.
    let grab_pt = rect0.center();
    let _ = rig.frame(
        0.016,
        vec![
            Event::PointerMoved(grab_pt),
            Event::PointerButton {
                pos: grab_pt,
                button: PointerButton::Secondary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        None,
    );
    let _ = rig.frame(0.016, vec![Event::PointerMoved(pos2(80., 50.))], None);
    let (_, mini_moved) = rig.frame(
        0.016,
        vec![Event::PointerButton {
            pos: pos2(80., 50.),
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        None,
    );
    let (anchor_after, _) = mini_moved.expect("relocated minimap");
    assert!(
        anchor_after.x < 0.15 && anchor_after.y < 0.15,
        "right-dragging minimap to top-left must relocate it, got {anchor_after:?}"
    );

    // Clicking the bottom-right zoom readout resets smoothly back to 1.0x.
    for _ in 0..45 {
        let _ = rig.frame(0.016, vec![], None);
    }
    let settled = rig.frame(0.016, vec![], None).1.expect("settled").1;
    rig.click_primary(pos2(settled.right() - 12.0, settled.bottom() - 8.0));
    let mut final_zoom = 4.0;
    for _ in 0..60 {
        final_zoom = rig.frame(0.016, vec![], None).0.view.zoom;
    }
    assert!(
        (final_zoom - 1.0).abs() < 0.02,
        "clicking zoom tag must smoothly reset zoom to 1.0x, got {final_zoom}"
    );
}

fn deep_lod_fixture() -> (Index, EntryId, Rect, Arc<Vec<Block>>) {
    use crate::disk::{Metric, Ordering};
    use fs_index::EntryFlags as F;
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
    let file_m = |inode, sz| Metadata {
        inode,
        allocated: sz,
        logical: sz,
        ..Metadata::default()
    };
    let _ = index.insert(EntryId::ROOT, b"giant.iso", file_m(1, 20_000_000_000));
    let dir = index
        .insert(
            EntryId::ROOT,
            b"deep",
            Metadata {
                inode: 2,
                flags: F::IS_DIR,
                ..Metadata::default()
            },
        )
        .unwrap();
    for i in 0..1_200_u64 {
        let _ = index.insert(
            dir,
            format!("f{i:04}.dat").as_bytes(),
            file_m(10 + i, 40_000),
        );
    }
    let bounds = Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(800., 500.));
    let base = Arc::new(crate::map::layout(
        &index,
        EntryId::ROOT,
        Metric::Allocated,
        bounds,
        &mut Ordering::default(),
    ));
    (index, dir, bounds, base)
}

#[test]
fn treemap_lod_animates_enter_exit_and_zooms_past_512x_until_single_file_fills() {
    use crate::disk::Metric;
    use egui::Event;

    let (index, dir, bounds, base) = deep_lod_fixture();
    let dir_block = base
        .iter()
        .find(|b| b.id == dir && !b.aggregate)
        .copied()
        .expect("deep dir visible at 1x");
    assert!(!dir_block.expanded, "deep dir must start collapsed at 1x");
    let dir_rect = dir_block.rect;

    let ctx = egui::Context::default();
    let look = ui_kit::theme::Look::default();
    ui_kit::theme::apply(&ctx, look, Palette::new(true, look.accent));
    let disk = Request::new(&index);
    let root = super::lod::LodRoot {
        volume: disk.volume,
        instance: disk.instance,
        root: disk.root.id,
    };

    let mut t = 1.0_f64;
    let mut run_step = |events: Vec<Event>| {
        t += 0.016;
        let (mut cam_out, mut entering_alphas, mut departing_count) = (None, Vec::new(), 0_usize);
        let _ = ctx.run(
            egui::RawInput {
                time: Some(t),
                screen_rect: Some(bounds),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let prev = super::lod::latest_for_base(ui, &base);
                        let step = super::viewport::step_camera(
                            ui,
                            &super::viewport::CameraInput {
                                index: &index,
                                bounds,
                                disk: &disk,
                                blocks: &prev,
                                selected: None,
                                animate: true,
                                any_popup_open: false,
                                marquee_active: false,
                                minimap: super::minimap::MinimapPeek::default(),
                            },
                        );
                        let frame = super::lod::resolve(
                            ui,
                            &index,
                            root,
                            Metric::Allocated,
                            &base,
                            step.view,
                            true,
                        );
                        entering_alphas = frame.group_alphas.values().copied().collect();
                        departing_count = frame.departing.len();
                        cam_out = Some(step.view);
                    });
            },
        );
        (cam_out.expect("cam"), entering_alphas, departing_count)
    };

    // Seed at 1x over the collapsed `deep` directory, then pinch into it and past 512x.
    let _ = run_step(vec![Event::PointerMoved(dir_rect.center())]);
    let (cam_in, alphas_in, _) = run_step(vec![Event::Zoom(64.0)]);
    assert!(cam_in.zoom_f64() > 60.0);
    assert!(
        alphas_in.iter().any(|&a| a > 0.0 && a < 0.99),
        "newly unfolded LOD groups must crossfade in smoothly, got {alphas_in:?}"
    );
    let (cam_deep, _, _) = run_step(vec![Event::Zoom(16.0)]);
    assert!(
        cam_deep.zoom_f64() > 700.0,
        "zoom must exceed 512x until a single file fills the viewport, got {}",
        cam_deep.zoom_f64()
    );
    for _ in 0..35 {
        let _ = run_step(vec![]);
    }
    let (_, _, dep_out) = run_step(vec![Event::Zoom(1.0 / 1024.0)]);
    assert!(
        dep_out > 0,
        "folding LOD back on zoom-out must preserve departing children for smooth dissolve"
    );
}

#[test]
fn explicit_focus_is_interruptible_and_never_reapplies_the_previous_zoom() {
    use super::viewport::{CameraCommand, push_camera_command};
    let mut rig = ZoomRig::new();
    let selected = Some(Key {
        volume: rig.disk.volume,
        entry: rig.blocks[2].id,
    });
    let step = 1. / 160.;
    let target = egui::pos2(0.61, 0.62);
    push_camera_command(&rig.ctx, CameraCommand::Frame(target, 9.));
    let first = rig.frame(step, vec![], selected).0;
    assert!(first.framing && first.view.is_identity());
    let mut live = first.view;
    for _ in 0..14 {
        live = rig.frame(step, vec![], selected).0.view;
    }
    assert!(live.zoom > 1. && live.zoom < 9.);
    let interrupted = rig.frame(step, vec![], None).0;
    assert!(!interrupted.framing && !interrupted.navigating);
    assert_eq!(interrupted.view, live);
    push_camera_command(&rig.ctx, CameraCommand::Frame(target, 4.));
    assert_eq!(rig.frame(step, vec![], selected).0.view, live);
    let mut landing = live;
    for _ in 0..240 {
        let next = rig.frame(step, vec![], selected).0;
        assert!(next.view.zoom >= landing.zoom && next.view.zoom <= 4.);
        landing = next.view;
    }
    assert_eq!(landing.zoom, 4.);
    assert_eq!(landing.center, target);
    assert_eq!(rig.frame(step, vec![], selected).0.view, landing);
}

#[test]
fn treemap_keyboard_camera_commands_and_drill_handoff_work_cleanly() {
    use super::viewport::{CameraCommand, push_camera_command};

    let mut rig = ZoomRig::new();
    let _ = rig.frame(0.016, vec![], None);

    // Pure keyboard zoom in + inertial Shift+Arrow pan + FollowBlock + Reset.
    push_camera_command(&rig.ctx, CameraCommand::ZoomStep(1.0));
    push_camera_command(&rig.ctx, CameraCommand::ZoomStep(1.0));
    let mut zoomed_s = rig.frame(0.016, vec![], None).0;
    for _ in 0..40 {
        zoomed_s = rig.frame(0.016, vec![], None).0;
    }
    assert!(zoomed_s.view.zoom > 1.8 && super::viewport::is_zoomed(&rig.ctx));

    push_camera_command(
        &rig.ctx,
        CameraCommand::KeyPan {
            dir: egui::vec2(1.0, 0.0),
            dt: 1.0 / 60.0,
        },
    );
    let panned = rig.frame(0.016, vec![], None).0;
    assert!(panned.view.center.x > 0.5);

    // Drilling into a folder while zoomed produces a seamless `drill_handoff` and resets to 1x.
    let sub = rig
        .index
        .insert(EntryId::ROOT, b"subdir", Metadata::default())
        .unwrap();
    rig.disk.root = crate::disk::Object::new(&rig.index, sub);
    let (drilled, _) = rig.frame(0.016, vec![], None);
    let handoff = drilled
        .drill_handoff
        .expect("drilling while zoomed must hand off live zoomed camera to scene");
    assert!(handoff.zoom > 1.8);
    assert!(
        drilled.view.is_identity(),
        "camera must reset cleanly to 1.0x once drill flight takes ownership"
    );
}

#[test]
fn wide_extension_colors_and_highlights_do_not_follow_a_recycled_id() -> anyhow::Result<()> {
    let mut index = Index::new(
        Volume {
            id: VolumeId(9),
            name: "x".into(),
            uuid: "9".into(),
            mount: "/x".into(),
        },
        Metadata::default(),
    )?;
    let id = crate::disk::seed_wide_extensions(&mut index)?;
    let slot = index.ext(id);
    let ctx = egui::Context::default();
    let look = ui_kit::theme::Look::default();
    let pal = Palette::new(true, look.accent);
    ui_kit::theme::apply(&ctx, look, pal);
    let table = Arc::new(default_table(pal));
    let rect = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400., 240.));
    let blocks = Arc::new(vec![Block {
        id,
        rect,
        expanded: false,
        aggregate: false,
        weight: 128,
    }]);
    let draw = |index: &Index, target: Option<u32>| {
        let mut result = None;
        drop(ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let blend = ExtBlend::step(ui, super::geometry::dictionary(index), target, true);
                let mesh =
                    super::geometry::cached_static_mesh(ui, index, &blocks, &table, None, rect, 0.);
                result = Some((blend, mesh));
            });
        }));
        result.unwrap()
    };
    let (blend, first) = draw(&index, Some(slot));
    assert_eq!(blend.mute_for(Some(0)), 1.);
    assert_eq!(blend.mute_for(Some(slot)), 0.);
    assert_eq!(
        first.vertices[0].color,
        pal.cushion(table.color_for(b"swift"), false)[0]
    );
    index.move_entry(id, EntryId::ROOT, b"scene.gguf")?;
    assert_eq!(index.ext(id), slot);
    let (reset, renamed) = draw(&index, None);
    assert!(!reset.is_animating());
    assert_eq!(reset.mute_for(Some(0)), 0.);
    assert!(!Arc::ptr_eq(&first, &renamed));
    assert_eq!(
        renamed.vertices[0].color,
        pal.cushion(table.color_for(b"gguf"), false)[0]
    );
    Ok(())
}
