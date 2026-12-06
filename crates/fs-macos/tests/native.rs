#![forbid(unsafe_code)]
use fs_events::RawFsEvent;
use fs_index::{EntryFlags as F, EntryId as Id, VolumeId};
use fs_macos::{
    apfs,
    coordinator::{IndexCoordinator, State},
    scanner::{ScanProgress, scan},
};
use std::{
    fs, io,
    os::unix::fs::{MetadataExt, symlink},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[test]
fn bulk_matches_metadata_and_skips_symlink_targets() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let dir = root.join("中文.app");
    fs::create_dir(&dir)?;
    let file = dir.join("数据.txt");
    fs::write(&file, vec![42; 9000])?;
    fs::hard_link(&file, root.join("alias"))?;
    symlink(&dir, root.join("link"))?;
    let volume = apfs::volume(VolumeId(0), &root)?;
    let progress = ScanProgress::default();
    let result = scan(volume.clone(), &progress)?;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let v = result.index;
    assert_eq!(v.count(), 5);
    let folder = v.child(Id::ROOT, "中文.app".as_bytes()).unwrap();
    assert!(v.flags(folder).contains(F::IS_PACKAGE));
    let data = v.child(folder, "数据.txt".as_bytes()).unwrap();
    let alias = v.child(Id::ROOT, b"alias").unwrap();
    let link = v.child(Id::ROOT, b"link").unwrap();
    let m = fs::metadata(&file)?;
    assert_eq!(v.metadata(data).inode, m.ino());
    assert_eq!(v.modified(data), m.mtime());
    assert_eq!(v.logical(data), m.len());
    assert_eq!(v.logical(alias), m.len());
    assert_eq!(v.allocated(alias) + v.allocated(data), m.blocks() * 512);
    assert_ne!(
        v.flags(alias).contains(F::IS_HARDLINK_DUP),
        v.flags(data).contains(F::IS_HARDLINK_DUP)
    );
    assert!(v.flags(link).contains(F::IS_SYMLINK));
    assert_eq!(
        v.logical(link),
        fs::symlink_metadata(root.join("link"))?.len()
    );
    assert_eq!(v.totals(Id::ROOT).files, 3);
    progress.cancelled.store(true, Ordering::Relaxed);
    assert!(matches!(scan(volume,&progress),Err(e) if e.kind()==io::ErrorKind::Interrupted));
    Ok(())
}
fn until(c: &mut IndexCoordinator, done: impl Fn(&IndexCoordinator) -> bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(12);
    while !done(c) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || !c.pump(remaining)? {
            return Err(format!("journal timeout {:?}, events {:?}", c.state, c.events()).into());
        }
    }
    Ok(())
}
#[test]
fn live_history_replay_and_gap_recovery() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?.join("watched");
    fs::create_dir(&root)?;
    let path = tmp.path().join("snap.idx");
    fs::write(&path, b"corrupt")?;
    let volume = apfs::volume(VolumeId(0), &root)?;
    let progress = ScanProgress::default();
    let mut c = IndexCoordinator::open(volume.clone(), &path, &progress)?;
    assert!(c.discarded.is_some());
    let file = root.join("live.txt");
    fs::write(&file, b"hello")?;
    until(&mut c, |c| {
        c.state == State::Live && c.index.logical(Id::ROOT) == 5
    })?;
    fs::write(&file, b"longer text")?;
    until(&mut c, |c| c.index.logical(Id::ROOT) == 11)?;
    assert!(
        c.events()
            .iter()
            .any(|e| e.path == file && e.size_delta() == Some(6))
    );
    c.checkpoint(&path)?;
    drop(c);
    let renamed = root.join("renamed.txt");
    fs::rename(&file, &renamed)?;
    let mut c = IndexCoordinator::open(volume, &path, &progress)?;
    assert!(c.discarded.is_none());
    assert_eq!(c.state, State::CatchingUp);
    until(&mut c, |c| {
        c.state == State::Live
            && c.index.child(Id::ROOT, b"renamed.txt").is_some()
            && c.index.child(Id::ROOT, b"live.txt").is_none()
    })?;
    fs::remove_file(renamed)?;
    until(&mut c, |c| c.index.logical(Id::ROOT) == 0)?;
    let sub = root.join("gap");
    fs::create_dir(&sub)?;
    fs::write(sub.join("nested"), b"123")?;
    c.apply(&[RawFsEvent {
        id: c.index.last_fsevent_id,
        flags: 3,
        path: sub,
    }])?;
    assert_eq!(c.index.logical(Id::ROOT), 3);
    assert_eq!(c.events().back().unwrap().size_delta(), Some(3));
    Ok(())
}

