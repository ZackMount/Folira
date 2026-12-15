use super::{SceneInput, paint::probe, step_and_paint_scene};
use crate::{
    disk::Request,
    map::Block,
    panels::treemap::{geometry::ExtBlend, mesh},
};
use egui::{Pos2, Rect, Vec2, pos2, vec2};
use fs_index::{EntryFlags as F, EntryId, Metadata, Volume, VolumeId, VolumeIndex as Index};
use std::sync::Arc;
use ui_kit::tokens::{Accent, Look, Palette, TreemapColorTable, TreemapColors, apply};

const BOUNDS: Rect = Rect::from_min_max(Pos2::ZERO, pos2(400., 200.));

struct Rig {
    ctx: egui::Context,
    pal: Palette,
    table: TreemapColorTable,
    t: f64,
}

struct Sample {
    animating: bool,
    rects: Vec<Rect>,
    departing: usize,
}

impl Rig {
    fn new(reduce_motion: bool) -> Self {
        let ctx = egui::Context::default();
        let pal = Palette::new(true, Accent::Aurora);
        apply(
            &ctx,
            Look {
                reduce_motion,
                ..Look::default()
            },
            pal,
        );
        let table = TreemapColorTable::from_palette(pal.treemap, &TreemapColors::default());
        Self {
            ctx,
            pal,
            table,
            t: 0.,
        }
    }

    fn frame(&mut self, index: &Index, disk: &Request, blocks: &Arc<Vec<Block>>) -> Sample {
        self.frame_with_bounds(index, disk, disk.size, BOUNDS, blocks, true)
    }

    fn frame_with_bounds(
        &mut self,
        index: &Index,
        disk: &Request,
        layout_size: Vec2,
        bounds: Rect,
        blocks: &Arc<Vec<Block>>,
        animate: bool,
    ) -> Sample {
        self.t += 1. / 60.;
        let static_mesh = Arc::new(mesh(index, blocks, self.pal, &self.table, None, bounds, 0.));
        let mut out = None;
        let _ = self.ctx.run(
            egui::RawInput {
                time: Some(self.t),
                screen_rect: Some(bounds),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let frame = step_and_paint_scene(
                            ui,
                            &SceneInput {
                                index,
                                disk,
                                layout_size,
                                layout_revision: index.revision(),
                                blocks,
                                lod: None,
                                static_mesh: &static_mesh,
                                color_table: &self.table,
                                ext_blend: ExtBlend::settled(None),
                                bounds,
                                bottom_radius: 0.,
                                animate,
                                camera: crate::panels::treemap::viewport::CameraView::identity(
                                    bounds,
                                ),
                                prev_camera: None,
                            },
                        );
                        let (rects, departing) = probe(ui);
                        out = Some(Sample {
                            animating: frame.labels.is_some(),
                            rects,
                            departing,
                        });
                    });
            },
        );
        out.expect("frame ran")
    }

    fn settle(&mut self, index: &Index, disk: &Request, blocks: &Arc<Vec<Block>>) -> usize {
        (1..=600)
            .find(|_| !self.frame(index, disk, blocks).animating)
            .expect("scene comes to rest")
    }
}

fn hierarchy() -> (Index, EntryId, EntryId, EntryId) {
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
    let dir = Metadata {
        flags: F::IS_DIR,
        ..Metadata::default()
    };
    let sub = index.insert(EntryId::ROOT, b"sub", dir).unwrap();
    let sibling = index.insert(EntryId::ROOT, b"sibling", dir).unwrap();
    let file = index
        .insert(sub, b"model.gguf", Metadata::default())
        .unwrap();
    (index, sub, sibling, file)
}

fn block(id: EntryId, pos: Pos2, size: Vec2, expanded: bool) -> Block {
    Block {
        id,
        rect: Rect::from_min_size(pos, size),
        aggregate: false,
        expanded,
        weight: 1,
    }
}

