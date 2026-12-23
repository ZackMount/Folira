use super::{Duration, Engine, Filter, Id, Instant, Result, Task, VolumeId, fs, until};
use fs_index::{VolumeIndex, sort::SortColumn};
use std::{sync::atomic::Ordering::Relaxed, thread};

#[test]
fn repair_allows_readers_and_checkpoints_after_merge() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let root = home.join("scope");
    fs::create_dir(&root)?;
    for i in 0..4095 {
        fs::write(root.join(i.to_string()), [])?;
    }
    let id = VolumeId(1);
    let registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
    let mut engine = Engine::new(&egui::Context::default(), &home, vec![root.clone()])?;
    engine.load(id, fs_macos::volumes::inspect(&root)?, false)?;
    until(&engine, |c| {
        c.volumes
            .get(&id)
            .is_some_and(|v| v.coordinator.state == fs_macos::coordinator::State::Live)
    })?;
    // HistoryDone can precede delayed creation events from fixture setup. Observe
    // a fresh journal edit before holding the reader across repair dispatch.
    fs::write(root.join("ready"), b"ready")?;
    until(&engine, |c| {
        c.index(id).is_some_and(|v| {
            v.child(Id::ROOT, b"ready")
                .is_some_and(|entry| v.logical(entry) == 5)
        })
    })?;
    drop(registration);
    let metrics = &engine.metrics;
    let before = metrics.checkpoints.load(Relaxed);
    // Dispatch and traversal can start even with an outstanding catalog reader.
    let (queued, acknowledgement) = crossbeam_channel::bounded(1);
    engine.send(Task::Gap(id, queued))?;
    acknowledgement.recv_timeout(Duration::from_secs(5))?;
    let reader = engine.catalog.read().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while metrics.repairs.load(Relaxed) == 0 {
        assert!(
            Instant::now() < deadline,
            "scan dispatch waited for a write lock"
        );
        thread::sleep(Duration::from_millis(1));
    }
    drop(reader);
    engine.send(Task::CheckpointDue(id))?;
    let mut reads = 0;
    let mut longest = Duration::ZERO;
    let deadline = Instant::now() + Duration::from_secs(12);
    while metrics.checkpoints.load(Relaxed) == before {
        let start = Instant::now();
        let count = engine.catalog.read().unwrap().index(id).unwrap().count();
        longest = longest.max(start.elapsed());
        assert_eq!(count, 4097);
        reads += 1;
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    assert!(metrics.finished.load(Relaxed) >= 1);
    assert!(longest < Duration::from_millis(250));
    let (volume, cache, cursor) = {
        let catalog = engine.catalog.read().unwrap();
        let loaded = &catalog.volumes[&id];
        (
            loaded.index().volume.clone(),
            loaded.cache.clone(),
            loaded.index().last_fsevent_id,
        )
    };
    let restored = VolumeIndex::load(volume, &cache)?;
    assert_eq!(restored.last_fsevent_id, cursor);
    assert_eq!(restored.count(), 4097);
    assert_eq!(
        restored.logical(restored.child(Id::ROOT, b"ready").unwrap()),
        5
    );
    println!(
        "reads={reads} longest={longest:?} largest repair commit={}us",
        metrics.max_slice_us.load(Relaxed)
    );
    engine.shutdown()
}

#[test]
fn two_scopes_throttle_sort_and_suspend_hidden_projections() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let roots = [home.join("a"), home.join("b")];
    let ids = [VolumeId(1), VolumeId(2)];
    for root in &roots {
        fs::create_dir(root)?;
    }
    let registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
    let mut engine = Engine::new(&egui::Context::default(), &home, roots.to_vec())?;
    for (id, root) in ids.into_iter().zip(&roots) {
        engine.load(id, fs_macos::volumes::inspect(root)?, false)?;
    }
    let filter = Filter {
        enabled: ids.into_iter().collect(),
        state: crate::unified::SearchState {
            sort: fs_query::SearchSort::Column(
                SortColumn::LogicalSize,
                fs_index::sort::SortOrder::Desc,
            ),
            ..Default::default()
        },
    };
    let ticket = engine.query(filter.clone())?;
    until(&engine, |c| c.ticket == ticket && c.rows.len() == 2)?;
    drop(registration);
    let metrics = &engine.metrics;
    let baseline = metrics.searches.load(Relaxed);
    let start = Instant::now();
    for i in 1..=24 {
        fs::write(roots[i % 2].join(i.to_string()), vec![0; i])?;
        assert!(!engine.catalog.read().unwrap().rows_pending);
        thread::sleep(Duration::from_millis(50));
    }
    until(&engine, |c| c.rows.len() == 26)?;
    let runs = metrics.searches.load(Relaxed) - baseline;
    assert!(runs <= 1 + u64::try_from(start.elapsed().as_millis() / 1500)?);
    {
        let c = engine.catalog.read().unwrap();
        let sizes: Vec<_> = c
            .page(0..26)
            .map(|key| c.index(key.volume).unwrap().logical(key.entry))
            .collect();
        let mut expected = vec![156, 144];
        expected.extend((1..=24).rev());
        assert_eq!(sizes, expected);
    }
    let visible = engine.visibility_notifier();
    visible(false);
    let searches = metrics.searches.load(Relaxed);
    let projects = metrics.projects.load(Relaxed);
    let ticket = engine.query(filter)?;
    engine.disk(None)?;
    fs::write(roots[0].join("new"), [0; 300])?;
    until(&engine, |c| {
        c.index(ids[0]).unwrap().child(Id::ROOT, b"new").is_some()
    })?;
    assert_eq!(metrics.searches.load(Relaxed), searches);
    assert_eq!(metrics.projects.load(Relaxed), projects);
    visible(true);
    until(&engine, |c| c.ticket == ticket && c.rows.len() == 27)?;
    println!(
        "automatic searches={runs} max journal write={}us",
        metrics.max_write_us.load(Relaxed)
    );
    engine.shutdown()
}

