use super::{
    CanvasChrome, canvas_size_stable, contours::trash_overlay_cached, paint_treemap_highlights,
    paint_treemap_hover_wash, paint_treemap_multi_contours, paint_treemap_selection_washes,
    paint_treemap_trash_contours, paint_treemap_trash_washes, resolve_highlight_rects,
    step_single_selection, track_treemap_hover, trash_overlay_alpha,
};
use crate::{disk::Request, map::Block};
use egui::{Rect, Shape};
use fs_index::{EntryId, GlobalEntryId as Key, Metadata, Volume, VolumeId, VolumeIndex as Index};
use std::sync::Arc;
use ui_kit::tokens::{Accent, Look, Palette, apply};

fn test_index() -> (Index, [EntryId; 4]) {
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
    let ids = [
        index
            .insert(EntryId::ROOT, b"a.bin", Metadata::default())
            .unwrap(),
        index
            .insert(EntryId::ROOT, b"b.bin", Metadata::default())
            .unwrap(),
        index
            .insert(EntryId::ROOT, b"c.bin", Metadata::default())
            .unwrap(),
        index
            .insert(EntryId::ROOT, b"d.bin", Metadata::default())
            .unwrap(),
    ];
    (index, ids)
}

fn test_blocks(ids: [EntryId; 4]) -> Arc<Vec<Block>> {
    let rects = [
        Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(100., 60.)),
        Rect::from_min_size(egui::pos2(100., 0.), egui::vec2(100., 60.)),
        Rect::from_min_size(egui::pos2(0., 60.), egui::vec2(100., 60.)),
        Rect::from_min_size(egui::pos2(100., 60.), egui::vec2(100., 60.)),
    ];
    Arc::new(
        ids.into_iter()
            .zip(rects)
            .map(|(id, rect)| Block {
                id,
                rect,
                aggregate: false,
                expanded: false,
                weight: 100,
            })
            .collect(),
    )
}

struct FrameShapes {
    stroke_rects: Vec<(Rect, egui::Color32, f32)>,
    contour_alphas: Vec<u8>,
    wash_verts: usize,
}

fn run_highlights_frame(
    ctx: &egui::Context,
    index: &Index,
    blocks: &Arc<Vec<Block>>,
    model: &crate::browser::Model,
    bounds: Rect,
    t: f64,
) -> FrameShapes {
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
                    let animate = canvas_size_stable(ui, bounds);
                    let mut hl = resolve_highlight_rects(
                        blocks,
                        VolumeId(0),
                        bounds.min.to_vec2(),
                        model,
                        None,
                    );
                    let tracked = track_treemap_hover(ui, bounds, hl, animate);
                    let single = (model.selected.len() <= 1).then_some(hl.selected).flatten();
                    let samples = step_single_selection(ui, bounds, single, animate);
                    let cam = crate::panels::treemap::viewport::CameraView::identity(bounds);
                    paint_treemap_selection_washes(ui, blocks, cam, 0., model, &samples);
                    paint_treemap_hover_wash(ui, cam, 0., tracked);
                    let chrome = CanvasChrome {
                        bounds,
                        camera: cam,
                        bottom_radius: 0.,
                        panel_focused: true,
                        animate,
                    };
                    paint_treemap_multi_contours(ui, index, blocks, chrome, model);
                    if model.selected.len() > 1 {
                        hl.selected = None;
                    }
                    paint_treemap_highlights(ui, chrome, hl, &samples, tracked);
                });
        },
    );
    let mut stroke_rects = Vec::new();
    let mut contour_alphas = Vec::new();
    let mut wash_verts = 0;
    for s in &out.shapes {
        match &s.shape {
            Shape::Rect(r) if r.stroke.width > 0. => {
                stroke_rects.push((r.rect, r.stroke.color, r.stroke.width));
            }
            Shape::Path(p) if p.stroke.width > 0. => {
                if let egui::epaint::ColorMode::Solid(c) = p.stroke.color {
                    contour_alphas.push(c.a());
                }
            }
            Shape::Mesh(m) => wash_verts += m.vertices.len(),
            _ => {}
        }
    }
    FrameShapes {
        stroke_rects,
        contour_alphas,
        wash_verts,
    }
}

