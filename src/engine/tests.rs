use super::{Catalog, Engine, Filter, Notice, Task, VolumeId};
use crate::{
    browser::{Selection, Stamp},
    disk::{Object, Request},
};
use anyhow::{Result, bail};
use fs_index::EntryId as Id;
use std::{
    fs,
    time::{Duration, Instant},
};

fn until(engine: &Engine, done: impl Fn(&Catalog) -> bool) -> Result<()> {
    until_step(engine, "index update", done)
}
fn until_step(engine: &Engine, step: &str, done: impl Fn(&Catalog) -> bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if done(&engine.catalog.read().expect("catalog")) {
            return Ok(());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            bail!("{step} timed out")
        }
        match engine
            .notices
            .recv_timeout(left.min(Duration::from_millis(30)))
        {
            Ok(Notice::Failed(_, e)) => bail!("{}", e.detail),
            Ok(Notice::Error(e)) => bail!("{e}"),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => bail!("worker stopped"),
            Ok(Notice::Loaded(..) | Notice::Mounts(_))
            | Err(crossbeam_channel::RecvTimeoutError::Timeout) => (),
        }
    }
}
#[test]
fn scan_search_selection_live_updates_and_restore() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let root = home.join("scope");
    fs::create_dir(&root)?;
    let folder = root.join("素材");
    fs::create_dir(&folder)?;
    let file = folder.join("星河.txt");
    fs::write(&file, b"hello")?;
    fs::write(folder.join("other.txt"), b"ok")?;
    let id = VolumeId(1);
    let ctx = egui::Context::default();
    let mut engine = Engine::new(&ctx, &home, vec![root.clone()])?;
    let mount = fs_macos::volumes::inspect(&root)?;
    engine.load(id, mount.clone(), false)?;
    let mut filter = Filter::default();
    filter.enabled.insert(id);
    let ticket = engine.query(filter.clone())?;
    until(&engine, |c| c.ticket == ticket && c.rows.len() == 4)?;
    let (request, stamp) = {
        let c = engine.catalog.read().expect("catalog");
        let v = c.index(id).unwrap();
        let parent = v.child(Id::ROOT, "素材".as_bytes()).unwrap();
        let entry = v.child(parent, "星河.txt".as_bytes()).unwrap();
        let mut request = Request::new(v);
        request.size = egui::vec2(800., 400.);
        request.expanded.insert(Object::new(v, parent));
        let mut selection = Selection::default();
        selection.select(&c, c.at(0), Some(0), egui::Modifiers::NONE);
        selection.select(&c, c.at(2), Some(2), egui::Modifiers::SHIFT);
        assert_eq!(selection.len(), 3);
        selection.select(&c, c.at(1), Some(1), egui::Modifiers::COMMAND);
        assert_eq!(selection.len(), 2);
        (request, Stamp::new(v, entry))
    };
    engine.disk(Some(request))?;
    filter.text = "星河".into();
    let ticket = engine.query(filter.clone())?;
    until(&engine, |c| {
        c.ticket == ticket && c.rows.len() == 1 && c.disk.tree.len() == 4
    })?;
    fs::remove_file(&file)?;
    until(&engine, |c| {
        c.rows.is_empty() && c.disk.tree.len() == 3 && c.index(id).unwrap().logical(Id::ROOT) == 2
    })?;
    fs::write(folder.join("replacement"), b"replacement")?;
    until(&engine, |c| c.disk.tree.len() == 4)?;
    assert!(!stamp.current(engine.catalog.read().expect("catalog").index(id).unwrap()));
    engine.shutdown()?;
    drop(engine);
    fs::write(&file, b"restored")?;
    let mut restored = Engine::new(&ctx, &home, vec![root])?;
    restored.load(id, mount, false)?;
    let ticket = restored.query(filter)?;
    until(&restored, |c| c.ticket == ticket && c.rows.len() == 1)?;
    assert!(
        restored.catalog.read().expect("catalog").volumes[&id]
            .coordinator
            .discarded
            .is_none()
    );
    restored.send(Task::Remove(id))?;
    until(&restored, |c| c.volumes.is_empty() && c.rows.is_empty())?;
    restored.shutdown()
}

