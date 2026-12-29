use super::{Engine, Filter, Id, Request, Result, VolumeId, until};
use crate::engine::{FileChange, FileReceipt, Notice, Refresh, trash_store};
use fs_index::GlobalEntryId;
use fs_macos::actions::TrashedItem;
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};
use ui_kit::macos::Presentation;

const VOLUME: VolumeId = VolumeId(19);

fn start(home: &Path, root: &Path) -> Result<Engine> {
    let registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
    let mut engine = Engine::new(&egui::Context::default(), home, vec![root.to_owned()])?;
    engine.load(VOLUME, fs_macos::volumes::inspect(root)?, true)?;
    let mut filter = Filter::default();
    filter.enabled.insert(VOLUME);
    let ticket = engine.query(filter)?;
    until(&engine, |c| c.ticket == ticket && c.rows.len() == 3)?;
    let request = Request::new(engine.catalog.read().unwrap().index(VOLUME).unwrap());
    engine.disk(Some(request))?;
    until(&engine, |c| c.disk.tree.len() == 3)?;
    drop(registration);
    Ok(engine)
}

fn fixture() -> Result<(tempfile::TempDir, std::path::PathBuf, Engine)> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let root = home.join("scope");
    fs::create_dir(&root)?;
    fs::write(root.join("first"), b"123")?;
    fs::write(root.join("second"), b"4")?;
    let engine = start(&home, &root)?;
    Ok((tmp, root, engine))
}

#[test]
fn visible_inactive_search_and_tree_republish_without_reactivation() -> Result<()> {
    let (_tmp, root, mut engine) = fixture()?;
    engine.presentation_notifier()(Presentation::Inactive);
    fs::remove_file(root.join("first"))?;
    fs::write(root.join("replacement"), b"12345")?;
    until(&engine, |c| {
        let v = c.index(VOLUME).unwrap();
        let next = v.child(Id::ROOT, b"replacement");
        next.is_some()
            && v.child(Id::ROOT, b"first").is_none()
            && c.disk.revision == Some(v.revision())
            && !c.result_dirty
            && c.rows.len() == 3
            && c.disk.tree.len() == 3
            && c.page(0..3).any(|k| Some(k.entry) == next)
    })?;
    engine.shutdown()
}

#[test]
fn receipts_retire_once_before_full_projection_and_ignore_an_old_scan() -> Result<()> {
    let (_tmp, root, mut engine) = fixture()?;
    // Isolate the receipt path from the native journal for this test.
    let watch = engine
        .catalog
        .write()
        .unwrap()
        .volumes
        .get_mut(&VOLUME)
        .unwrap()
        .coordinator
        .detach_watch();
    drop(watch);
    let sender = engine.file_receipts();
    let original = root.join("first");
    let staging = root.parent().unwrap().join("staged");
    let (key, instance, target) = {
        let c = engine.catalog.read().unwrap();
        let v = c.index(VOLUME).unwrap();
        let key = GlobalEntryId {
            volume: VOLUME,
            entry: v.child(Id::ROOT, b"first").unwrap(),
        };
        (
            key,
            v.revision().0,
            crate::browser::target(&c.volumes[&VOLUME], key.entry),
        )
    };
    fs::rename(&original, &staging)?;
    let item = TrashedItem {
        original_path: original.clone(),
        trash_path: staging.clone(),
        inode: target.inode,
        device: target.device,
        created: target.created,
    };
    let receipt = |instance, target, change| FileReceipt {
        instance,
        key,
        target,
        original_path: original.clone(),
        change,
    };
    sender.send(vec![
        receipt(instance, target.clone(), FileChange::Trashed(item.clone())),
        receipt(instance, target.clone(), FileChange::Trashed(item.clone())),
    ])?;
    until(&engine, |c| c.index(VOLUME).unwrap().is_trashed(key.entry))?;
    let mut staged_target = target;
    staged_target.path = staging.clone();
    let old = receipt(
        instance.wrapping_add(1),
        staged_target.clone(),
        FileChange::Removed,
    );
    sender.send(vec![old])?;
    let ticket = engine.query(Filter {
        enabled: [VOLUME].into(),
        ..Filter::default()
    })?;
    until(&engine, |c| c.ticket == ticket)?;
    let old_projection = {
        let c = engine.catalog.read().unwrap();
        assert!(c.live(key));
        assert_eq!(c.volumes[&VOLUME].coordinator.tracked_trashed(), [item]);
        c.disk.revision
    };
    engine.presentation_notifier()(Presentation::Occluded);
    fs::remove_file(&staging)?;
    sender.send(vec![
        receipt(instance, staged_target.clone(), FileChange::Removed),
        receipt(instance, staged_target, FileChange::Removed),
    ])?;
    until(&engine, |c| !c.live(key))?;
    {
        let c = engine.catalog.read().unwrap();
        assert_eq!(c.rows.len(), 2);
        assert_eq!(c.disk.tree.len(), 2);
        assert_eq!(c.disk.revision, old_projection);
        assert!(c.result_dirty && c.page(0..2).all(|k| c.live(k)));
        assert_eq!(c.index(VOLUME).unwrap().logical(Id::ROOT), 1);
    }
    engine.presentation_notifier()(Presentation::Inactive);
    until(&engine, |c| {
        !c.result_dirty && c.disk.revision == Some(c.index(VOLUME).unwrap().revision())
    })?;
    engine.shutdown()?;
    assert_eq!(
        trash_store::load(root.parent().unwrap())?,
        Vec::<TrashedItem>::new()
    );
    Ok(())
}