#[test]
fn arrival_inflates_then_hands_off_to_static_mesh() {
    let mut rig = Rig::new(false);
    let (index, sub, sibling, _) = hierarchy();
    let disk = Request::new(&index);
    let blocks = Arc::new(vec![
        block(sub, pos2(0., 0.), vec2(250., 200.), false),
        block(sibling, pos2(250., 0.), vec2(150., 200.), false),
    ]);
    assert!(rig.frame(&index, &disk, &blocks).animating);
    let frames = rig.settle(&index, &disk, &blocks);
    assert!(
        frames > 10 && frames < 150,
        "settles in a natural time: {frames}"
    );
    let rest = rig.frame(&index, &disk, &blocks);
    assert_eq!(
        rest.rects,
        blocks.iter().map(|b| b.rect).collect::<Vec<_>>()
    );
}

#[test]
fn reflow_squeezes_survivors_continuously_and_bursts_leavers() {
    let mut rig = Rig::new(false);
    let (index, sub, sibling, _) = hierarchy();
    let disk = Request::new(&index);
    let before = Arc::new(vec![
        block(sub, pos2(0., 0.), vec2(200., 200.), false),
        block(sibling, pos2(200., 0.), vec2(200., 200.), false),
    ]);
    rig.settle(&index, &disk, &before);
    let after = Arc::new(vec![block(sub, pos2(0., 0.), vec2(400., 200.), false)]);
    let mut last = 200.;
    let mut overshoot = false;
    let mut saw_departing = false;
    for _ in 0..240 {
        let s = rig.frame(&index, &disk, &after);
        let right = s.rects[0].max.x;
        assert!(
            (right - last).abs() < 60.,
            "no teleporting: {last} -> {right}"
        );
        overshoot |= right > 401.;
        saw_departing |= s.departing > 0;
        last = right;
        if !s.animating {
            break;
        }
    }
    assert!(overshoot, "soft-body spring rebounds past its rest edge");
    assert!(saw_departing);
    assert_eq!(last, 400.);
    assert_eq!(rig.frame(&index, &disk, &after).departing, 0);
}

#[test]
fn drill_in_zooms_content_out_of_its_parent_block() {
    let mut rig = Rig::new(false);
    let (index, sub, sibling, file) = hierarchy();
    let root = Request::new(&index);
    let parent = Arc::new(vec![
        block(sub, pos2(0., 0.), vec2(200., 200.), true),
        block(sibling, pos2(200., 0.), vec2(200., 200.), false),
    ]);
    rig.settle(&index, &root, &parent);
    let mut drilled = root.clone();
    drilled.root = crate::disk::Object::new(&index, sub);
    let child = Arc::new(vec![block(file, pos2(0., 0.), vec2(400., 200.), false)]);
    let first = rig.frame(&index, &drilled, &child);
    assert!(first.animating);
    assert!(
        first.rects[0].max.x <= 210.,
        "new content starts inside the block it zooms out of: {:?}",
        first.rects[0]
    );
    rig.settle(&index, &drilled, &child);
    assert_eq!(rig.frame(&index, &drilled, &child).rects[0], child[0].rect);
}

#[test]
fn reduced_motion_snaps_without_animating() {
    let mut rig = Rig::new(true);
    let (index, sub, _, _) = hierarchy();
    let disk = Request::new(&index);
    let blocks = Arc::new(vec![block(sub, pos2(0., 0.), vec2(400., 200.), false)]);
    assert!(!rig.frame(&index, &disk, &blocks).animating);
}