#[test]
fn deep_feed_never_mutates_index_and_pause_keeps_syncing() -> Result<()> {
    use fs_events::{EventKind, LiveEvent, Origin, ProcessInfo};
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let root = home.join("events");
    fs::create_dir(&root)?;
    let id = VolumeId(0);
    let mut engine = Engine::new(&egui::Context::default(), &home, vec![root.clone()])?;
    engine.load(id, fs_macos::volumes::inspect(&root)?, true)?;
    until_step(&engine, "initial scan", |c| c.index(id).is_some())?;
    // Emit one real write inside `root` so FSEvents flushes `HistoryDone` (`State::Live`)
    // deterministically even on a quiet CI runner.
    fs::write(root.join("seed"), b"x")?;
    until_step(&engine, "live seed sync", |c| {
        c.volumes
            .get(&id)
            .is_some_and(|v| v.coordinator.state == fs_macos::coordinator::State::Live)
            && c.index(id).is_some_and(|v| v.logical(Id::ROOT) == 1)
    })?;
    let (before_count, before_logical) = {
        let c = engine.catalog.read().unwrap();
        let v = c.index(id).unwrap();
        (v.count(), v.logical(Id::ROOT))
    };
    let not_created = root.join("not-created");
    engine.timeline.deep.publish(
        [LiveEvent {
            timestamp_us: 0,
            kind: EventKind::IoWrite,
            path: not_created.clone(),
            origin: Origin::Deep(ProcessInfo {
                name: "fixture".into(),
                thread_id: 11,
                pid: Some(9),
                syscall: "write".into(),
                descriptor: Some(2),
                io_bytes: Some(1024),
                elapsed_us: 4,
                errno: None,
                waited: false,
            }),
        }]
        .into(),
        0,
    );
    until_step(&engine, "deep event visibility", |_| {
        let store = engine.timeline.store.read().unwrap();
        (0..store.len()).any(|i| {
            store.row(i).1.path == not_created && matches!(store.row(i).1.origin, Origin::Deep(_))
        })
    })?;
    {
        let c = engine.catalog.read().unwrap();
        let v = c.index(id).unwrap();
        assert_eq!(v.child(Id::ROOT, b"not-created"), None);
        assert_eq!(v.count(), before_count);
        assert_eq!(v.logical(Id::ROOT), before_logical);
    }
    engine.timeline.pause()?;
    until_step(&engine, "timeline pause", |_| {
        engine.timeline.store.read().unwrap().paused()
    })?;
    let paused_len = engine.timeline.store.read().unwrap().len();
    assert!(paused_len >= 1);
    let actual = root.join("actual");
    fs::write(&actual, b"123456")?;
    until_step(&engine, "paused live index sync", |c| {
        c.index(id)
            .is_some_and(|v| v.child(Id::ROOT, b"actual").is_some() && v.logical(Id::ROOT) == 7)
            && engine.timeline.store.read().unwrap().pending() > 0
    })?;
    assert_eq!(engine.timeline.store.read().unwrap().len(), paused_len);
    engine.timeline.pause()?;
    until_step(&engine, "timeline resume flush", |_| {
        let store = engine.timeline.store.read().unwrap();
        store.len() > paused_len && (0..store.len()).any(|i| store.row(i).1.path == actual)
    })?;
    engine.shutdown()
}
#[cfg(not(debug_assertions))]
#[test]
fn release_journal_to_visible_store() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let root = home.join("events");
    fs::create_dir(&root)?;
    let id = VolumeId(0);
    let mut engine = Engine::new(&egui::Context::default(), &home, vec![root.clone()])?;
    engine.load(id, fs_macos::volumes::inspect(&root)?, true)?;
    until(&engine, |c| c.index(id).is_some())?;
    let mut samples = vec![];
    for i in 0..30 {
        let path = root.join(format!("sample-{i}"));
        let start = Instant::now();
        fs::write(&path, b"test")?;
        loop {
            let seen = {
                let events = engine.timeline.store.read().unwrap();
                (0..events.len()).rev().any(|j| {
                    let row = events.row(j).1;
                    row.path == path && row.size_delta() == Some(4)
                })
            };
            if seen {
                break;
            }
            if start.elapsed() > Duration::from_secs(10) {
                bail!("missing journal event")
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        samples.push(start.elapsed());
    }
    samples.sort_unstable();
    println!(
        "journal write to visible store n=30 median {:?} p95 {:?} drops {}",
        (samples[14] + samples[15]) / 2,
        samples[28],
        engine.timeline.journal.dropped()
    );
    engine.shutdown()
}

#[test]
fn refresh_coalesces_background_changes_without_delaying_input() {
    let start = Instant::now();
    let mut refresh = super::Refresh::default();
    refresh.published(start);
    refresh.dirty = true;
    assert!(!refresh.due(start + Duration::from_millis(1499), false));
    assert!(refresh.due(start + Duration::from_millis(10), true));
    assert!(refresh.due(start + Duration::from_millis(1500), false));
    refresh.published(start + Duration::from_millis(1500));
    assert!(!refresh.due(start + Duration::from_secs(5), false));
}

fn rendered(
    ctx: &egui::Context,
    model: &crate::browser::Model,
    catalog: Option<&Catalog>,
    store: Option<&fs_events::EventStore>,
    panel: crate::commands::Panel,
    width: f32,
) -> (String, usize) {
    use crate::{
        app::{events::Monitor, sharing::Sharing},
        i18n::EN,
        panels,
    };
    ui_kit::text::begin_capture(ctx);
    let monitor = Monitor::default();
    let sharing = Sharing::new();
    let view = panels::View {
        sharing: &sharing,
        events: panels::events::View {
            monitor: &monitor,
            store,
            drops: 0,
            exporting: false,
            strings: &EN,
            focused: false,
        },
        model,
        widths: ui_kit::tokens::COLUMNS,
        tree_name_width: None,
        catalog,
        strings: &EN,
        table: &[],
        access: crate::panels::AccessState::FullDisk,
        focus: crate::app::navigation::PanelFocus::default(),
        drag: crate::preferences::DragConfig::default(),
        can_paste_files: false,
    };
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 520.),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| view.show(panel, ui, &mut vec![]));
        },
    );
    let text_meshes = output
        .shapes
        .iter()
        .filter(|item| {
            matches!(
                &item.shape,
                egui::Shape::Mesh(m) if m.texture_id != egui::TextureId::default()
            )
        })
        .count();
    (ui_kit::text::take_captured(ctx).join(" "), text_meshes)
}

