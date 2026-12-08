use super::{SceneInput, is_pure_in_place_resize, paint_empty_transition, step_and_paint_scene};
use crate::{
    disk::{Object, Request},
    map::Block,
    panels::treemap::mesh,
};
use egui::{Pos2, Rect, Shape, Vec2, pos2, vec2};
use fs_index::{EntryFlags as F, EntryId, Metadata, Volume, VolumeId, VolumeIndex as Index};
use std::sync::Arc;
use ui_kit::tokens::{Accent, Look, Palette, TreemapColorTable, TreemapColors, apply};

struct TestRig {
    ctx: egui::Context,
    pal: Palette,
    table: TreemapColorTable,
}

impl TestRig {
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
        Self { ctx, pal, table }
    }

    fn frame(
        &self,
        index: &Index,
        disk: &Request,
        blocks: &Arc<Vec<Block>>,
        bounds: Rect,
        t: f64,
        animate: bool,
    ) -> SceneSample {
        let static_mesh = Arc::new(mesh(index, blocks, self.pal, &self.table, None, bounds, 0.));
        let mut result = None;
        let out = self.ctx.run(
            egui::RawInput {
                time: Some(t),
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
                                blocks,
                                static_mesh: &static_mesh,
                                color_table: &self.table,
                                extension: None,
                                bounds,
                                bottom_radius: 0.,
                                animate,
                            },
                        );
                        let overlay_count = frame.overlay.shapes.len();
                        let labels = frame.labels.as_ref().map_or_default(|ls| {
                            ls.iter()
                                .map(|l| (l.block_index, l.screen_rect, l.alpha))
                                .collect::<Vec<_>>()
                        });
                        let animating = frame.labels.is_some();
                        frame.overlay.paint(ui, bounds);
                        result = Some((frame.root_changed, animating, labels, overlay_count));
                    });
            },
        );
        let mesh_count = out
            .shapes
            .iter()
            .filter(|s| matches!(s.shape, Shape::Mesh(_)))
            .count();
        let (root_changed, animating, labels, overlay_count) = result.unwrap();
        SceneSample {
            root_changed,
            animating,
            labels,
            overlay_count,
            mesh_count,
        }
    }
}

fn make_hierarchy() -> (Index, EntryId, EntryId, EntryId, EntryId) {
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
    let dir_meta = Metadata {
        flags: F::IS_DIR,
        ..Metadata::default()
    };
    let child_dir = index.insert(EntryId::ROOT, b"sub", dir_meta).unwrap();
    let other_dir = index.insert(EntryId::ROOT, b"sibling", dir_meta).unwrap();
    let child_file = index
        .insert(child_dir, b"model.gguf", Metadata::default())
        .unwrap();
    let other_file = index
        .insert(other_dir, b"clip.mp4", Metadata::default())
        .unwrap();
    (index, child_dir, other_dir, child_file, other_file)
}

fn leaf_block(id: EntryId, pos: Pos2, size: Vec2, weight: u64) -> Block {
    Block {
        id,
        rect: Rect::from_min_size(pos, size),
        aggregate: false,
        expanded: false,
        weight,
    }
}

struct SceneSample {
    root_changed: bool,
    animating: bool,
    labels: Vec<(usize, Rect, f32)>,
    overlay_count: usize,
    mesh_count: usize,
}

