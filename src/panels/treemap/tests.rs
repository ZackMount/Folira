use super::{
    Block, Index, Key,
    geometry::{ExtBlend, mesh, shades_blended},
    highlights as hl,
};
use fs_index::{EntryFlags as F, EntryId, Metadata, Volume, VolumeId};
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
                    hl::paint_treemap_hover_wash(ui, bounds, 0., tracked);
                    let chrome = hl::CanvasChrome {
                        bounds,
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
    let run = |time: f64, target: Option<u16>| -> ExtBlend {
        let mut blend = ExtBlend::settled(None);
        let _ = ctx.run(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(400., 300.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    blend = ExtBlend::step(ui, target, true);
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