#[test]
fn live_fsevents_never_blanks_disk_view() -> Result<()> {
    use crate::{browser::Model, commands::Panel, i18n::EN};
    use std::sync::Arc;
    use ui_kit::tokens::{self, Look, Palette};
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let root = home.join("scope");
    fs::create_dir(&root)?;
    fs::write(root.join("stable.hds"), vec![1; 8192])?;
    let removed = root.join("gone.pak");
    fs::write(&removed, vec![2; 4096])?;
    let ctx = egui::Context::default();
    // Snap animations in this single-frame engine test so soft-body bubble inflate/burst timing
    // does not mask whether the underlying panel snapshot contains the expected entries.
    let look = Look {
        reduce_motion: true,
        ..Look::default()
    };
    tokens::apply(&ctx, look, Palette::new(true, look.accent));
    let id = VolumeId(0);
    let mut engine = Engine::new(&ctx, &home, vec![root.clone()])?;
    engine.load(id, fs_macos::volumes::inspect(&root)?, true)?;
    let mut filter = Filter::default();
    filter.enabled.insert(id);
    let ticket = engine.query(filter.clone())?;
    until(&engine, |c| c.ticket == ticket && c.rows.len() == 3)?;
    let mut request = Request::new(engine.catalog.read().unwrap().index(id).unwrap());
    request.size = egui::vec2(799., 520.);
    engine.disk(Some(request.clone()))?;
    until(&engine, |c| c.disk.tree.len() == 3)?;
    let mut model = Model {
        disk: Some(request.clone()),
        filter,
        ticket,
        ..Model::default()
    };
    let panels = [Panel::Tree, Panel::Extensions, Panel::Map, Panel::Search];
    {
        let catalog = engine.catalog.read().unwrap();
        for panel in panels {
            let (text, meshes) = rendered(&ctx, &model, Some(&catalog), None, panel, 800.);
            assert!(text.contains("hds") && meshes > 0, "{panel:?}: {text}");
        }
    }
    // Reset the 1500ms coalescing clock AFTER cold CoreText font/atlas warmup so slow CI
    // runners get the full coalescing window before testing background mutation coalescing.
    request.size.x = 800.;
    model.disk = Some(request.clone());
    engine.disk(Some(request.clone()))?;
    until(&engine, |c| c.disk.request.as_ref() == Some(&request))?;
    let old = engine.catalog.read().unwrap().disk.clone();
    fs::remove_file(removed)?;
    fs::write(root.join("added.gguf"), vec![3; 16384])?;
    until(&engine, |c| {
        let v = c.index(id).unwrap();
        v.child(Id::ROOT, b"gone.pak").is_none()
            && v.child(Id::ROOT, b"added.gguf").is_some()
            && !c.rows_pending
    })?;
    model.disk.as_mut().unwrap().size.x += 13.;
    {
        let catalog = engine.catalog.read().unwrap();
        let index = catalog.index(id).unwrap();
        assert_ne!(old.revision, Some(index.revision()));
        assert!(
            Arc::ptr_eq(&old, &catalog.disk),
            "background revision was not coalesced"
        );
        for panel in panels {
            let (text, meshes) = rendered(&ctx, &model, Some(&catalog), None, panel, 813.);
            assert!(
                text.contains("hds")
                    && meshes > 0
                    && !text.contains(EN.updating)
                    && !text.contains(EN.no_volume)
                    && !text.contains("gone")
                    && (panel == Panel::Search || !text.contains("gguf")),
                "{panel:?}: {text}"
            );
        }
        let blocks = old.visible_blocks(index, egui::vec2(813., 520.));
        assert!((blocks[0].rect.width() - 813.).abs() < 0.01);
    }
    {
        let _writer = engine.catalog.write().unwrap();
        for panel in panels {
            let busy = crate::app::frame_read(&ctx, &engine.catalog);
            let (text, meshes) = rendered(&ctx, &model, busy.as_deref(), None, panel, 813.);
            assert!(
                meshes > 0 && !text.contains(EN.updating),
                "{panel:?}: meshes={meshes} text={text}"
            );
        }
    }
    until(&engine, |c| {
        c.disk.revision == Some(c.index(id).unwrap().revision()) && !Arc::ptr_eq(&old, &c.disk)
    })?;
    {
        let catalog = engine.catalog.read().unwrap();
        for panel in panels {
            let (text, _) = rendered(&ctx, &model, Some(&catalog), None, panel, 813.);
            assert!(text.contains("gguf"), "{panel:?}: {text}");
        }
    }
    engine.shutdown()
}
#[test]
fn event_store_contention_replays_visible_rows() {
    use crate::{browser::Model, commands::Panel, i18n::EN};
    let ctx = egui::Context::default();
    ui_kit::tokens::apply(
        &ctx,
        ui_kit::tokens::Look::default(),
        ui_kit::tokens::Palette::new(true, ui_kit::tokens::Accent::Aurora),
    );
    let model = Model::default();
    let mut store = fs_events::EventStore::default();
    store.push(fs_events::LiveEvent {
        timestamp_us: 1_800_000_000_000_000,
        kind: fs_events::EventKind::Modified,
        path: "/sample/stable.hds".into(),
        origin: fs_events::Origin::Journal {
            volume: 0,
            id: 1,
            flags: 0,
            replay: false,
            ext_id: 1,
            before: Some(1),
            after: Some(4097),
        },
    });
    let (live_text, live_meshes) = rendered(&ctx, &model, None, Some(&store), Panel::Events, 1100.);
    assert!(
        live_text.contains("+4.0 KB") && !live_text.contains(EN.updating) && live_meshes > 0,
        "{live_text}"
    );
    let (busy_text, busy_meshes) = rendered(&ctx, &model, None, None, Panel::Events, 1100.);
    assert!(
        busy_meshes >= live_meshes && !busy_text.contains(EN.updating),
        "busy_meshes={busy_meshes} live_meshes={live_meshes} busy_text={busy_text}"
    );
}