#[test]
fn paired_directory_move_gap_and_invalid_cursor() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let old = root.join("before");
    let new = root.join("after");
    fs::create_dir(&old)?;
    fs::write(old.join("keep"), b"123")?;
    let path = root.join("cache.idx");
    let mut c = IndexCoordinator::open(
        apfs::volume(VolumeId(0), &root)?,
        &path,
        &ScanProgress::default(),
    )?;
    let dir = c.index.child(Id::ROOT, b"before").unwrap();
    let child = c.index.child(dir, b"keep").unwrap();
    fs::rename(&old, &new)?;
    let id = c.index.last_fsevent_id;
    c.apply(&[
        RawFsEvent {
            id,
            flags: 0x800,
            path: old,
        },
        RawFsEvent {
            id,
            flags: 0x800,
            path: new.clone(),
        },
    ])?;
    assert_eq!(c.index.child(Id::ROOT, b"after"), Some(dir));
    fs::write(new.join("keep"), b"changed")?;
    fs::write(new.join("extra"), b"12")?;
    c.apply(&[RawFsEvent {
        id,
        flags: 1,
        path: new,
    }])?;
    assert_eq!(c.index.child(dir, b"keep"), Some(child));
    assert_eq!(c.index.logical(Id::ROOT), 9);
    assert!(
        c.apply(&[RawFsEvent {
            id,
            flags: 8,
            path: root
        }])
        .is_err()
    );
    assert_eq!(c.state, State::NeedsRescan);
    assert!(c.checkpoint(&path).is_err());
    assert!(c.checkpoint_available(&path).is_err());
    Ok(())
}

#[test]
fn partial_scan_can_checkpoint_available_and_reopen() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    fs::write(root.join("visible.txt"), b"hello")?;
    let cache = root.join("partial.idx");
    let mut c = IndexCoordinator::open(
        apfs::volume(VolumeId(0), &root)?,
        &cache,
        &ScanProgress::default(),
    )?;
    c.scan_errors.push((
        root.join("restricted"),
        std::io::Error::from(std::io::ErrorKind::PermissionDenied),
    ));
    assert!(!c.complete());
    assert!(c.checkpoint(&cache).is_err());
    c.checkpoint_available(&cache)?;
    let reopened = IndexCoordinator::open(
        apfs::volume(VolumeId(0), &root)?,
        &cache,
        &ScanProgress::default(),
    )?;
    assert!(reopened.discarded.is_none());
    assert!(reopened.index.child(Id::ROOT, b"visible.txt").is_some());
    Ok(())
}

#[test]
fn worker_observes_changes_and_joins() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let c = IndexCoordinator::open(
        apfs::volume(VolumeId(0), &root)?,
        &root.join("none.idx"),
        &ScanProgress::default(),
    )?;
    let (stop, rx) = crossbeam_channel::bounded(1);
    let (tx, seen) = crossbeam_channel::unbounded();
    let worker = c.spawn(rx, move |c| {
        if c.index.logical(Id::ROOT) == 4 {
            tx.send(()).expect("test observer");
        }
    })?;
    fs::write(root.join("worker"), b"test")?;
    seen.recv_timeout(Duration::from_secs(12))?;
    stop.send(())?;
    let c = worker.join().expect("coordinator thread")?;
    assert_eq!(c.index.logical(Id::ROOT), 4);
    Ok(())
}

