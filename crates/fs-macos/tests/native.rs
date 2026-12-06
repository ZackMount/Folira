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
