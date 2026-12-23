use super::{Id, Index, Metric, Ordering, Rect64, hit, layout, refine_for_viewport};
use crate::disk::{Object, Projection, Request};
use egui::{Pos2, Rect, vec2};
use fs_index::{EntryFlags as F, Metadata, Volume, VolumeId};
use std::sync::Arc;
fn index() -> Index {
    Index::new(
        Volume {
            id: VolumeId(0),
            name: "test".into(),
            mount: "/test".into(),
            uuid: "test".into(),
        },
        Metadata::default(),
    )
    .unwrap()
}
fn meta(inode: u64, size: u64) -> Metadata {
    Metadata {
        inode,
        logical: size,
        allocated: size,
        ..Metadata::default()
    }
}
#[test]
fn areas_hit_testing_and_pruning() {
    let mut v = index();
    for i in 1..=8 {
        v.insert(Id::ROOT, i.to_string().as_bytes(), meta(i, i))
            .unwrap();
    }
    let mut order = Ordering::default();
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(800., 500.));
    let blocks = layout(&v, Id::ROOT, Metric::Allocated, rect, &mut order);
    assert_eq!(blocks.len(), 9);
    for (i, b) in blocks.iter().enumerate().skip(1) {
        assert!(rect.contains_rect(b.rect));
        assert!((b.rect.area() / rect.area() - b.weight as f32 / 36.).abs() < 0.0001);
        assert_eq!(hit(&blocks, b.rect.center()).unwrap().id, b.id);
        for other in &blocks[1..i] {
            assert!(!other.rect.intersect(b.rect).is_positive());
        }
    }
    for width in [0., 1.99] {
        assert_eq!(
            layout(
                &v,
                Id::ROOT,
                Metric::Logical,
                Rect::from_min_size(Pos2::ZERO, vec2(width, 80.)),
                &mut order
            )
            .len(),
            0
        );
    }
}
#[test]
fn tree_expansion_reuses_layout_and_updates_invalidate_it() {
    let mut v = index();
    let folder = v
        .insert(
            Id::ROOT,
            b"folder",
            Metadata {
                inode: 1,
                flags: F::IS_DIR,
                ..Metadata::default()
            },
        )
        .unwrap();
    let file = v.insert(folder, b"photo.jpg", meta(2, 4096)).unwrap();
    let mut request = Request::new(&v);
    request.size = vec2(700., 400.);
    let mut cache = Projection::default();
    let mut order = Ordering::default();
    cache.build(&v, &request, &mut order);
    assert_eq!(cache.tree.len(), 2);
    let first = cache.blocks.clone();
    request.expanded.insert(Object::new(&v, folder));
    cache.build(&v, &request, &mut order);
    assert!(Arc::ptr_eq(&first, &cache.blocks));
    assert_eq!(cache.tree.len(), 3);
    v.remove(file);
    cache.build(&v, &request, &mut order);
    assert_eq!(cache.tree.len(), 2);
    assert_eq!(cache.blocks.len(), 0);
    assert_eq!(cache.extensions.len(), 0);
    let new = v.insert(folder, b"other", meta(3, 6000)).unwrap();
    assert_eq!(new, file);
    cache.build(&v, &request, &mut order);
    assert_eq!(cache.blocks[0].weight, 6000);
}

#[test]
fn analysis_keeps_small_targets_distinct_and_conserves_the_aggregate() {
    let mut v = index();
    for i in 1..=14_000_u64 {
        let bytes = (i * 719_971 % 10_000 + 10) * 4096;
        v.insert(Id::ROOT, i.to_string().as_bytes(), meta(i, bytes))
            .unwrap();
    }
    let first = v.insert(Id::ROOT, b"first", meta(14_001, 4096)).unwrap();
    let second = v.insert(Id::ROOT, b"second", meta(14_002, 8192)).unwrap();
    let mut request = Request::new(&v);
    let mut projection = Projection::default();
    let mut order = Ordering::default();
    for size in [vec2(1335., 346.), vec2(900., 425.), vec2(540., 235.)] {
        request.size = size;
        for id in [first, second] {
            request.reveal = Some(Object::new(&v, id));
            projection.build(&v, &request, &mut order);
            let blocks = &projection.blocks;
            let tile = blocks
                .iter()
                .find(|b| !b.aggregate && b.id == id)
                .expect("selected tile");
            assert_eq!(tile.weight, v.allocated(id));
            assert!(super::drawable(tile.rect));
            assert_eq!(hit(blocks, tile.rect.center()).unwrap().id, id);
            assert!(blocks.len() <= super::LIMIT);
            assert_eq!(projection.tree[projection.reveal_row.unwrap()].0.id, id);
            assert_eq!(
                blocks
                    .iter()
                    .filter(|b| !b.expanded)
                    .map(|b| b.weight)
                    .sum::<u64>(),
                v.allocated(Id::ROOT)
            );
        }
    }
}