#[test]
fn multi_to_single_to_single_and_disjoint_multi_all_fade_out_cleanly() {
    let (index, ids) = test_index();
    let blocks = test_blocks(ids);
    let bounds = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200., 120.));
    let ctx = egui::Context::default();
    let pal = Palette::new(true, Accent::Aurora);
    apply(&ctx, Look::default(), pal);

    let key = |id| Key {
        volume: VolumeId(0),
        entry: id,
    };
    let mut model = crate::browser::Model {
        disk: Some(Request::new(&index)),
        ..Default::default()
    };

    model
        .selected
        .select_many_for_test(&[key(ids[0]), key(ids[1])], &index);
    let _ = run_highlights_frame(&ctx, &index, &blocks, &model, bounds, 0.0);
    let multi_settled = run_highlights_frame(&ctx, &index, &blocks, &model, bounds, 0.5);
    assert_ne!(multi_settled.contour_alphas, [] as [u8; 0]);
    assert!(multi_settled.wash_verts >= 8);

    model.selected.select_single_for_test(key(ids[2]), &index);
    let m2s = run_highlights_frame(&ctx, &index, &blocks, &model, bounds, 0.54);
    assert!(
        !m2s.contour_alphas.is_empty(),
        "departing multi contour must fade out during Multi -> Single"
    );
    let c_rect = blocks[2].rect;
    assert!(
        m2s.stroke_rects
            .iter()
            .any(|(r, c, _)| (r.center() - c_rect.center()).length() < 3.0 && c.a() > 0),
        "entering Single C rim must begin fading in"
    );

    let _ = run_highlights_frame(&ctx, &index, &blocks, &model, bounds, 1.2);
    model.selected.select_single_for_test(key(ids[3]), &index);
    let s2s = run_highlights_frame(&ctx, &index, &blocks, &model, bounds, 1.24);
    let d_rect = blocks[3].rect;
    let exiting_c = s2s
        .stroke_rects
        .iter()
        .find(|(r, _, w)| (r.center() - c_rect.center()).length() < 3.0 && (*w - 2.0).abs() < 0.3)
        .expect("Single C must emit a departing fade-out stroke");
    assert!(exiting_c.1.a() > 20 && exiting_c.1.a() < pal.accent[0].a());
    assert!(
        s2s.stroke_rects
            .iter()
            .any(|(r, c, _)| (r.center() - d_rect.center()).length() < 3.0 && c.a() > 0),
        "Single D must emit an entering fade-in stroke"
    );

    let _ = run_highlights_frame(&ctx, &index, &blocks, &model, bounds, 1.9);
    model
        .selected
        .select_many_for_test(&[key(ids[0]), key(ids[1])], &index);
    let s2m = run_highlights_frame(&ctx, &index, &blocks, &model, bounds, 1.94);
    assert!(
        s2m.stroke_rects
            .iter()
            .any(|(r, c, _)| (r.center() - d_rect.center()).length() < 3.0
                && c.a() > 15
                && c.a() < pal.accent[0].a()),
        "Single D must fade out cleanly when transitioning into Multi"
    );
    assert_ne!(s2m.contour_alphas, [] as [u8; 0]);

    let _ = run_highlights_frame(&ctx, &index, &blocks, &model, bounds, 2.6);
    model
        .selected
        .select_many_for_test(&[key(ids[2]), key(ids[3])], &index);
    let m2m = run_highlights_frame(&ctx, &index, &blocks, &model, bounds, 2.64);
    assert!(
        m2m.contour_alphas.len() >= 4,
        "disjoint Multi -> Multi should paint both departing ghost and entering contour"
    );
}

#[test]
fn in_place_trash_updates_merged_red_contour_without_changing_layout_or_revision() {
    let (mut index, ids) = test_index();
    let blocks = test_blocks(ids);
    let bounds = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200., 120.));
    let ctx = egui::Context::default();
    let pal = Palette::new(true, Accent::Aurora);
    apply(&ctx, Look::default(), pal);

    let rev_before = index.revision();
    let run_trash_frame = |index: &Index, t: f64| {
        let mut contour_count = 0usize;
        let mut alpha_out = 0.0_f32;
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
                        let cam = crate::panels::treemap::viewport::CameraView::identity(bounds);
                        let chrome = CanvasChrome {
                            bounds,
                            camera: cam,
                            bottom_radius: 0.,
                            panel_focused: true,
                            animate: true,
                        };
                        alpha_out = trash_overlay_alpha(ui, index, &blocks, chrome, true);
                        paint_treemap_trash_washes(ui, index, &blocks, cam, 0., alpha_out);
                        paint_treemap_trash_contours(ui, index, &blocks, chrome, alpha_out);
                        let cache = trash_overlay_cached(ui, &blocks, index, bounds, 0.);
                        contour_count = cache.contours.len();
                    });
            },
        );
        let red_strokes = out
            .shapes
            .iter()
            .filter(|s| matches!(&s.shape, Shape::Path(p) if p.stroke.width > 0.))
            .count();
        (contour_count, alpha_out, red_strokes)
    };

    let (contours0, alpha0, strokes0) = run_trash_frame(&index, 0.0);
    assert_eq!(contours0, 0);
    assert_eq!(alpha0, 0.0);
    assert_eq!(strokes0, 0);

    assert_eq!(index.set_trashed_subtree(ids[0], true), 1);
    assert_eq!(index.set_trashed_subtree(ids[1], true), 1);
    assert_eq!(index.revision(), rev_before);

    let _ = run_trash_frame(&index, 0.05);
    let (contours1, alpha1, strokes1) = run_trash_frame(&index, 0.45);
    assert_eq!(
        contours1, 1,
        "adjacent trashed blocks must merge into one outer red contour"
    );
    assert!(alpha1 > 0.9);
    assert_eq!(strokes1, 2, "halo + red outer contour strokes");

    assert_eq!(index.set_trashed_subtree(ids[0], false), 1);
    assert_eq!(index.set_trashed_subtree(ids[1], false), 1);
    assert_eq!(index.revision(), rev_before);

    let _ = run_trash_frame(&index, 0.50);
    let (contours2, alpha2, strokes2) = run_trash_frame(&index, 0.53);
    assert_eq!(contours2, 0);
    assert!(
        alpha2 > 0.05 && alpha2 < 0.99,
        "restoring last trashed item should smoothly fade out (got alpha={alpha2})"
    );
    assert_eq!(
        strokes2, 2,
        "retained contour keeps painting during fade-out"
    );
    let (_, alpha3, strokes3) = run_trash_frame(&index, 1.0);
    assert!(alpha3 <= 0.002);
    assert_eq!(strokes3, 0);
}