#[test]
fn observed_deltas_and_coalesced_remove() -> Result<()> {
    use fs_events::EventKind;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let mut c = IndexCoordinator::rescan_volume(
        apfs::volume(VolumeId(1), &root)?,
        &ScanProgress::default(),
    )?;
    let old = root.join("事件 sample.txt");
    let new = root.join("changed.txt");
    fs::write(&old, b"hello")?;
    until(&mut c, |c| c.index.logical(Id::ROOT) == 5)?;
    fs::write(&old, b"hello world!")?;
    until(&mut c, |c| c.index.logical(Id::ROOT) == 12)?;
    fs::rename(&old, &new)?;
    until(&mut c, |c| {
        c.index.child(Id::ROOT, b"changed.txt").is_some() && c.index.logical(Id::ROOT) == 12
    })?;
    fs::remove_file(&new)?;
    until(&mut c, |c| c.index.logical(Id::ROOT) == 0)?;
    let (events, lost) = c.take_events();
    assert_eq!(lost, 0);
    let changes: Vec<_> = events
        .iter()
        .filter(|e| e.path == old || e.path == new)
        .filter_map(|e| e.size_delta().filter(|&n| n != 0).map(|n| (e.kind, n)))
        .collect();
    let paired = [
        (EventKind::Created, 5),
        (EventKind::Modified, 7),
        (EventKind::Renamed, -12),
        (EventKind::Renamed, 12),
        (EventKind::Removed, -12),
    ];
    let split = [
        (EventKind::Created, 5),
        (EventKind::Modified, 7),
        (EventKind::Removed, -12),
        (EventKind::Created, 12),
        (EventKind::Removed, -12),
    ];
    assert!(
        changes == paired || changes == split,
        "unexpected delta sequence {changes:?} from {events:?}"
    );
    Ok(())
}

#[test]
fn partial_repair_keeps_live_cursor_and_readable_siblings() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir()?;
    let base = tmp.path().canonicalize()?;
    let root = base.join("scope");
    let locked = root.join("locked");
    fs::create_dir_all(&locked)?;
    fs::write(locked.join("existing"), b"old")?;
    let volume = apfs::volume(VolumeId(1), &root)?;
    let mut c = IndexCoordinator::rescan_volume(volume.clone(), &ScanProgress::default())?;
    fs::write(root.join("readable"), b"new")?;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
    let denied = fs::File::open(&locked).is_err();
    let id = c.index.last_fsevent_id;
    let result = c.apply(&[
        RawFsEvent {
            path: root.clone(),
            flags: 16,
            id,
        },
        RawFsEvent {
            path: root.clone(),
            flags: 1,
            id,
        },
    ]);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700))?;
    result?;
    if denied {
        assert!(c.denied_events > 0);
    }
    assert_eq!(c.state, State::Live);
    let dir = c.index.child(Id::ROOT, b"locked").unwrap();
    assert!(c.index.child(dir, b"existing").is_some());
    assert!(c.index.child(Id::ROOT, b"readable").is_some());
    let file = base.join("partial.idx");
    c.checkpoint_available(&file)?;
    assert_eq!(fs_index::VolumeIndex::load(volume, &file)?.count(), 4);
    Ok(())
}
#[test]
fn custom_exclusions_cover_non_boot_scan_journal_and_gap() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let excluded = root.join("cache");
    fs::create_dir(&excluded)?;
    fs::write(excluded.join("old"), b"hidden")?;
    fs::create_dir(root.join("cache-other"))?;
    let mut c = IndexCoordinator::configured(
        apfs::volume(VolumeId(0), &root)?,
        None,
        &ScanProgress::default(),
        None,
        std::slice::from_ref(&excluded),
    )?;
    assert!(c.index.child(Id::ROOT, b"cache").is_none());
    fs::write(excluded.join("new"), b"hidden")?;
    for (path, flags) in [(excluded.join("new"), 0x10100), (root.clone(), 1)] {
        c.apply(&[RawFsEvent {
            path,
            flags,
            id: c.index.last_fsevent_id,
        }])?;
        assert!(c.index.child(Id::ROOT, b"cache").is_none());
        assert!(c.index.child(Id::ROOT, b"cache-other").is_some());
    }
    Ok(())
}

#[test]
fn cancellation_releases_a_full_repair_pipe() -> Result<()> {
    use std::sync::Arc;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    for i in 0..20 {
        fs::create_dir(root.join(i.to_string()))?;
    }
    let c = IndexCoordinator::rescan_volume(
        apfs::volume(VolumeId(1), &root)?,
        &ScanProgress::default(),
    )?;
    let (tx, rx) = crossbeam_channel::unbounded();
    let stream = c
        .repair(root, "gap")
        .start(Arc::new(move || tx.send(()).unwrap()))?;
    for _ in 0..8 {
        rx.recv_timeout(Duration::from_secs(3))?;
    }
    let job = stream.cancel();
    let result = job.join().expect("repair worker");
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
    Ok(())
}