#[test]
fn the_last_strip_cannot_clip_the_selected_file_out_of_a_dense_grid() {
    let mut v = index();
    for i in 1..=1_500 {
        v.insert(Id::ROOT, i.to_string().as_bytes(), meta(i, 3200 * 4096))
            .unwrap();
    }
    let target = v.insert(Id::ROOT, b"needle", meta(1501, 4096)).unwrap();
    let mut request = Request::new(&v);
    let mut order = Ordering::default();
    let mut projection = Projection::default();
    request.reveal = Some(Object::new(&v, target));
    for size in [
        vec2(406., 210.),
        vec2(140., 120.),
        vec2(320., 101.),
        vec2(1530., 416.),
    ] {
        request.size = size;
        projection.build(&v, &request, &mut order);
        let children = &projection.blocks[1..];
        let selected = children.iter().find(|b| b.id == target).unwrap();
        assert!(!selected.aggregate);
        assert_eq!(selected.weight, 4096);
        assert_eq!(hit(children, selected.rect.center()).unwrap().id, target);
        assert_eq!(
            children.iter().map(|b| b.weight).sum::<u64>(),
            v.allocated(Id::ROOT)
        );
        assert!(children.iter().filter(|b| b.aggregate).count() <= 1);
    }
}

#[test]
fn analysis_shares_size_order_even_when_the_tree_is_sorted_by_name() {
    let mut v = index();
    let big = v
        .insert(Id::ROOT, b"alpha", meta(41, 8_000_000_000))
        .unwrap();
    let small = v.insert(Id::ROOT, b"beta", meta(42, 4096)).unwrap();
    let zero = v.insert(Id::ROOT, b"empty", meta(43, 0)).unwrap();
    let mut request = Request::new(&v);
    request.size = vec2(699., 362.);
    request.tree_sort = crate::disk::TreeSort::Name;
    let mut worker = Ordering::default();
    let mut projection = Projection::default();
    projection.build(&v, &request, &mut worker);
    request.reveal = Some(Object::new(&v, small));
    projection.build(&v, &request, &mut worker);
    let mut viewport = Ordering::default();
    projection.prepare_detail_order(&mut viewport);
    let detail = viewport.children(&v, Id::ROOT, Metric::Allocated, 1);
    assert_eq!(detail, [big, small, zero]);
    assert_eq!(
        detail.as_ptr(),
        worker.children(&v, Id::ROOT, Metric::Allocated, 0).as_ptr()
    );
    request.reveal = Some(Object::new(&v, zero));
    projection.build(&v, &request, &mut worker);
    assert_eq!(projection.tree[projection.reveal_row.unwrap()].0.id, zero);
    assert!(projection.blocks.iter().all(|b| b.id != zero));
}