#[test]
fn scanning_shows_progress_instead_of_empty_volume_or_no_files() {
    use crate::{
        browser::{Card, Model},
        commands::Panel,
        i18n::EN,
    };
    use std::sync::Arc;
    let ctx = egui::Context::default();
    ui_kit::tokens::apply(
        &ctx,
        ui_kit::tokens::Look::default(),
        ui_kit::tokens::Palette::new(true, ui_kit::tokens::Accent::Aurora),
    );
    let progress = Arc::new(fs_macos::scanner::ScanProgress::default());
    progress
        .files_scanned
        .store(42_000, std::sync::atomic::Ordering::Relaxed);
    let mut model = Model::default();
    model.cards.insert(
        VolumeId(0),
        Card {
            mount: fs_macos::volumes::Mount {
                path: "/".into(),
                device: 1,
                total: 1000,
                available: 500,
                fs_type: "apfs".into(),
                read_only: false,
            },
            progress: Some(progress),
            failure: None,
        },
    );
    let empty_catalog = Catalog::default();
    for panel in [Panel::Search, Panel::Tree, Panel::Extensions, Panel::Map] {
        let (text, meshes) = rendered(&ctx, &model, Some(&empty_catalog), None, panel, 800.);
        assert!(
            meshes > 0
                && text.contains(EN.indexing_title)
                && text.contains(EN.indexing_hint)
                && !text.contains(EN.no_volume)
                && !text.contains(EN.no_files),
            "{panel:?}: {text}"
        );
    }
    let scan = crate::notifications::ScanActivity {
        volume: "/".into(),
        scanned: 42_000,
    };
    let mut notices = crate::notifications::Notices::default();
    ui_kit::text::begin_capture(&ctx);
    let _ = ctx.run(
        egui::RawInput {
            time: Some(0.5),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000., 680.),
            )),
            ..egui::RawInput::default()
        },
        |ctx| {
            notices.toasts(ctx, &EN, Some(&scan));
        },
    );
    let toast_text = ui_kit::text::take_captured(&ctx).join(" ");
    assert!(
        toast_text.contains(EN.indexing_title) && toast_text.contains("42,000"),
        "toast: {toast_text}"
    );
}