#[test]
fn diagonal_or_overtaking_moves_relocate_instead_of_folding() {
    let mut rig = Rig::new(false);
    let (index, sub, sibling, _) = hierarchy();
    let disk = Request::new(&index);
    let before = Arc::new(vec![
        block(sub, pos2(0., 0.), vec2(100., 100.), false),
        block(sibling, pos2(100., 0.), vec2(100., 100.), false),
    ]);
    rig.settle(&index, &disk, &before);
    // `sub` hops diagonally; `sibling` slides straight left underneath where `sub` was.
    let after = Arc::new(vec![
        block(sub, pos2(300., 100.), vec2(100., 100.), false),
        block(sibling, pos2(0., 0.), vec2(100., 100.), false),
    ]);
    let first = rig.frame(&index, &disk, &after);
    assert_eq!(first.rects[0], after[0].rect, "never travels diagonally");
    assert!(first.departing > 0, "old spot fades out as a ghost");
    assert!(
        first.rects[1].min.x > 0. && first.rects[1].min.x < 100.,
        "straight slide glides"
    );
    rig.settle(&index, &disk, &after);
}

#[test]
fn layout_republished_mid_zoom_keeps_gliding_without_relocations() {
    let mut rig = Rig::new(false);
    let (index, sub, sibling, file) = hierarchy();
    let root = Request::new(&index);
    let parent = Arc::new(vec![
        block(sub, pos2(0., 0.), vec2(200., 200.), true),
        block(sibling, pos2(200., 0.), vec2(200., 200.), false),
        block(file, pos2(0., 0.), vec2(200., 200.), false),
    ]);
    rig.settle(&index, &root, &parent);
    let mut drilled = root.clone();
    drilled.root = crate::disk::Object::new(&index, sub);
    let child = Arc::new(vec![block(file, pos2(0., 0.), vec2(400., 200.), false)]);
    for _ in 0..4 {
        rig.frame(&index, &drilled, &child);
    }
    // Same geometry, fresh allocation (a revision bump while the camera is still moving).
    let republished = Arc::new(child.to_vec());
    let s = rig.frame(&index, &drilled, &republished);
    assert!(s.animating);
    assert!(
        s.rects[0].width() > 200. && s.rects[0].width() < 400.,
        "still mid-zoom, no relocation: {:?}",
        s.rects[0]
    );
    rig.settle(&index, &drilled, &republished);
}

/// Pulling back from a tiny deep folder to the root is one smooth camera flight: no cell
/// overshoots its rest rect, and cells never swap sides of the canvas on the way.
#[test]
fn deep_drill_out_flies_without_overshoot_or_side_swaps() {
    let mut rig = Rig::new(false);
    let (index, sub, sibling, file) = hierarchy();
    let root = Request::new(&index);
    let mut deep = root.clone();
    deep.root = crate::disk::Object::new(&index, sub);
    let inside = Arc::new(vec![block(file, pos2(0., 0.), vec2(400., 200.), false)]);
    rig.settle(&index, &deep, &inside);
    // In the root view the folder is a 20x10 sliver far on the right.
    let outside = Arc::new(vec![
        block(sibling, pos2(0., 0.), vec2(380., 200.), false),
        block(sub, pos2(380., 190.), vec2(20., 10.), true),
        block(file, pos2(380., 190.), vec2(20., 10.), false),
    ]);
    for _ in 0..240 {
        let s = rig.frame(&index, &root, &outside);
        let sib = s.rects[0];
        assert!(
            sib.min.x >= -1e-3 - 380. * 40.,
            "stays left of its rest edge"
        );
        assert!(
            sib.max.x <= 380. + 1e-3 || sib.min.x < 0.,
            "never overshoots: {sib:?}"
        );
        let f = s.rects[2];
        assert!(
            f.min.x >= sib.min.x - 1e-3,
            "file never crosses to the sibling's side"
        );
        if !s.animating {
            break;
        }
    }
    let rest = rig.frame(&index, &root, &outside);
    assert_eq!(rest.rects[0], outside[0].rect);
    assert_eq!(rest.departing, 0);
}