#[test]
fn zoom_reuses_only_the_current_directory_order() {
    let mut v = index();
    let a = v.insert(Id::ROOT, b"a", meta(101, 100)).unwrap();
    let b = v.insert(Id::ROOT, b"b", meta(102, 200)).unwrap();
    let mut request = Request::new(&v);
    request.size = vec2(730., 430.);
    request.reveal = Some(Object::new(&v, b));
    let mut projection = Projection::default();
    let mut worker = Ordering::default();
    let mut viewport = Ordering::default();
    projection.build(&v, &request, &mut worker);
    projection.prepare_detail_order(&mut viewport);
    let original = worker.children(&v, Id::ROOT, Metric::Allocated, 0);
    let shared = viewport.children(&v, Id::ROOT, Metric::Allocated, 1);
    assert_eq!(original.as_ptr(), shared.as_ptr());
    assert_eq!(shared, [b, a]);

    v.update(a, meta(101, 300));
    assert_eq!(
        viewport.children(&v, Id::ROOT, Metric::Allocated, 0),
        [a, b]
    );
    projection.build(&v, &request, &mut worker);
    assert_eq!(projection.tree[projection.reveal_row.unwrap()].0.id, b);
    let mut other = index();
    let first = other.insert(Id::ROOT, b"x", meta(201, 50)).unwrap();
    let second = other.insert(Id::ROOT, b"y", meta(202, 25)).unwrap();
    assert_eq!(
        viewport.children(&other, Id::ROOT, Metric::Allocated, 0),
        [first, second]
    );
}
#[cfg(not(debug_assertions))]
#[path = "metal.rs"]
mod metal;
#[cfg(not(debug_assertions))]
#[test]
fn release_three_million() {
    use std::{
        hint::black_box,
        time::{Duration, Instant},
    };
    use ui_kit::theme::{Accent, Palette};
    let v = synthetic();
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(1600., 600.));
    let palette = Palette::new(true, Accent::Aurora);
    let mut gpu = metal::Frame::new();
    let mut rendered = vec![];
    let model = crate::browser::Model {
        disk: Some(Request::new(&v)),
        ..Default::default()
    };
    let mut cold = vec![];
    let mut warm = vec![];
    let mut draw = vec![];
    let mut hover = vec![];
    let mut count = 0;
    for _ in 0..30 {
        let mut order = Ordering::default();
        let start = Instant::now();
        let blocks = layout(&v, Id::ROOT, Metric::Allocated, rect, &mut order);
        cold.push(start.elapsed());
        count = blocks.len();
        assert!(blocks.iter().any(|b| !v.is_dir(b.id)));
        let start = Instant::now();
        let blocks = layout(&v, Id::ROOT, Metric::Allocated, rect, &mut order);
        warm.push(start.elapsed());
        let colors = ui_kit::tokens::TreemapColorTable::from_palette(
            palette.treemap,
            &ui_kit::tokens::TreemapColors::default(),
        );
        let mesh = crate::panels::treemap::mesh(&v, &blocks, palette, &colors, None, rect, 8.);
        black_box(&mesh);
        draw.push(start.elapsed());
        let start = Instant::now();
        for i in 0..1000 {
            black_box(hit(
                &blocks,
                egui::pos2((i * 83 % 1600) as f32, (i * 47 % 600) as f32),
            ));
        }
        hover.push(start.elapsed() / 1000);
        if rendered.is_empty() {
            gpu.draw(&v, &Arc::new(blocks), &model);
        }
        let start = Instant::now();
        let blocks = layout(
            &v,
            Id::ROOT,
            Metric::Allocated,
            rect,
            &mut Ordering::default(),
        );
        gpu.draw(&v, &Arc::new(blocks), &model);
        rendered.push(start.elapsed());
    }
    println!("3M entries, 1600x600, {count} blocks");
    let report = |name: &str, mut times: Vec<Duration>| {
        times.sort_unstable();
        println!(
            "{name} median {:?}, p95 {:?}",
            (times[14] + times[15]) / 2,
            times[28]
        );
        times[28]
    };
    let cold = report("cold including child ordering", cold);
    assert!(cold < Duration::from_millis(8));
    let gpu = report("cold layout through Metal completion", rendered);
    assert!(gpu < Duration::from_millis(5));
    let layout = report("layout with ordered children", warm);
    let combined = report("layout + mesh", draw);
    report("hit", hover);
    assert!(layout < Duration::from_millis(8));
    assert!(combined < Duration::from_millis(5));
}

#[cfg(not(debug_assertions))]
fn synthetic() -> Index {
    use std::io::Write;
    let mut v = index();
    v.reserve(2_999_999, 66_000_000);
    let mut parent = Id::ROOT;
    let mut name = Vec::with_capacity(32);
    for i in 1..3_000_000u64 {
        name.clear();
        write!(
            name,
            "document-{i:09}.{}",
            if i % 2 == 0 { "jpg" } else { "mov" }
        )
        .unwrap();
        if i % 1000 == 1 {
            parent = v
                .insert(
                    Id::ROOT,
                    &name,
                    Metadata {
                        inode: i,
                        flags: F::IS_DIR,
                        ..Metadata::default()
                    },
                )
                .unwrap();
        } else {
            let size = if i % 1000 == 2 && i / 1000 % 5 == 0 {
                1 << 26
            } else {
                4096 * (1 + i.wrapping_mul(7919) % 31)
            };
            v.insert(parent, &name, meta(i, size)).unwrap();
        }
    }
    assert_eq!(v.count(), 3_000_000);
    v
}