#[test]
fn mounts_diff_ignores_tiny_free_space_jitter_but_detects_real_changes() {
    use fs_macos::volumes::Mount;
    let base = vec![Mount {
        path: "/".into(),
        total: 500_000_000_000,
        available: 200_000_000_000,
        device: 1,
        fs_type: "apfs".into(),
        read_only: false,
    }];
    let mut jitter = base.clone();
    jitter[0].available -= 4 * 1024 * 1024;
    assert!(!super::mounts_changed(&base, &jitter));

    let mut meaningful = base.clone();
    meaningful[0].available -= 64 * 1024 * 1024;
    assert!(super::mounts_changed(&base, &meaningful));

    let mut added = base.clone();
    added.push(Mount {
        path: "/Volumes/USB".into(),
        total: 64_000_000_000,
        available: 32_000_000_000,
        device: 2,
        fs_type: "exfat".into(),
        read_only: false,
    });
    assert!(super::mounts_changed(&base, &added));
}

#[test]
fn hidden_worker_keeps_index_live_and_flushes_projection_on_unhide() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let root = home.join("hidden-scope");
    fs::create_dir(&root)?;
    fs::write(root.join("initial.txt"), b"seed")?;
    let id = VolumeId(0);
    let ctx = egui::Context::default();
    let mut engine = Engine::new(&ctx, &home, vec![root.clone()])?;
    let set_visible = engine.visibility_notifier();
    engine.load(id, fs_macos::volumes::inspect(&root)?, true)?;
    let mut filter = Filter::default();
    filter.enabled.insert(id);
    let ticket = engine.query(filter)?;
    until(&engine, |c| c.ticket == ticket && c.rows.len() == 2)?;
    let mut request = Request::new(engine.catalog.read().unwrap().index(id).unwrap());
    request.size = egui::vec2(640., 400.);
    engine.disk(Some(request))?;
    until(&engine, |c| c.disk.tree.len() == 2)?;

    // Hide the app, mutate files, and verify VolumeIndex stays live while projection defers.
    set_visible(false);
    fs::write(root.join("background.txt"), b"while-hidden")?;
    until(&engine, |c| {
        c.index(id)
            .is_some_and(|v| v.child(Id::ROOT, b"background.txt").is_some())
    })?;
    assert_eq!(engine.catalog.read().unwrap().disk.tree.len(), 2);

    // Unhide immediately flushes deferred search and disk projections.
    set_visible(true);
    until(&engine, |c| c.rows.len() == 3 && c.disk.tree.len() == 3)?;
    engine.shutdown()
}

fn pointer_button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

struct TreemapMenuFixture {
    _tmp: tempfile::TempDir,
    ctx: egui::Context,
    engine: Engine,
    model: crate::browser::Model,
    sharing: crate::app::sharing::Sharing,
    monitor: crate::app::events::Monitor,
    table: Vec<crate::commands::Spec>,
    alpha: (fs_index::GlobalEntryId, egui::Pos2),
    beta: (fs_index::GlobalEntryId, egui::Pos2),
}