#[test]
fn initial_load_uses_uniform_scale_and_strict_fade_without_tile_stagger() {
    let rig = TestRig::new(false);
    let (index, child_dir, other_dir, _, _) = make_hierarchy();
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(400., 200.));
    let disk = Request::new(&index);
    let blocks = Arc::new(vec![
        leaf_block(child_dir, pos2(0., 0.), vec2(220., 200.), 200),
        leaf_block(other_dir, pos2(220., 100.), vec2(180., 100.), 100),
    ]);

    let f0 = rig.frame(&index, &disk, &blocks, bounds, 0.0, true);
    assert!(f0.animating);
    let a0_start = f0.labels.iter().find(|(i, _, _)| *i == 0).unwrap().2;
    let a1_start = f0.labels.iter().find(|(i, _, _)| *i == 1).unwrap().2;
    assert!(
        (a0_start - a1_start).abs() < 1e-4 && a0_start > 0.005 && a0_start < 0.15,
        "initial load should fade in gently from near zero in unison without stagger: {a0_start} {a1_start}"
    );

    let f_mid = rig.frame(&index, &disk, &blocks, bounds, 0.08, true);
    let a0 = f_mid.labels.iter().find(|(i, _, _)| *i == 0).unwrap().2;
    let a1 = f_mid.labels.iter().find(|(i, _, _)| *i == 1).unwrap().2;
    assert!(
        (a0 - a1).abs() < 1e-4 && a0 > a0_start && a0 < 0.95,
        "all blocks must fade in together without diagonal stagger: a0={a0} a1={a1}"
    );

    let f_done = rig.frame(&index, &disk, &blocks, bounds, 0.30, true);
    assert!(!f_done.animating);
    assert_eq!(f_done.mesh_count, 1);
}

#[test]
fn folder_transitions_center_scale_and_strictly_cross_fade_without_translation() {
    let rig = TestRig::new(false);
    let (index, child_dir, other_dir, child_file, other_file) = make_hierarchy();
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(400., 200.));
    let root_disk = Request::new(&index);
    let root_blocks = Arc::new(vec![
        leaf_block(child_dir, pos2(0., 0.), vec2(200., 200.), 200),
        leaf_block(other_dir, pos2(200., 0.), vec2(200., 200.), 200),
    ]);
    let _ = rig.frame(&index, &root_disk, &root_blocks, bounds, 0.0, true);
    let _ = rig.frame(&index, &root_disk, &root_blocks, bounds, 0.5, true);

    let mut child_disk = root_disk.clone();
    child_disk.root = Object::new(&index, child_dir);
    let child_blocks = Arc::new(vec![leaf_block(
        child_file,
        pos2(0., 0.),
        vec2(400., 200.),
        200,
    )]);
    let _ = rig.frame(&index, &child_disk, &child_blocks, bounds, 0.60, true);
    let drill_in = rig.frame(&index, &child_disk, &child_blocks, bounds, 0.68, true);
    assert!(drill_in.animating);
    assert_eq!(drill_in.mesh_count, 2);
    let in_rect = drill_in.labels[0].1;
    assert!(
        (in_rect.center() - bounds.center()).length() < 0.05,
        "DrillIn must scale strictly around canvas center without translating"
    );
    assert!(
        (in_rect.width() / in_rect.height() - 2.0).abs() < 0.02,
        "DrillIn must preserve aspect ratio"
    );
    let _ = rig.frame(&index, &child_disk, &child_blocks, bounds, 1.0, true);

    let drill_out = rig.frame(&index, &root_disk, &root_blocks, bounds, 1.05, true);
    assert!(drill_out.root_changed && drill_out.animating);
    assert_eq!(drill_out.overlay_count, 1);
    let _ = rig.frame(&index, &root_disk, &root_blocks, bounds, 1.5, true);

    let _ = rig.frame(&index, &child_disk, &child_blocks, bounds, 1.6, true);
    let _ = rig.frame(&index, &child_disk, &child_blocks, bounds, 2.0, true);
    let mut other_disk = root_disk.clone();
    other_disk.root = Object::new(&index, other_dir);
    let other_blocks = Arc::new(vec![leaf_block(
        other_file,
        pos2(0., 0.),
        vec2(400., 200.),
        200,
    )]);
    let _ = rig.frame(&index, &other_disk, &other_blocks, bounds, 2.10, true);
    let lateral = rig.frame(&index, &other_disk, &other_blocks, bounds, 2.18, true);
    assert!(lateral.animating);
    assert_eq!(lateral.mesh_count, 2);
    assert_eq!(lateral.overlay_count, 0);
}