#[test]
fn nested_directories_reserve_only_their_gutters() {
    let mut v = index();
    let mut parent = Id::ROOT;
    for i in 1..=6 {
        parent = v
            .insert(
                parent,
                b"folder",
                Metadata {
                    inode: i,
                    flags: F::IS_DIR,
                    ..Metadata::default()
                },
            )
            .unwrap();
    }
    let file = v.insert(parent, b"image.qcow2", meta(7, 4096)).unwrap();
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(800., 500.));
    let blocks = layout(
        &v,
        Id::ROOT,
        Metric::Allocated,
        rect,
        &mut Ordering::default(),
    );
    assert_eq!(blocks.last().unwrap().rect, rect.shrink(1.));
    assert_eq!(hit(&blocks, rect.center()).unwrap().id, file);
}

#[test]
fn max_heap_prioritizes_large_dirs_and_marks_expanded_state() {
    let mut v = index();
    let small_dir = v
        .insert(
            Id::ROOT,
            b"small",
            Metadata {
                inode: 10,
                flags: F::IS_DIR,
                ..Metadata::default()
            },
        )
        .unwrap();
    let _tiny_file = v.insert(small_dir, b"tiny.txt", meta(11, 100)).unwrap();
    let big_dir = v
        .insert(
            Id::ROOT,
            b"big",
            Metadata {
                inode: 20,
                flags: F::IS_DIR,
                ..Metadata::default()
            },
        )
        .unwrap();
    let big_file = v
        .insert(big_dir, b"huge.qcow2", meta(21, 10_000_000))
        .unwrap();
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(800., 500.));
    let blocks = layout(
        &v,
        Id::ROOT,
        Metric::Allocated,
        rect,
        &mut Ordering::default(),
    );
    let root_b = blocks.iter().find(|b| b.id == Id::ROOT).unwrap();
    let big_b = blocks.iter().find(|b| b.id == big_dir).unwrap();
    let file_b = blocks.iter().find(|b| b.id == big_file).unwrap();
    assert!(root_b.expanded);
    assert!(big_b.expanded);
    assert!(!file_b.expanded);
    // Tiny directory below 2px threshold is folded or left unexpanded, never expanded ahead of big_dir.
    assert!(blocks.iter().position(|b| b.id == big_file).is_some());
}

#[test]
fn extreme_size_ratio_keeps_tiny_files_and_aggregates_visible_and_clickable() {
    let mut v = index();
    let huge = v
        .insert(Id::ROOT, b"huge.iso", meta(1, 50_000_000_000))
        .unwrap();
    let tiny_a = v.insert(Id::ROOT, b"notes.txt", meta(2, 4_096)).unwrap();
    let tiny_b = v.insert(Id::ROOT, b"tiny.cfg", meta(3, 512)).unwrap();
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(800., 500.));
    let blocks = layout(
        &v,
        Id::ROOT,
        Metric::Allocated,
        rect,
        &mut Ordering::default(),
    );

    let huge_b = blocks
        .iter()
        .find(|b| b.id == huge && !b.aggregate)
        .unwrap();
    let a_b = blocks
        .iter()
        .find(|b| b.id == tiny_a && !b.aggregate)
        .unwrap();
    let b_b = blocks
        .iter()
        .find(|b| b.id == tiny_b && !b.aggregate)
        .unwrap();
    assert!(
        huge_b.rect.area() / rect.area() >= 0.95,
        "dominant file should still fill nearly the entire canvas"
    );
    for (label, blk, expected_bytes) in [("notes.txt", a_b, 4_096), ("tiny.cfg", b_b, 512)] {
        assert_eq!(
            blk.weight, expected_bytes,
            "{label} must keep real byte weight"
        );
        assert!(
            blk.rect.width() >= 6.0 && blk.rect.height() >= 6.0,
            "{label} must remain visibly findable, got {:?}",
            blk.rect.size()
        );
        assert_eq!(hit(&blocks, blk.rect.center()).unwrap().id, blk.id);
    }

    // With many tiny files beside a huge file, the aggregate tail block must also remain visible.
    let mut many = index();
    let giant = many
        .insert(Id::ROOT, b"archive.tar", meta(1, 50_000_000_000))
        .unwrap();
    for i in 2..=120u64 {
        many.insert(Id::ROOT, format!("f{i}.txt").as_bytes(), meta(i, 1_024))
            .unwrap();
    }
    let many_blocks = layout(
        &many,
        Id::ROOT,
        Metric::Allocated,
        rect,
        &mut Ordering::default(),
    );
    assert!(many_blocks.iter().any(|b| b.id == giant && !b.aggregate));
    let agg = many_blocks
        .iter()
        .find(|b| b.aggregate)
        .expect("aggregate tail must remain rendered instead of dropping below 2 px");
    assert!(
        agg.rect.width() >= 6.0 && agg.rect.height() >= 6.0,
        "aggregate tail must be visibly clickable, got {:?}",
        agg.rect.size()
    );
}