impl TreemapMenuFixture {
    fn new() -> Result<Self> {
        use egui::{Pos2, Rect, vec2};
        use fs_index::GlobalEntryId as Key;
        use ui_kit::tokens::{self, Look, Palette};

        let tmp = tempfile::tempdir()?;
        let home = tmp.path().canonicalize()?;
        let root = home.join("treemap-menu");
        fs::create_dir(&root)?;
        fs::write(root.join("alpha.bin"), vec![1u8; 65_536])?;
        fs::write(root.join("beta.bin"), vec![2u8; 65_536])?;

        let ctx = egui::Context::default();
        let look = Look::default();
        tokens::apply(&ctx, look, Palette::new(true, look.accent));
        let id = VolumeId(0);
        let mut engine = Engine::new(&ctx, &home, vec![root.clone()])?;
        engine.load(id, fs_macos::volumes::inspect(&root)?, true)?;
        let mut filter = Filter::default();
        filter.enabled.insert(id);
        let ticket = engine.query(filter.clone())?;
        until(&engine, |c| c.ticket == ticket && c.rows.len() == 3)?;

        let screen = Rect::from_min_size(Pos2::ZERO, vec2(800., 520.));
        let mut request = Request::new(engine.catalog.read().unwrap().index(id).unwrap());
        request.size = screen.size();
        engine.disk(Some(request.clone()))?;
        until(&engine, |c| c.disk.blocks.len() >= 2)?;

        let (alpha, beta) = {
            let catalog = engine.catalog.read().unwrap();
            let v = catalog.index(id).unwrap();
            let lookup = |name: &[u8]| {
                let entry = v.child(Id::ROOT, name).unwrap();
                let rect = catalog
                    .disk
                    .blocks
                    .iter()
                    .find(|b| b.id == entry)
                    .expect("block")
                    .rect;
                (Key { volume: id, entry }, rect.center())
            };
            (lookup(b"alpha.bin"), lookup(b"beta.bin"))
        };
        let tiles = crate::preferences::Settings::default().tiles;
        let table = crate::commands::table(
            crate::i18n::Locale::EN,
            &tiles,
            &std::collections::BTreeMap::new(),
            true,
        );
        Ok(Self {
            _tmp: tmp,
            ctx,
            engine,
            model: crate::browser::Model {
                disk: Some(request),
                filter,
                ticket,
                ..crate::browser::Model::default()
            },
            sharing: crate::app::sharing::Sharing::new(),
            monitor: crate::app::events::Monitor::default(),
            table,
            alpha,
            beta,
        })
    }

    fn step(
        &self,
        catalog: Option<&Catalog>,
        time: f64,
        events: Vec<egui::Event>,
    ) -> (Vec<crate::browser::Op>, String, bool) {
        let mut ops = Vec::new();
        ui_kit::text::begin_capture(&self.ctx);
        let view = crate::panels::View {
            sharing: &self.sharing,
            events: crate::panels::events::View {
                monitor: &self.monitor,
                store: None,
                drops: 0,
                exporting: false,
                strings: &crate::i18n::EN,
                focused: false,
            },
            model: &self.model,
            widths: [200., 280., 84., 84., 130., 80.],
            tree_name_width: None,
            catalog,
            strings: &crate::i18n::EN,
            table: &self.table,
            access: crate::panels::AccessState::FullDisk,
            focus: crate::app::navigation::PanelFocus::default(),
            drag: crate::preferences::DragConfig::default(),
            can_paste_files: false,
        };
        let _ = self.ctx.run(
            egui::RawInput {
                time: Some(time),
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800., 520.),
                )),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        view.show(crate::commands::Panel::Map, ui, &mut ops);
                    });
                ui_kit::layers::show_tooltip(ctx);
            },
        );
        (
            ops,
            ui_kit::text::take_captured(&self.ctx).join(" "),
            egui::Popup::is_any_open(&self.ctx),
        )
    }
}

