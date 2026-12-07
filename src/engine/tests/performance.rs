use super::{Duration, Engine, Filter, Id, Instant, Result, Task, VolumeId, fs, until};
use fs_index::{VolumeIndex, sort::SortColumn};
use std::{sync::atomic::Ordering::Relaxed, thread};

#[test]
fn repair_allows_readers_and_checkpoints_after_merge() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let root = home.join("scope");
    fs::create_dir(&root)?;
    for i in 0..4096 {
        fs::write(root.join(i.to_string()), [])?;
    }
    let id = VolumeId(1);
    let mut engine = Engine::new(&egui::Context::default(), &home, vec![root.clone()])?;
    engine.load(id, fs_macos::volumes::inspect(&root)?, false)?;
    until(&engine, |c| {
        c.volumes
            .get(&id)
            .is_some_and(|v| v.coordinator.state == fs_macos::coordinator::State::Live)
    })?;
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
    let mut engine = Engine::new(&egui::Context::default(), &home, roots.to_vec())?;
    for (id, root) in ids.into_iter().zip(&roots) {
        engine.load(id, fs_macos::volumes::inspect(root)?, false)?;
    }
    let filter = Filter {
        enabled: ids.into_iter().collect(),
        column: SortColumn::LogicalSize,
        ..Filter::default()
    };
    let ticket = engine.query(filter.clone())?;
    until(&engine, |c| c.ticket == ticket && c.rows.len() == 2)?;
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
    let mut engine = Engine::new(&egui::Context::default(), &base, vec![root.clone()])?;
    engine.panels(false, false, false)?;
    engine.load(id, fs_macos::volumes::inspect(&root)?, false)?;
    let mut filter = Filter::default();
    filter.enabled.insert(id);
    let ticket = engine.query(filter)?;
    until(&engine, |c| c.volumes.contains_key(&id))?;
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
