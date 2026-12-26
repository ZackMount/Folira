use super::*;
use crate::scanner::ScanProgress;
use fs_events::RawFsEvent;
use fs_index::VolumeId;

fn scan(root: &Path) -> io::Result<IndexCoordinator> {
    IndexCoordinator::rescan_volume(
        crate::apfs::volume(VolumeId(11), root)?,
        &ScanProgress::default(),
    )
}

fn change(c: &mut IndexCoordinator, path: &Path, flags: u32) -> io::Result<()> {
    c.apply(&[RawFsEvent {
        id: c.index.last_fsevent_id,
        path: path.to_path_buf(),
        flags,
    }])
}

fn record(original: &Path, trash: &Path) -> io::Result<TrashedItem> {
    let m = fs::symlink_metadata(original)?;
    Ok(TrashedItem {
        original_path: original.to_owned(),
        trash_path: trash.to_owned(),
        inode: m.ino(),
        created: crate::apfs::normalize_birthtime(m.st_birthtime()),
        device: m.dev(),
    })
}

fn target_of(item: &TrashedItem) -> Target {
    Target {
        path: item.trash_path.clone(),
        device: item.device,
        inode: item.inode,
        created: item.created,
    }
}

#[test]
fn replacement_never_inherits_an_old_trash_mapping_on_rescan_or_replay() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let root = home.join("scope");
    fs::create_dir(&root)?;
    let original = root.join("source.rs");
    fs::write(&original, "old")?;
    let item = record(&original, &home.join("outside"))?;
    let target = target_of(&item);
    let mut live = scan(&root)?;
    let slot = live.lookup(&original).unwrap();
    fs::rename(&original, &item.trash_path)?;
    assert!(live.mark_trashed(item.clone()));
    let revision = live.trash_registry_revision();
    assert!(!live.mark_trashed(item.clone()));
    assert_eq!(live.trash_registry_revision(), revision);
    assert!(live.matches_receipt(slot, &original, &target));
    fs::write(&original, "replacement")?;
    change(&mut live, &original, 0x100)?;
    let mut fresh = scan(&root)?;
    for c in [&mut live, &mut fresh] {
        assert!(!c.reconcile_trashed(std::slice::from_ref(&item)));
        let id = c.lookup(&original).unwrap();
        assert!(!c.mark_trashed(item.clone()));
        assert!(!c.matches_receipt(id, &original, &target));
        assert!(!c.remove_trashed_in_place(&original));
        assert!(!c.restore_trashed_in_place(&original, &home.join("stale"))?);
        assert_eq!(c.tracked_trashed(), Vec::<TrashedItem>::new());
        assert!(!c.index.is_trashed(id));
        assert_eq!(c.resolve_disk_path(&original), original);
        assert_eq!(c.index.logical(id), 11);
    }
    Ok(())
}

#[test]
fn both_delete_orders_retire_the_same_object_once() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let root = home.join("scope");
    fs::create_dir(&root)?;
    let original = root.join("sample");
    fs::write(root.join("keep"), "keep")?;
    for journal_first in [false, true] {
        fs::write(&original, "sample")?;
        let mut c = scan(&root)?;
        let item = record(&original, &home.join("staging"))?;
        let id = c.lookup(&original).unwrap();
        let target = target_of(&item);
        fs::rename(&original, &item.trash_path)?;
        assert!(c.mark_trashed(item));
        assert!(c.matches_receipt(id, &original, &target));
        fs::remove_file(&target.path)?;
        if journal_first {
            change(&mut c, &target.path, 0x200)?;
        }
        assert_eq!(c.matches_receipt(id, &original, &target), !journal_first);
        assert_eq!(c.remove_trashed_in_place(&original), !journal_first);
        let revision = c.index.revision();
        change(&mut c, &target.path, 0x200)?;
        change(&mut c, &original, 0x200)?;
        assert_eq!(c.index.revision(), revision);
        assert_eq!(c.index.logical(Id::ROOT), 4);
        assert_eq!(c.tracked_trashed(), Vec::<TrashedItem>::new());
        assert_eq!(c.trash_registry_revision(), 2);
    }
    Ok(())
}

#[test]
fn receipt_rejects_wrong_device_birthtime_and_old_trash_path_after_restore() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let original = root.join("config");
    fs::write(&original, "old")?;
    let mut c = scan(&root)?;
    let item = record(&original, &root.join("staging"))?;
    let id = c.lookup(&original).unwrap();
    for change in [
        TrashedItem {
            device: u64::MAX,
            ..item.clone()
        },
        TrashedItem {
            created: item.created + 1,
            ..item.clone()
        },
    ] {
        assert!(!c.mark_trashed(change));
    }
    let target = target_of(&item);
    fs::rename(&original, &target.path)?;
    assert!(c.mark_trashed(item));
    fs::rename(&target.path, &original)?;
    assert!(c.restore_trashed_in_place(&original, &original)?);
    assert!(!c.matches_receipt(id, &original, &target));
    assert!(!c.remove_trashed_in_place(&original));
    assert!(c.index.live(id));
    Ok(())
}