#[test]
fn panel_demand_wakes_only_the_requested_view() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = tmp.path().canonicalize()?;
    let root = base.join("scope");
    fs::create_dir(&root)?;
    let id = VolumeId(1);
    let registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
    let mut engine = Engine::new(&egui::Context::default(), &base, vec![root.clone()])?;
    engine.panels(false, false, false)?;
    engine.load(id, fs_macos::volumes::inspect(&root)?, false)?;
    let mut filter = Filter::default();
    filter.enabled.insert(id);
    let ticket = engine.query(filter)?;
    until(&engine, |c| c.volumes.contains_key(&id))?;
    drop(registration);
    assert_eq!(engine.metrics.searches.load(Relaxed), 0);
    assert_eq!(engine.metrics.projects.load(Relaxed), 0);
    engine.panels(true, false, false)?;
    until(&engine, |c| c.ticket == ticket && c.rows.len() == 1)?;
    assert_eq!(engine.metrics.searches.load(Relaxed), 1);
    assert_eq!(engine.metrics.projects.load(Relaxed), 0);
    engine.panels(false, true, false)?;
    let request = {
        let c = engine.catalog.read().unwrap();
        crate::disk::Request::new(c.index(id).unwrap())
    };
    engine.disk(Some(request))?;
    until(&engine, |c| !c.disk.tree.is_empty())?;
    assert_eq!(engine.metrics.searches.load(Relaxed), 1);
    engine.shutdown()
}

fn render_search_frame(
    ctx: &egui::Context,
    engine: &Engine,
    sharing: &crate::app::sharing::Sharing,
    monitor: &crate::app::events::Monitor,
    model: &crate::browser::Model,
    t: f64,
) {
    let catalog = engine.catalog.read().expect("catalog");
    assert_eq!(catalog.published, model.filter);
    assert!(!catalog.rows_pending);
    let view = crate::panels::View {
        sharing,
        events: crate::panels::events::View {
            monitor,
            store: None,
            drops: 0,
            exporting: false,
            strings: &crate::i18n::EN,
            focused: false,
        },
        model,
        widths: ui_kit::tokens::COLUMNS,
        created_width: 140.,
        show_created_column: true,
        tree_name_width: None,
        catalog: Some(&catalog),
        strings: &crate::i18n::EN,
        table: &[],
        access: crate::panels::AccessState::FullDisk,
        focus: crate::app::navigation::PanelFocus::default(),
        drag: crate::preferences::DragConfig::default(),
        library: None,
        can_paste_files: false,
    };
    let mut ops = Vec::new();
    let _ = ctx.run(
        egui::RawInput {
            time: Some(t),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180., 680.),
            )),
            ..egui::RawInput::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                crate::panels::search::show(&view, ui, &mut ops);
            });
        },
    );
}

