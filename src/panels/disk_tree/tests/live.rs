use super::{DiskHarness, Duration, Instant, VolumeId, build_disk_harness, theme};
use crate::{app::search::poll_disk_insights, unified::Origin};
use egui::Shape;
use std::fs;

fn frame(h: &mut DiskHarness, time: &mut f64) -> (Vec<String>, usize, Option<f32>) {
    poll_disk_insights(&h.ctx, &h.engine, &mut h.model);
    ui_kit::text::begin_capture(&h.ctx);
    *time += 1. / 60.;
    let output = h.step(*time, vec![]);
    let (marks, y) = inspect(h, &output);
    (ui_kit::text::take_captured(&h.ctx), marks, y)
}

fn inspect(h: &DiskHarness, output: &egui::FullOutput) -> (usize, Option<f32>) {
    let mut outlines = 0;
    let mut swatch = None;
    for item in &output.shapes {
        let Shape::Rect(rect) = &item.shape else {
            continue;
        };
        if rect.stroke.color == h.pal.highlight && (rect.stroke.width - 1.).abs() < f32::EPSILON {
            outlines += 1;
        }
        if rect.rect.size() == egui::Vec2::splat(theme::SWATCH) && swatch.is_none() {
            swatch = Some(rect.rect.top());
        }
    }
    (outlines, swatch)
}

fn assert_replay(h: &mut DiskHarness, time: &mut f64, top: f32) {
    let catalog = h.engine.catalog.clone();
    let _writer = catalog.write().unwrap();
    let read = crate::app::frame_read(&h.ctx, &catalog);
    assert!(read.is_none());
    *time += 1. / 60.;
    let (output, _) = h.render(*time, vec![], read.as_deref());
    assert_eq!(inspect(h, &output), (0, Some(top)));
}

fn change(path: &std::path::Path, iteration: usize) -> std::io::Result<()> {
    match iteration % 3 {
        2 => fs::remove_file(path),
        n => fs::write(path, vec![5; 4096 * (1 + n)]),
    }
}

#[test]
fn live_writes_keep_disk_rows_visible_and_search_independent_of_map() -> anyhow::Result<()> {
    let _registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let root = home.join("scope");
    fs::create_dir_all(root.join("a/b/deps"))?;
    fs::write(root.join("steady.keep"), vec![7; 256 * 1024])?;
    fs::write(root.join("second.bin"), vec![8; 128 * 1024])?;
    let (mut h, _) = build_disk_harness(&root, &home);
    h.model.filter.enabled.insert(VolumeId(1));
    h.model.filter.state.text = "steady".into();
    h.engine.panels(true, true, false)?;
    h.model.ticket = h.engine.query(h.model.filter.clone())?;
    let mut time = 0.;
    let mut frames = 0;
    let mut dirty = 0;
    let cadence = crossbeam_channel::tick(Duration::from_secs_f64(1. / 120.));
    for origin in [Origin::Volume, Origin::Folder, Origin::Results] {
        h.model.insights.origin = origin;
        let deadline = Instant::now() + Duration::from_secs(12);
        let top = loop {
            cadence.recv()?;
            let (words, marks, y) = frame(&mut h, &mut time);
            if let Some(top) = y
                && marks == 0
                && h.model.insights.results().is_some() == (origin == Origin::Results)
                && h.model.insights.extensions().is_some()
                && words.iter().any(|w| w == ".keep")
            {
                break top;
            }
            assert!(
                Instant::now() < deadline,
                "initial {origin:?} {marks} {y:?} {words:?}"
            );
        };
        assert_replay(&mut h, &mut time, top);
        let initial = h.engine.catalog.read().unwrap().publication;
        let transient = root.join("temp.dat");
        let mut writes = 0;
        if origin == Origin::Results {
            fs::write(root.join("steady.new"), vec![2; 65536])?;
        }
        loop {
            cadence.recv()?;
            if frames % 5 == 0 {
                change(&transient, writes)?;
                writes += 1;
            }
            let (words, marks, y) = frame(&mut h, &mut time);
            frames += 1;
            let c = h.engine.catalog.read().unwrap();
            dirty += usize::from(c.result_dirty);
            assert_eq!(marks, 0, "unexpected query outline at frame {frames}");
            assert_eq!(y, Some(top), "extension table jumped during {origin:?}");
            assert!(words.iter().any(|w| w == ".keep"), "{origin:?} {words:?}");
            assert!(
                words.iter().any(|w| w == "steady.keep"),
                "{origin:?} {words:?}"
            );
            assert!(
                words.iter().any(|w| w == "second.bin"),
                "non-match disappeared"
            );
            assert!(h.model.insights.extensions().is_some());
            assert_eq!(
                h.model.insights.results().is_some(),
                origin == Origin::Results
            );
            let updated = origin != Origin::Results
                || (h
                    .model
                    .insights
                    .results()
                    .is_some_and(|s| s.summary.entries() == 2)
                    && words.iter().any(|w| w == ".new"));
            if c.publication > initial && writes >= 3 && updated {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "no live publication for {origin:?}"
            );
        }
        if transient.exists() {
            fs::remove_file(transient)?;
        }
    }
    assert!(dirty > 0);
    h.model.filter.state.text = "no-match".into();
    h.model.ticket = h.engine.query(h.model.filter.clone())?;
    let (_, marks, _) = frame(&mut h, &mut time);
    assert_eq!(marks, 0, "previous query leaked into new search");
    assert!(
        h.model
            .insights
            .results()
            .is_none_or(|r| r.summary.entries() == 0)
    );
    eprintln!("live disk: {frames} frames, {dirty} pending, all three sources stable");
    h.engine.shutdown()
}