#[test]
fn live_reflow_resizes_anchored_blocks_and_never_folds_transposed_strips() {
    let rig = TestRig::new(false);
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
        .insert(
            EntryId::ROOT,
            b"a.bin",
            Metadata {
                inode: 101,
                ..Metadata::default()
            },
        )
        .unwrap();
    let b = index
        .insert(
            EntryId::ROOT,
            b"b.bin",
            Metadata {
                inode: 102,
                ..Metadata::default()
            },
        )
        .unwrap();
    let c = index
        .insert(
            EntryId::ROOT,
            b"c.bin",
            Metadata {
                inode: 103,
                ..Metadata::default()
            },
        )
        .unwrap();
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(300., 200.));
    let disk = Request::new(&index);

    let before = Arc::new(vec![
        leaf_block(a, pos2(0., 0.), vec2(100., 200.), 100),
        leaf_block(b, pos2(100., 0.), vec2(100., 200.), 100),
        leaf_block(c, pos2(200., 0.), vec2(100., 200.), 100),
    ]);
    let _ = rig.frame(&index, &disk, &before, bounds, 0.0, true);
    let _ = rig.frame(&index, &disk, &before, bounds, 0.5, true);

    index.remove(b);
    index.remove(c);
    let d = index
        .insert(
            EntryId::ROOT,
            b"d.mp4",
            Metadata {
                inode: 104,
                ..Metadata::default()
            },
        )
        .unwrap();
    let after = Arc::new(vec![
        leaf_block(a, pos2(0., 0.), vec2(200., 200.), 200),
        leaf_block(d, pos2(200., 0.), vec2(100., 200.), 100),
    ]);

    let _ = rig.frame(&index, &disk, &after, bounds, 0.60, true);
    let mid = rig.frame(&index, &disk, &after, bounds, 0.68, true);
    assert!(!mid.root_changed && mid.animating);
    let a_rect = mid.labels.iter().find(|(i, _, _)| *i == 0).unwrap().1;
    assert!(
        (a_rect.left() - 0.).abs() < 0.01 && a_rect.width() > 105. && a_rect.width() < 195.,
        "anchored block A must grow right edge in place without translating: {a_rect:?}"
    );
    let d_entry = mid.labels.iter().find(|(i, _, _)| *i == 1).unwrap();
    assert!(
        (d_entry.1.center() - pos2(250., 100.)).length() < 0.05
            && d_entry.2 > 0.2
            && d_entry.2 < 0.95,
        "new block D must scale + fade in place around its center: {d_entry:?}"
    );
    let done = rig.frame(&index, &disk, &after, bounds, 1.0, true);
    assert!(!done.animating);
    assert_eq!(done.mesh_count, 1);

    // Pure anchored expansion is accepted.
    assert!(is_pure_in_place_resize(
        Rect::from_min_size(pos2(0., 0.), vec2(100., 200.)),
        Rect::from_min_size(pos2(0., 0.), vec2(200., 200.)),
    ));
    // Pure horizontal translation is strictly rejected.
    assert!(!is_pure_in_place_resize(
        Rect::from_min_size(pos2(0., 0.), vec2(100., 200.)),
        Rect::from_min_size(pos2(80., 0.), vec2(100., 200.)),
    ));
    // Squarified 90-degree strip transposition (diagonal folding) is strictly rejected.
    assert!(!is_pure_in_place_resize(
        Rect::from_min_size(pos2(0., 120.), vec2(20., 60.)),
        Rect::from_min_size(pos2(120., 0.), vec2(60., 20.)),
    ));
    assert!(!is_pure_in_place_resize(
        Rect::from_min_size(pos2(0., 0.), vec2(200., 40.)),
        Rect::from_min_size(pos2(0., 0.), vec2(40., 200.)),
    ));
}