#[test]
fn treemap_context_menu_suppresses_tooltip_locks_target_and_survives_contention() -> Result<()> {
    use crate::{browser::Op, commands::Command, i18n::EN};
    use egui::{Event, Modifiers, PointerButton, vec2};

    let mut fx = TreemapMenuFixture::new()?;
    let (alpha_key, alpha_pos) = fx.alpha;
    let (beta_key, beta_pos) = fx.beta;
    let catalog = fx.engine.catalog.clone();
    let catalog = catalog.read().unwrap();

    // 1. Hover alpha.bin past the 0.42s dwell delay so the floating tooltip card appears.
    let _ = fx.step(Some(&catalog), 0.0, vec![Event::PointerMoved(alpha_pos)]);
    let _ = fx.step(Some(&catalog), 0.02, vec![Event::PointerMoved(alpha_pos)]);
    let (ops, text, open) = fx.step(Some(&catalog), 0.50, vec![Event::PointerMoved(alpha_pos)]);
    assert!(!open && text.contains(EN.disk_share) && text.contains("alpha.bin"));
    assert!(
        ops.iter()
            .any(|op| matches!(op, Op::Hover(Some(k)) if *k == alpha_key))
    );

    // 2. Right-click alpha.bin: tooltip vanishes immediately, menu opens without reveal_in_tree.
    let (_, press_text, _) = fx.step(
        Some(&catalog),
        0.55,
        vec![pointer_button(alpha_pos, PointerButton::Secondary, true)],
    );
    assert!(!press_text.contains(EN.disk_share));
    let (ops, release_text, open) = fx.step(
        Some(&catalog),
        0.60,
        vec![pointer_button(alpha_pos, PointerButton::Secondary, false)],
    );
    assert!(open && release_text.contains(EN.reveal) && !release_text.contains(EN.disk_share));
    assert!(
        ops.iter()
            .any(|op| matches!(op, Op::Select(k, None, _, false) if *k == alpha_key))
    );
    fx.model
        .selected
        .select(&catalog, alpha_key, None, Modifiers::NONE);

    // 3. Move across beta.bin and dwell past 0.42s: menu stays open, no hover/tooltip hijacking.
    for t in [0.70, 1.00, 1.45] {
        let (ops, text, open) = fx.step(Some(&catalog), t, vec![Event::PointerMoved(beta_pos)]);
        assert!(open && !text.contains(EN.disk_share));
        assert!(!ops.iter().any(|op| matches!(op, Op::Hover(_))));
    }

    // 4. Simulate a 1-frame RwLock / retained() contention stall: menu stays open and rendered.
    let (_, retained_text, open) = fx.step(None, 1.50, vec![]);
    assert!(open && retained_text.contains(EN.reveal));
    let (_, resumed_text, open) = fx.step(Some(&catalog), 1.52, vec![]);
    assert!(open && resumed_text.contains(EN.reveal));

    // 5. Re-right-clicking beta.bin moves and keeps the menu open with locked beta_key.
    let _ = fx.step(
        Some(&catalog),
        1.55,
        vec![
            Event::PointerMoved(beta_pos),
            pointer_button(beta_pos, PointerButton::Secondary, true),
        ],
    );
    let (ops, text, open) = fx.step(
        Some(&catalog),
        1.60,
        vec![pointer_button(beta_pos, PointerButton::Secondary, false)],
    );
    assert!(open && text.contains(EN.reveal) && !text.contains(EN.disk_share));
    assert!(
        ops.iter()
            .any(|op| matches!(op, Op::Select(k, None, _, false) if *k == beta_key))
    );

    let popup_rect = fx
        .ctx
        .memory(|m| {
            m.areas()
                .visible_layer_ids()
                .into_iter()
                .filter(|layer| layer.order == egui::Order::Foreground)
                .find_map(|layer| m.area_rect(layer.id))
        })
        .expect("open context menu rect");
    let first_item = popup_rect.left_top() + vec2(40., 16.);
    let _ = fx.step(
        Some(&catalog),
        1.65,
        vec![
            Event::PointerMoved(first_item),
            pointer_button(first_item, PointerButton::Primary, true),
        ],
    );
    let (ops, _, open_after) = fx.step(
        Some(&catalog),
        1.68,
        vec![pointer_button(first_item, PointerButton::Primary, false)],
    );
    assert!(
        ops.iter().any(
            |op| matches!(op, Op::Context(k, cmd) if *k == beta_key && *cmd == Command::FILE[0])
        )
    );
    assert!(!open_after);

    drop(catalog);
    fx.engine.shutdown()
}

mod performance;