/// Even if a child folder's internal layout differs between parent and child views, zooming
/// keeps the incoming packing strictly rigid and non-overlapping — never collapsing across a
/// diagonal or tearing holes in the canvas.
#[test]
fn zoom_never_folds_or_overlaps_cells_when_subdivision_changes() {
    let mut rig = Rig::new(false);
    let (mut index, sub, sibling, file_a) = hierarchy();
    let file_b = index
        .insert(sub, b"weights.bin", Metadata::default())
        .unwrap();
    let root = Request::new(&index);
    // In parent, `sub` splits left/right.
    let parent = Arc::new(vec![
        block(sub, pos2(0., 0.), vec2(360., 200.), true),
        block(file_a, pos2(0., 0.), vec2(180., 200.), false),
        block(file_b, pos2(180., 0.), vec2(180., 200.), false),
        block(sibling, pos2(360., 0.), vec2(40., 200.), false),
    ]);
    rig.settle(&index, &root, &parent);
    let mut drilled = root.clone();
    drilled.root = crate::disk::Object::new(&index, sub);
    // In child, suppose `sub` splits top/bottom instead.
    let child = Arc::new(vec![
        block(file_a, pos2(0., 0.), vec2(400., 100.), false),
        block(file_b, pos2(0., 100.), vec2(400., 100.), false),
    ]);
    for _ in 0..180 {
        let s = rig.frame(&index, &drilled, &child);
        assert!(
            !s.rects[0].intersect(s.rects[1]).is_positive(),
            "live zoom cells must never fold across each other: {:?} vs {:?}",
            s.rects[0],
            s.rects[1]
        );
        if !s.animating {
            break;
        }
    }
}

#[test]
fn relocations_strip_grid_catches_overtakes_and_keeps_monotonic_slides() {
    // Row 0: a and b swap left/right (overtake -> both relocate).
    // Row 1: c and d slide right together without overtaking (neither relocates).
    let moves = vec![
        (
            0,
            Rect::from_min_size(pos2(0., 0.), vec2(50., 40.)),
            Rect::from_min_size(pos2(80., 0.), vec2(50., 40.)),
        ),
        (
            1,
            Rect::from_min_size(pos2(60., 0.), vec2(50., 40.)),
            Rect::from_min_size(pos2(0., 0.), vec2(50., 40.)),
        ),
        (
            2,
            Rect::from_min_size(pos2(0., 50.), vec2(50., 40.)),
            Rect::from_min_size(pos2(40., 50.), vec2(50., 40.)),
        ),
        (
            3,
            Rect::from_min_size(pos2(60., 50.), vec2(50., 40.)),
            Rect::from_min_size(pos2(100., 50.), vec2(50., 40.)),
        ),
    ];
    let reloc = super::path::relocations(&moves);
    assert!(reloc.contains(&0) && reloc.contains(&1));
    assert!(!reloc.contains(&2) && !reloc.contains(&3));
}

#[test]
fn relocations_catches_corner_anchored_ninety_degree_flips_while_keeping_grid_squeezes() {
    // Two adjacent corner-anchored cells flipping 90 degrees (Left/Right -> Top/Bottom):
    // both share an outer corner, so `still(x)` and `still(y)` would both pass without the
    // midpoint-overlap fold check.
    let flip = vec![
        (
            0,
            Rect::from_min_size(pos2(0., 0.), vec2(200., 200.)),
            Rect::from_min_size(pos2(0., 0.), vec2(400., 100.)),
        ),
        (
            1,
            Rect::from_min_size(pos2(200., 0.), vec2(200., 200.)),
            Rect::from_min_size(pos2(0., 100.), vec2(400., 100.)),
        ),
    ];
    let reloc = super::path::relocations(&flip);
    assert!(
        reloc.contains(&0) && reloc.contains(&1),
        "90-degree corner-anchored flip must relocate both cells: {reloc:?}"
    );

    // Pure 2x2 monotonic grid squeeze: all four cells keep their relative quadrants, so no
    // midpoints cross and none should relocate.
    let squeeze = vec![
        (
            0,
            Rect::from_min_size(pos2(0., 0.), vec2(200., 100.)),
            Rect::from_min_size(pos2(0., 0.), vec2(280., 140.)),
        ),
        (
            1,
            Rect::from_min_size(pos2(200., 0.), vec2(200., 100.)),
            Rect::from_min_size(pos2(280., 0.), vec2(120., 140.)),
        ),
        (
            2,
            Rect::from_min_size(pos2(0., 100.), vec2(200., 100.)),
            Rect::from_min_size(pos2(0., 140.), vec2(280., 60.)),
        ),
        (
            3,
            Rect::from_min_size(pos2(200., 100.), vec2(200., 100.)),
            Rect::from_min_size(pos2(280., 140.), vec2(120., 60.)),
        ),
    ];
    assert!(
        super::path::relocations(&squeeze).is_empty(),
        "monotonic 2x2 grid squeeze must glide smoothly without relocating"
    );
}