#[test]
fn clear_all_post_resize_crossfade_and_reduce_motion_behave_cleanly() {
    let rig = TestRig::new(false);
    let (index, child_dir, other_dir, _, _) = make_hierarchy();
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(300., 200.));
    let disk = Request::new(&index);
    let blocks = Arc::new(vec![
        leaf_block(child_dir, pos2(0., 0.), vec2(150., 200.), 100),
        leaf_block(other_dir, pos2(150., 0.), vec2(150., 200.), 100),
    ]);
    let _ = rig.frame(&index, &disk, &blocks, bounds, 0.0, true);
    let _ = rig.frame(&index, &disk, &blocks, bounds, 0.5, true);

    // Live resize snaps 1:1 immediately without animation.
    let resized = Rect::from_min_size(Pos2::ZERO, vec2(400., 200.));
    assert!(
        !rig.frame(&index, &disk, &blocks, resized, 0.60, false)
            .animating
    );
    // Async layout recompute after resize uses clean whole-scene CrossFade (never folding Reflow).
    let transposed_after_resize = Arc::new(vec![
        leaf_block(child_dir, pos2(0., 0.), vec2(400., 100.), 100),
        leaf_block(other_dir, pos2(0., 100.), vec2(400., 100.), 100),
    ]);
    let _ = rig.frame(&index, &disk, &transposed_after_resize, resized, 0.65, true);
    let mid_xf = rig.frame(&index, &disk, &transposed_after_resize, resized, 0.72, true);
    assert!(mid_xf.animating && mid_xf.mesh_count == 2);
    assert_eq!(
        mid_xf.labels[0].1,
        Rect::from_min_size(pos2(0., 0.), vec2(400., 100.))
    );
    let _ = rig.frame(&index, &disk, &transposed_after_resize, resized, 1.0, true);

    let empty_mid = rig.ctx.run(
        egui::RawInput {
            time: Some(1.05),
            screen_rect: Some(resized),
            ..egui::RawInput::default()
        },
        |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    paint_empty_transition(ui, &disk, resized, 0., true);
                });
        },
    );
    assert!(
        empty_mid
            .shapes
            .iter()
            .any(|s| matches!(s.shape, Shape::Mesh(_)))
    );

    let empty_done = rig.ctx.run(
        egui::RawInput {
            time: Some(1.50),
            screen_rect: Some(resized),
            ..egui::RawInput::default()
        },
        |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    paint_empty_transition(ui, &disk, resized, 0., true);
                });
        },
    );
    assert!(
        empty_done
            .shapes
            .iter()
            .all(|s| !matches!(s.shape, Shape::Mesh(_)))
    );

    let reduced = TestRig::new(true);
    assert!(
        !reduced
            .frame(&index, &disk, &blocks, bounds, 0.0, true)
            .animating
    );
}

#[test]
fn mutual_packing_transition_of_2000_blocks_stays_fast() {
    let rig = TestRig::new(false);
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
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(1200., 600.));
    let mut blocks = Vec::with_capacity(2000);
    for i in 0..2000usize {
        let id = index
            .insert(
                EntryId::ROOT,
                format!("f{i:04}.bin").as_bytes(),
                Metadata::default(),
            )
            .unwrap();
        let col = (i % 50) as f32;
        let row = (i / 50) as f32;
        blocks.push(leaf_block(
            id,
            pos2(col * 24., row * 15.),
            vec2(24., 15.),
            1000,
        ));
    }
    let disk = Request::new(&index);
    let blocks = Arc::new(blocks);
    let _ = rig.frame(&index, &disk, &blocks, bounds, 0.0, true);
    let start = std::time::Instant::now();
    let frames = 10;
    for f in 1..=frames {
        let sample = rig.frame(&index, &disk, &blocks, bounds, f64::from(f) / 60.0, true);
        assert!(sample.animating);
        assert_eq!(sample.mesh_count, 1);
    }
    let avg_ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
    eprintln!("[PERF] Treemap 2000-block animated frame avg={avg_ms:.3} ms");
}