#[test]
fn late_success_brings_forward_only_an_unpublished_change() {
    let mut refresh = Refresh::default();
    let now = Instant::now();
    refresh.published(now);
    refresh.expedite();
    assert!(!refresh.due(now + Duration::from_secs(1), false));
    refresh.dirty = true;
    refresh.expedite();
    assert!(!refresh.due(now + Duration::from_millis(30), false));
    assert!(refresh.due(now + Duration::from_millis(120), false));
    refresh.published(now + Duration::from_millis(120));
    refresh.dirty = true;
    assert!(!refresh.due(now + Duration::from_secs(1), false));
}

#[test]
fn shutdown_commits_the_final_receipt_and_keeps_detached_volume_mappings() -> Result<()> {
    save_on_shutdown(Scenario::Normal)
}

#[test]
fn shutdown_recovers_trash_receipts_after_a_temporary_store_error() -> Result<()> {
    save_on_shutdown(Scenario::Retry)
}

#[test]
fn temporary_store_failure_survives_volume_removal() -> Result<()> {
    save_on_shutdown(Scenario::Remove)
}

#[test]
fn temporary_store_failure_survives_replacement_scan() -> Result<()> {
    save_on_shutdown(Scenario::Reload)
}

#[test]
fn temporary_store_failure_does_not_revive_a_put_back_after_disconnect() -> Result<()> {
    save_on_shutdown(Scenario::PutBack)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Normal,
    Retry,
    Remove,
    Reload,
    PutBack,
}

fn wait_for_store_error(engine: &Engine, limit: Instant) -> Result<()> {
    loop {
        match engine.notices.recv_deadline(limit)? {
            Notice::Error(_) => return Ok(()),
            Notice::Failed(_, e) => anyhow::bail!("{}", e.detail),
            Notice::Loaded(..) | Notice::Mounts(_) => (),
        }
    }
}

fn save_on_shutdown(scenario: Scenario) -> Result<()> {
    let interrupt = scenario != Scenario::Normal;
    let (_tmp, root, mut engine) = fixture()?;
    let home = root.parent().unwrap();
    let watch = engine
        .catalog
        .write()
        .unwrap()
        .volumes
        .get_mut(&VOLUME)
        .unwrap()
        .coordinator
        .detach_watch();
    drop(watch);
    let (key, instance, target) = {
        let c = engine.catalog.read().unwrap();
        let key = c.page(0..3).find(|k| k.entry != Id::ROOT).unwrap();
        let loaded = &c.volumes[&VOLUME];
        (
            key,
            loaded.index().revision().0,
            crate::browser::target(loaded, key.entry),
        )
    };
    let item = TrashedItem {
        original_path: target.path.clone(),
        trash_path: home.join("staging"),
        inode: target.inode,
        device: target.device,
        created: target.created,
    };
    let detached = TrashedItem {
        original_path: home.join("detached/original"),
        trash_path: home.join("detached/staged"),
        device: u64::MAX,
        ..item.clone()
    };
    let mut stored = vec![detached.clone()];
    if scenario == Scenario::PutBack {
        stored.push(item.clone());
    }
    trash_store::save(home, stored)?;
    let store = home.join("Library/Application Support/Folira/trash_state.json");
    let held = home.join("original.json");
    if interrupt {
        fs::rename(&store, &held)?;
        fs::create_dir(&store)?;
    }
    fs::rename(&item.original_path, &item.trash_path)?;
    engine.file_receipts().send(vec![FileReceipt {
        key,
        instance,
        target: target.clone(),
        original_path: item.original_path.clone(),
        change: FileChange::Trashed(item.clone()),
    }])?;
    if interrupt {
        let limit = Instant::now() + Duration::from_secs(10);
        wait_for_store_error(&engine, limit)?;
        if scenario == Scenario::PutBack {
            fs::rename(&item.trash_path, &item.original_path)?;
            engine.file_receipts().send(vec![FileReceipt {
                key,
                instance,
                target: fs_macos::actions::Target {
                    path: item.trash_path.clone(),
                    ..target
                },
                original_path: item.original_path.clone(),
                change: FileChange::Restored(item.original_path.clone()),
            }])?;
        }
        // Removal and replacement both flush before dropping the old coordinator.
        if matches!(scenario, Scenario::Remove | Scenario::PutBack) {
            engine.remove(VOLUME)?;
            wait_for_store_error(&engine, limit)?;
        } else if scenario == Scenario::Reload {
            engine.load(VOLUME, fs_macos::volumes::inspect(&root)?, true)?;
            loop {
                match engine.notices.recv_deadline(limit)? {
                    Notice::Failed(_, e) => anyhow::bail!("{}", e.detail),
                    Notice::Loaded(VOLUME, _) => break,
                    Notice::Loaded(..) | Notice::Mounts(_) | Notice::Error(_) => (),
                }
            }
        }
        fs::remove_dir(&store)?;
        fs::rename(held, &store)?;
    }
    engine.shutdown()?;
    if scenario == Scenario::PutBack {
        assert_eq!(trash_store::load(home)?, [detached]);
    } else {
        assert_eq!(trash_store::load(home)?, [detached, item]);
    }
    Ok(())
}
