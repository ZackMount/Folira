use super::*;
use crate::engine::Loaded;
use egui::Modifiers;
use fs_index::{EntryId, VolumeId};
use fs_macos::{apfs, coordinator::IndexCoordinator, scanner::ScanProgress};
use std::{fs, os::unix::fs::MetadataExt, time::Duration};

#[test]
fn inspect_once_per_selection_and_prioritize_explicit_analysis() {
    let ctx = Context::default();
    let mut checks = Inspection::default();
    let first = Subject {
        key: Key {
            volume: VolumeId(1),
            entry: EntryId(4),
        },
        selection: 1,
        query: 3,
        workspace: 1,
    };
    let second = Subject {
        selection: 2,
        ..first
    };
    checks.observe(&ctx, Some(first), false);
    assert!(checks.queued.is_none());
    checks.observe(&ctx, Some(first), true);
    let due = checks.queued.unwrap().due;
    checks.observe(&ctx, Some(first), true);
    assert_eq!(checks.queued.unwrap().due, due);
    checks.observe(&ctx, Some(second), true);
    assert!(checks.queued.unwrap().subject == second);
    checks.schedule(&ctx, second, true);
    checks.observe(&ctx, Some(second), false);
    let next = checks.queued.unwrap();
    assert!(next.analyze && next.due <= Instant::now());
    checks.observe(&ctx, None, false);
    assert!(checks.queued.is_none());
}

#[test]
fn returning_to_a_workspace_cannot_revive_an_old_analysis() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    fs::write(root.join("sample"), b"test")?;
    let volume = VolumeId(1);
    let coordinator =
        IndexCoordinator::rescan_volume(apfs::volume(volume, &root)?, &ScanProgress::default())?;
    let mut loaded = Loaded::for_test(coordinator, root.join("cache.idx"));
    loaded.device = fs::metadata(&root)?.dev();
    loaded.data_device = loaded.device;
    let mut c = Catalog::default();
    c.volumes.insert(volume, loaded);
    let entry = c
        .index(volume)
        .unwrap()
        .child(EntryId::ROOT, b"sample")
        .unwrap();
    let key = Key { volume, entry };
    let mut model = Model::default();
    model.selected.select(&c, key, Some(0), Modifiers::NONE);
    let subject = Subject::current(&model, 1).unwrap();
    let item = IndexedItem::capture(&c, key).unwrap();
    let mut checks = Inspection::default();
    let ctx = Context::default();
    checks.schedule(&ctx, subject, true);
    let intent = checks.queued.take().unwrap();
    checks.start(&ctx, intent, item.clone(), item.root(&c))?;
    checks.schedule(&ctx, subject, true);
    assert!(checks.queued.is_none());
    checks.observe(&ctx, Subject::current(&model, 2), false);
    checks.observe(&ctx, Some(subject), true);
    let old = checks.pending.take().unwrap();
    assert_eq!(
        old.result.recv_timeout(Duration::from_secs(3))??,
        Presence::Present
    );
    assert!(old.cancelled);
    assert!(!checks.queued.unwrap().analyze);

    model.item_issue = Some((subject.selection, key, Unavailable::Missing));
    assert_eq!(model.issue_for(key), Some(Unavailable::Missing));
    model.selected.clear();
    assert_eq!(model.issue_for(key), None);
    Ok(())
}