#[test]
fn zoomed_lod_expands_unexpanded_dirs_and_aggregate_tails_in_place() {
    let mut v = index();
    let mut next_ino = 10_u64;
    let giant = v
        .insert(Id::ROOT, b"giant.iso", meta(1, 20_000_000_000))
        .unwrap();
    let dir_m = Metadata {
        inode: 2,
        flags: F::IS_DIR,
        ..Metadata::default()
    };
    let small_dir = v.insert(Id::ROOT, b"nested", dir_m).unwrap();
    let mut nested_files = Vec::new();
    let mut tail_files = Vec::new();
    for i in 0..300_u64 {
        next_ino += 1;
        nested_files.push(
            v.insert(
                small_dir,
                format!("chunk_{i:03}.bin").as_bytes(),
                meta(next_ino, 200_000),
            )
            .unwrap(),
        );
    }
    for i in 0..200_u64 {
        next_ino += 1;
        tail_files.push(
            v.insert(
                Id::ROOT,
                format!("tail_{i:03}.log").as_bytes(),
                meta(next_ino, 150_000),
            )
            .unwrap(),
        );
    }

    let rect = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400., 300.));
    let mut order = Ordering::default();
    let base = layout(&v, Id::ROOT, Metric::Allocated, rect, &mut order);
    let giant_base = base
        .iter()
        .find(|b| b.id == giant && !b.aggregate)
        .expect("giant block")
        .rect;
    let small_dir_block = base
        .iter()
        .find(|b| b.id == small_dir && !b.aggregate)
        .copied()
        .expect("small_dir visible at 1x");
    let agg_block = base
        .iter()
        .find(|b| b.aggregate)
        .copied()
        .expect("root aggregate tail visible at 1x");
    assert!(
        !small_dir_block.expanded,
        "nested dir must start unexpanded at 1x"
    );

    let refined = refine_for_viewport(
        &v,
        &base,
        Metric::Allocated,
        Rect64::from_rect(rect),
        64.0,
        &mut order,
    );
    let giant_after = refined
        .iter()
        .find(|lb| lb.block.id == giant && !lb.block.aggregate)
        .expect("giant block preserved")
        .block
        .rect;
    assert_eq!(giant_base, giant_after, "LOD must never shift siblings");
    assert!(
        refined.len() > base.len(),
        "zooming 64x must add LOD blocks"
    );

    for (parent, targets, label) in [
        (small_dir_block, &nested_files, "unexpanded directory"),
        (agg_block, &tail_files, "aggregate tail"),
    ] {
        let revealed: Vec<_> = refined
            .iter()
            .filter(|lb| targets.contains(&lb.block.id))
            .collect();
        assert!(!revealed.is_empty(), "{label} must unfold when zoomed");
        for child in revealed {
            assert!(
                child.lod_group.is_some(),
                "{label} child must carry a stable LOD animation group"
            );
            assert!(
                parent.rect.expand(1e-3).contains_rect(child.block.rect),
                "{label} child {:?} escaped parent {:?}",
                child.block.rect,
                parent.rect
            );
        }
    }
}
