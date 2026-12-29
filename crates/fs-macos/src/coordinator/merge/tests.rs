use super::{F, Id, IndexCoordinator, Metadata, PAGE, Part, RepairStream, ScanProgress};
use crate::apfs;
use fs_index::VolumeId;
use std::{fs, io, path::Path, sync::Arc, time::Duration};

fn paused(root: &Path, file: bool) -> io::Result<(IndexCoordinator, RepairStream, Id)> {
    let dir = root.join("project");
    fs::create_dir(&dir)?;
    if file {
        fs::write(dir.join("old.rs"), b"old")?;
    }
    let mut c = IndexCoordinator::rescan_volume(
        apfs::volume(VolumeId(1), root)?,
        &ScanProgress::default(),
    )?;
    drop(c.detach_watch());
    let id = c.lookup(&dir).unwrap();
    let mut stream = c.repair(dir, "test").start(Arc::new(|| {}))?;
    // Wait for the real enumeration, then interleave the receipt deterministically.
    stream.part = Some(stream.rx.recv_timeout(Duration::from_secs(5)).unwrap());
    assert!(matches!(stream.part, Some(Part::Begin(..))));
    assert!(stream.commit(&mut c)?);
    stream.advance();
    stream.part = Some(stream.rx.recv_timeout(Duration::from_secs(5)).unwrap());
    assert!(if file {
        matches!(stream.part, Some(Part::Rows(_)))
    } else {
        matches!(stream.part, Some(Part::End(_)))
    });
    Ok((c, stream, id))
}

#[test]
fn buffered_rows_reject_deleted_directory() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let root = home.path().canonicalize()?;
    let (mut c, mut stream, id) = paused(&root, true)?;
    let dir = root.join("project");
    fs::remove_file(dir.join("old.rs"))?;
    fs::remove_dir(&dir)?;
    c.index.set_trashed_subtree(id, true);
    assert!(c.remove_trashed_in_place(&dir));
    assert_eq!(
        stream.commit(&mut c).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    assert_eq!(c.index.count(), 1);
    stream.finish()?;
    c.repair(dir.clone(), "gap").run_inline(&mut c)?;
    assert!(c.lookup(&dir).is_none());
    assert_eq!(c.index.count(), 1);
    Ok(())
}

#[test]
fn buffered_rows_reject_reused_directory_and_moved_ancestor() -> io::Result<()> {
    for replace in [true, false] {
        let home = tempfile::tempdir()?;
        let root = home.path().canonicalize()?;
        let (mut c, mut stream, id) = paused(&root, true)?;
        let mut meta = c.index.metadata(id);
        let child = c.index.child(id, b"old.rs").unwrap();
        c.index.remove(child);
        if replace {
            c.index.remove(id);
            meta.inode += 1;
            assert_eq!(c.index.insert(Id::ROOT, b"project", meta)?, id);
        } else {
            c.index.move_entry(id, Id::ROOT, b"elsewhere")?;
        }
        assert_eq!(
            stream.commit(&mut c).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert!(c.index.child(id, b"old.rs").is_none());
        stream.finish()?;
    }
    Ok(())
}

#[test]
fn paused_prune_never_deletes_reused_cursor() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (mut c, mut stream, dir) = paused(&home.path().canonicalize()?, false)?;
    let cursor = c.index.insert(dir, b"gone", Metadata::default())?;
    for i in 0..PAGE {
        c.index
            .insert(dir, format!("gone-{i}").as_bytes(), Metadata::default())?;
    }
    assert!(!stream.commit(&mut c)?);
    assert_eq!(stream.merge.prune, Some(cursor));
    c.index.remove(cursor);
    let new = c.index.insert(
        dir,
        b"new",
        Metadata {
            inode: 3000,
            flags: F::IS_DIR,
            ..Metadata::default()
        },
    )?;
    assert_eq!(new, cursor);
    assert_eq!(
        stream.commit(&mut c).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    assert_eq!(c.index.child(dir, b"new"), Some(new));
    stream.finish()
}

#[test]
fn buffered_rows_allow_unrelated_writes() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (mut c, mut stream, id) = paused(&home.path().canonicalize()?, true)?;
    let sibling = c.index.insert(Id::ROOT, b"other", Metadata::default())?;
    assert!(stream.commit(&mut c)?);
    stream.advance();
    stream.part = Some(stream.rx.recv_timeout(Duration::from_secs(5)).unwrap());
    assert!(matches!(stream.part, Some(Part::End(_))));
    c.index.remove(sibling);
    assert!(stream.commit(&mut c)?);
    assert!(c.index.child(id, b"old.rs").is_some());
    stream.finish()
}

#[test]
fn buffered_begin_never_attaches_to_a_replacement_file() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let root = home.path().canonicalize()?;
    let (mut c, mut stream, dir) = paused(&root, false)?;
    c.index.remove(dir);
    let file = c.index.insert(Id::ROOT, b"project", Metadata::default())?;
    assert_eq!(file, dir);
    stream.part = Some(Part::Begin(
        root.join("project/old.rs"),
        Metadata::default(),
    ));
    assert!(stream.commit(&mut c).is_err());
    assert!(!c.index.is_dir(file));
    assert_eq!(c.index.count(), 2);
    stream.finish()
}