#[test]
fn journal_edit_wins_over_buffered_repair_page() -> Result<()> {
    use fs_macos::coordinator::Ready;
    use std::sync::Arc;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let file = root.join("live");
    fs::write(&file, b"old")?;
    let mut c = IndexCoordinator::rescan_volume(
        apfs::volume(VolumeId(1), &root)?,
        &ScanProgress::default(),
    )?;
    let (tx, rx) = crossbeam_channel::unbounded();
    let mut stream = c
        .repair(root, "gap")
        .start(Arc::new(move || tx.send(()).unwrap()))?;
    for _ in 0..3 {
        rx.recv_timeout(Duration::from_secs(3))?;
    }
    fs::write(&file, b"new contents")?;
    assert!(stream.accept_file(&c, &file, 0x11000));
    c.apply(&[RawFsEvent {
        path: file,
        flags: 0x11000,
        id: c.index.last_fsevent_id,
    }])?;
    loop {
        match stream.ready() {
            Ready::Waiting => rx.recv_timeout(Duration::from_secs(3))?,
            Ready::Finished => break,
            Ready::Slice => {
                if stream.commit(&mut c)? {
                    stream.advance();
                }
            }
        }
    }
    stream.finish()?;
    assert_eq!(c.index.logical(Id::ROOT), 12);
    Ok(())
}

#[test]
fn journal_batch_publishes_once_and_counts_each_change() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let mut c = IndexCoordinator::rescan_volume(
        apfs::volume(VolumeId(1), &root)?,
        &ScanProgress::default(),
    )?;
    let revision = c.index.revision().1;
    let edits = c.index.edits();
    let mut events = vec![];
    for i in 0..64 {
        let path = root.join(i.to_string());
        fs::write(&path, b"abc")?;
        events.push(RawFsEvent {
            path,
            flags: 0x10100,
            id: c.index.last_fsevent_id,
        });
    }
    c.apply(&events)?;
    assert_eq!(c.index.logical(Id::ROOT), 192);
    assert_eq!(c.index.revision().1, revision + 1);
    assert_eq!(c.index.edits() - edits, 64);
    Ok(())
}

#[test]
fn boot_firmlinks_match_lstat_identity_on_snapshot_load() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cache = tmp.path().join("boot.idx");
    let boot = apfs::volume(VolumeId(0), std::path::Path::new("/"))?;
    let root_stat = fs::symlink_metadata("/")?;
    let users_stat = fs::symlink_metadata("/Users")?;
    // Seed a snapshot mimicking a legacy getattrlistbulk stub inode on `/Users`.
    let mut index = fs_index::VolumeIndex::new(
        boot.clone(),
        fs_index::Metadata {
            inode: root_stat.ino(),
            flags: F::IS_DIR,
            ..Default::default()
        },
    )?;
    let users_id = index.insert(
        Id::ROOT,
        b"Users",
        fs_index::Metadata {
            inode: users_stat.ino().wrapping_add(1_000_000),
            flags: F::IS_DIR,
            ..Default::default()
        },
    )?;
    let keep = index.insert(
        users_id,
        b"marker.bin",
        fs_index::Metadata {
            inode: 77,
            logical: 4096,
            allocated: 4096,
            flags: F::empty(),
            ..Default::default()
        },
    )?;
    index.last_fsevent_id = fs_macos::fsevents::current_id();
    index.save(&cache)?;

    let mut c = IndexCoordinator::open(boot, &cache, &ScanProgress::default())?;
    assert!(c.discarded.is_none());
    assert_eq!(c.index.metadata(users_id).inode, users_stat.ino());
    assert_eq!(c.index.child(users_id, b"marker.bin"), Some(keep));

    // A live metadata event on `/Users` must NOT classify it as a replaced tree.
    let probes = c.plan(&[RawFsEvent {
        id: c.index.last_fsevent_id,
        flags: 0x20400,
        path: std::path::PathBuf::from("/Users"),
    }]);
    let observations = probes
        .into_iter()
        .map(fs_macos::coordinator::Probe::inspect)
        .collect::<io::Result<Vec<_>>>()?;
    let repairs = c.commit(observations)?;
    assert!(
        repairs.is_empty(),
        "firmlink event must not trigger destructive subtree repair"
    );
    assert_eq!(c.index.child(users_id, b"marker.bin"), Some(keep));
    Ok(())
}
