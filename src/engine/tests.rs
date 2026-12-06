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
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if done(&engine.catalog.read().expect("catalog")) {
            return Ok(());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            bail!("index update timed out")
        }
        match engine
            .notices
            .recv_timeout(left.min(Duration::from_millis(30)))
        {
            Ok(Notice::Failed(_, e) | Notice::Error(e)) => bail!("{e}"),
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
        assert_eq!(selection.items.len(), 3);
        selection.select(&c, c.at(1), Some(1), egui::Modifiers::COMMAND);
        assert_eq!(selection.items.len(), 2);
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
    until(&engine, |c| c.index(id).is_some())?;
    let revision = engine.catalog.read().unwrap().index(id).unwrap().revision();
    engine.timeline.deep.publish(
        [LiveEvent {
            timestamp_us: 0,
            kind: EventKind::IoWrite,
            path: root.join("not-created"),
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
    until(&engine, |_| {
        engine.timeline.store.read().unwrap().total() == 1
    })?;
    assert_eq!(
        engine.catalog.read().unwrap().index(id).unwrap().revision(),
        revision
    );
    engine.timeline.pause()?;
    until(&engine, |_| engine.timeline.store.read().unwrap().paused())?;
    fs::write(root.join("actual"), b"123456")?;
    until(&engine, |c| {
        c.index(id).unwrap().logical(Id::ROOT) == 6
            && engine.timeline.store.read().unwrap().pending() > 0
    })?;
    assert_eq!(engine.timeline.store.read().unwrap().len(), 1);
    engine.timeline.pause()?;
    until(&engine, |_| engine.timeline.store.read().unwrap().len() > 1)?;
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
        },
        model,
        widths: ui_kit::tokens::COLUMNS,
        catalog,
        strings: &EN,
        table: &[],
        fda: true,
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
    let look = Look::default();
    tokens::apply(&ctx, look, Palette::new(true, look.accent));
    let id = VolumeId(0);
    let mut engine = Engine::new(&ctx, &home, vec![root.clone()])?;
    engine.load(id, fs_macos::volumes::inspect(&root)?, true)?;
    let mut filter = Filter::default();
    filter.enabled.insert(id);
    let ticket = engine.query(filter.clone())?;
    until(&engine, |c| c.ticket == ticket && c.rows.len() == 3)?;
    let mut request = Request::new(engine.catalog.read().unwrap().index(id).unwrap());
    request.size = egui::vec2(800., 520.);
    engine.disk(Some(request.clone()))?;
    until(&engine, |c| c.disk.tree.len() == 3)?;
    let mut model = Model {
        disk: Some(request.clone()),
        filter,
        ticket,
        ..Model::default()
    };
    let panels = [Panel::Tree, Panel::Extensions, Panel::Map, Panel::Search];
    let old = {
        let catalog = engine.catalog.read().unwrap();
        for panel in panels {
            let (text, meshes) = rendered(&ctx, &model, Some(&catalog), None, panel, 800.);
            assert!(text.contains("hds") && meshes > 0, "{panel:?}: {text}");
        }
        catalog.disk.clone()
    };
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
                    && !text.contains("gone"),
                "{panel:?}: {text}"
            );
            if panel != Panel::Search {
                assert!(
                    !text.contains("gguf"),
                    "reused slot leaked into old projection"
                );
            }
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