#[test]
fn post_resize_resquarify_uses_rigid_refit_crossfade_with_zero_folding() {
    let mut rig = Rig::new(false);
    let (index, sub, sibling, _) = hierarchy();
    let mut disk = Request::new(&index);
    let initial_size = vec2(400., 200.);
    let initial_bounds = Rect::from_min_size(Pos2::ZERO, initial_size);
    disk.size = initial_size;

    // Initial wide aspect ratio: left/right split.
    let wide = Arc::new(vec![
        block(sub, pos2(0., 0.), vec2(200., 200.), false),
        block(sibling, pos2(200., 0.), vec2(200., 200.), false),
    ]);
    for _ in 0..180 {
        let s = rig.frame_with_bounds(&index, &disk, initial_size, initial_bounds, &wide, true);
        if !s.animating {
            break;
        }
    }

    // Window resizes to tall aspect ratio: while debounced, blocks stretch affinely (same layout_size).
    let tall_size = vec2(200., 400.);
    let tall_bounds = Rect::from_min_size(Pos2::ZERO, tall_size);
    let stretched = Arc::new(vec![
        block(sub, pos2(0., 0.), vec2(100., 400.), false),
        block(sibling, pos2(100., 0.), vec2(100., 400.), false),
    ]);
    let stretch_sample =
        rig.frame_with_bounds(&index, &disk, initial_size, tall_bounds, &stretched, false);
    assert!(
        !stretch_sample.animating,
        "live resize frame stays 1:1 immediate"
    );
    assert_eq!(stretch_sample.rects[0], stretched[0].rect);
    assert_eq!(stretch_sample.rects[1], stretched[1].rect);

    // Debounce fires: worker publishes tall re-squarify where the strip flipped 90° to top/bottom.
    disk.size = tall_size;
    let resquarified = Arc::new(vec![
        block(sub, pos2(0., 0.), vec2(200., 200.), false),
        block(sibling, pos2(0., 200.), vec2(200., 200.), false),
    ]);
    let mut saw_refit_anim = false;
    let mut saw_ghosts = false;
    for _ in 0..180 {
        let s = rig.frame_with_bounds(&index, &disk, tall_size, tall_bounds, &resquarified, true);
        saw_refit_anim |= s.animating;
        saw_ghosts |= s.departing > 0;
        // Under rigid Plan::Refit, live rects stay pinned to their exact final layout on every
        // frame — never folding or overlapping across each other.
        assert_eq!(s.rects[0], resquarified[0].rect);
        assert_eq!(s.rects[1], resquarified[1].rect);
        assert!(
            !s.rects[0].intersect(s.rects[1]).is_positive(),
            "refit must never overlap cells: {:?} vs {:?}",
            s.rects[0],
            s.rects[1]
        );
        if !s.animating {
            break;
        }
    }
    assert!(saw_refit_anim && saw_ghosts, "refit must crossfade cleanly");
    let settled = rig.frame_with_bounds(&index, &disk, tall_size, tall_bounds, &resquarified, true);
    assert!(!settled.animating && settled.departing == 0);
}