#[test]
fn e2e_keystroke_to_visible_rows_separates_engine_and_frame_latency() -> Result<()> {
    const FILES: usize = 256;
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let root = home.join("e2e");
    fs::create_dir(&root)?;
    for i in 0..FILES {
        let name = if i % 10 == 0 {
            format!("Café_report_{i}.pdf")
        } else if i % 7 == 0 {
            format!("项目报告_{i}.md")
        } else {
            format!("asset_{i}.rs")
        };
        fs::write(root.join(name), b"payload")?;
    }

    let id = VolumeId(1);
    let ctx = egui::Context::default();
    let look = ui_kit::theme::Look::default();
    ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(true, look.accent));
    let mut model = crate::browser::Model::default();
    model.filter.enabled.insert(id);
    model.filter.state.options.fuzzy = true;
    model.filter.state.sort = fs_query::SearchSort::Relevance;
    let registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
    let mut engine = Engine::new(&ctx, &home, vec![root.clone()])?;
    engine.load(id, fs_macos::volumes::inspect(&root)?, false)?;
    // Index registration can precede the first result page. Warm the populated
    // table, including the root, before timing the first keystroke.
    let initial = engine.query(model.filter.clone())?;
    until(&engine, |c| {
        c.ticket == initial && !c.rows_pending && c.rows.len() == FILES + 1
    })?;
    drop(registration);

    let sharing = crate::app::sharing::Sharing::new();
    let monitor = crate::app::events::Monitor::default();
    render_search_frame(&ctx, &engine, &sharing, &monitor, &model, 0.1);

    let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
    ctx.set_request_repaint_callback(move |_| {
        let _ = wake_tx.try_send(());
    });
    let queries = ["r", "re", "rep", "report", "café", "xmbg", "dc:today"];
    let mut engine_us = Vec::with_capacity(queries.len());
    let mut wake_us = Vec::with_capacity(queries.len());
    let mut render_us = Vec::with_capacity(queries.len());
    let mut e2e_us = Vec::with_capacity(queries.len());
    for (idx, q) in queries.iter().enumerate() {
        while wake_rx.try_recv().is_ok() {}
        model.filter.state.text = (*q).into();
        let t0 = Instant::now();
        let ticket = engine.query(model.filter.clone())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while {
            let c = engine.catalog.read().expect("catalog");
            c.ticket != ticket || c.rows_pending
        } {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                anyhow::bail!("e2e query timed out");
            }
            let _ = wake_rx.recv_timeout(left.min(Duration::from_millis(5)));
        }
        let after_wake = t0.elapsed();
        let backend_elapsed = engine.catalog.read().expect("catalog").elapsed;
        let t_render = Instant::now();
        render_search_frame(
            &ctx,
            &engine,
            &sharing,
            &monitor,
            &model,
            1.0 + idx as f64 * 0.05,
        );
        let frame_elapsed = t_render.elapsed();
        let total_elapsed = t0.elapsed();
        engine_us.push(backend_elapsed.as_micros());
        wake_us.push(after_wake.as_micros());
        render_us.push(frame_elapsed.as_micros());
        e2e_us.push(total_elapsed.as_micros());
    }
    println!(
        "e2e_keystroke_to_rows ({FILES} files, 7-col+Created+Relevance): engine_us={engine_us:?} worker_wake_us={wake_us:?} render_us={render_us:?} total_e2e_us={e2e_us:?}"
    );
    assert!(e2e_us.iter().all(|&us| us < 500_000));
    engine.shutdown()
}

#[test]
fn clean_restart_reuses_the_checkpoint_and_real_edits_survive_shutdown() -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let root = home.join("work");
    fs::create_dir(&root)?;
    let id = VolumeId(1);
    let load = || -> Result<Engine> {
        let registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
        let mut engine = Engine::new(&egui::Context::default(), &home, vec![root.clone()])?;
        engine.load(id, fs_macos::volumes::inspect(&root)?, false)?;
        until(&engine, |c| {
            c.volumes
                .get(&id)
                .is_some_and(|v| v.coordinator.state == fs_macos::coordinator::State::Live)
        })?;
        drop(registration);
        Ok(engine)
    };
    let mut first = load()?;
    let path = first.catalog.read().expect("catalog").volumes[&id]
        .cache
        .clone();
    let initial = fs::metadata(&path)?.ino();
    first.shutdown()?;
    assert_eq!(initial, fs::metadata(&path)?.ino());
    let mut restored = load()?;
    assert_eq!(restored.metrics.checkpoints.load(Relaxed), 0);
    restored.shutdown()?;
    assert_eq!(initial, fs::metadata(&path)?.ino());

    let mut edit = load()?;
    fs::write(root.join("real.txt"), b"new")?;
    until(&edit, |c| {
        c.index(id)
            .is_some_and(|v| v.child(Id::ROOT, b"real.txt").is_some())
    })?;
    edit.shutdown()?;
    assert_ne!(initial, fs::metadata(&path)?.ino());
    let mut saved = load()?;
    assert!(
        saved
            .catalog
            .read()
            .expect("catalog")
            .index(id)
            .unwrap()
            .child(Id::ROOT, b"real.txt")
            .is_some()
    );
    fs::remove_file(&path)?;
    saved.shutdown()?;
    assert!(path.is_file());
    Ok(())
}
