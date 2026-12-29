use super::*;
use crate::{
    disk::Object,
    engine::Loaded,
    i18n::{EN, Locale},
};
use fs_macos::actions::Target;
use fs_macos::{apfs, coordinator::IndexCoordinator, scanner::ScanProgress};
use std::{cell::Cell, io};

fn item(path: PathBuf, i: u32) -> PendingEntry {
    let key = Key {
        volume: VolumeId(1),
        entry: fs_index::EntryId(i),
    };
    let object = Object {
        id: key.entry,
        inode: u64::from(i),
        created: 1,
        data: false,
    };
    PendingEntry {
        key,
        stamp: Stamp {
            instance: 5,
            object,
        },
        original_path: path.clone(),
        target: Target {
            path,
            inode: object.inode,
            created: object.created,
            device: 3,
        },
    }
}

fn batch(items: Vec<PendingEntry>) -> Batch {
    Batch {
        kind: FileOperation::Delete,
        mounts: HashMap::new(),
        items,
    }
}

#[test]
fn ten_thousand_items_keep_identity_and_stop_after_the_current_item() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    for stop_at in [0, 37, 10_000] {
        let items = (1..=10_000)
            .map(|i| item(root.join(format!("asset-{i}.o")), i))
            .collect();
        let stop = AtomicBool::new(stop_at == 0);
        let applied = Cell::new(0u32);
        let committed = Cell::new(0);
        let mut updates = 0;
        let mut failed = 0;
        batch(items).run(
            &stop,
            |entry| {
                let i = applied.get() + 1;
                applied.set(i);
                assert_eq!(entry.key.entry.0, i);
                assert_eq!(entry.target.inode, u64::from(i));
                assert_eq!(committed.get(), i - 1 - (i - 1) / 17);
                if i == stop_at {
                    stop.store(true, Ordering::Release);
                }
                if i.is_multiple_of(17) {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                Ok(Some(FileChange::Removed))
            },
            |receipt| {
                assert_eq!(receipt.key.entry.0, applied.get());
                assert_eq!(receipt.instance, 5);
                assert_eq!(receipt.target.path, receipt.original_path);
                assert_eq!(receipt.target.inode, u64::from(applied.get()));
                committed.set(committed.get() + 1);
                Ok(())
            },
            |update| {
                updates += 1;
                if let Outcome::Failed(reason) = update {
                    assert!(matches!(
                        reason,
                        Failure::System(FailureReason::PermissionDenied)
                    ));
                    failed += 1;
                }
                Ok(())
            },
        )?;
        assert_eq!(applied.get(), stop_at);
        assert_eq!(updates, stop_at);
        assert_eq!(failed, stop_at / 17);
        assert_eq!(committed.get(), stop_at - failed);
    }
    Ok(())
}

#[test]
fn cancelled_preparation_leaves_the_whole_selection_unprocessed() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let batch = batch(
        (0..31)
            .map(|i| item(tmp.path().join(i.to_string()), i))
            .collect(),
    );
    let logged = batch.run(
        &AtomicBool::new(true),
        |_| panic!("cancelled before execution"),
        |_| panic!("no receipts before execution"),
        |_| panic!("no completed items"),
    )?;
    let notice = summary(
        FileActivity {
            kind: batch.kind,
            total: batch.items.len(),
            done: 0,
            failed: 0,
            stopping: true,
        },
        None,
        logged,
        &EN,
    );
    assert!(
        notice
            .text(&EN)
            .ends_with(&format!("{} 31", EN.file_not_run))
    );
    Ok(())
}

#[test]
fn cancellation_does_not_discard_a_success_in_progress() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let queue = batch(
        (1..=3)
            .map(|i| item(tmp.path().join(i.to_string()), i))
            .collect(),
    );
    let (start, started) = crossbeam_channel::bounded(1);
    let (finish, block) = crossbeam_channel::bounded(1);
    let (sent, received) = unbounded();
    let stop = AtomicBool::new(false);
    thread::scope(|scope| -> Result<()> {
        let worker = scope.spawn(|| {
            queue.run(
                &stop,
                |entry| {
                    if entry.key.entry.0 == 2 {
                        start.send(()).unwrap();
                        block.recv_timeout(Duration::from_secs(5)).unwrap();
                    }
                    Ok(Some(FileChange::Removed))
                },
                |receipt| {
                    sent.send(receipt.key.entry.0)?;
                    Ok(())
                },
                |_| Ok(()),
            )
        });
        started.recv_timeout(Duration::from_secs(5))?;
        assert_eq!(received.try_recv()?, 1);
        stop.store(true, Ordering::Release);
        finish.send(())?;
        worker.join().unwrap()?;
        assert_eq!(received.try_iter().collect::<Vec<_>>(), [2]);
        Ok(())
    })
}

#[test]
fn pruned_child_and_duplicate_do_not_steal_another_receipt() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let dir = root.join("folder");
    std::fs::create_dir(&dir)?;
    let mut ids = Vec::new();
    let items = vec![
        item(dir.join("file"), 1),
        item(root.join("other"), 2),
        item(dir.clone(), 3),
        item(dir, 4),
    ];
    batch(items).run(
        &AtomicBool::new(false),
        |_| Ok(Some(FileChange::Removed)),
        |receipt| {
            ids.push(receipt.key.entry.0);
            Ok(())
        },
        |_| Ok(()),
    )?;
    assert_eq!(ids, [2, 3]);
    Ok(())
}

#[test]
fn put_back_reports_unknown_origin_alongside_success_and_remaining_items() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let missing = item(tmp.path().join("new"), 1);
    let success = item(tmp.path().join("old"), 2);
    let mounts = HashMap::from([(VolumeId(1), tmp.path().to_owned())]);
    let mut first = None;
    let mut done = 0;
    let mut failed = 0;
    batch(vec![missing, success]).run(
        &AtomicBool::new(false),
        |entry| {
            if entry.key.entry.0 == 1 {
                execute(FileOperation::Restore, entry, &mounts)
            } else {
                Ok(Some(FileChange::Restored(tmp.path().join("restored"))))
            }
        },
        |receipt| {
            assert_eq!(receipt.key.entry.0, 2);
            Ok(())
        },
        |outcome| {
            match outcome {
                Outcome::Applied(..) => done += 1,
                Outcome::Failed(reason) => {
                    first = Some(reason);
                    failed += 1;
                }
            }
            Ok(())
        },
    )?;
    assert_eq!((done, failed), (1, 1));
    assert!(matches!(first, Some(Failure::MissingOrigin)));
    let activity = FileActivity {
        kind: FileOperation::Restore,
        total: 5,
        done,
        failed,
        stopping: true,
    };
    for locale in Locale::ALL {
        let s = locale.strings();
        let notice = summary(activity, first, false, s);
        let text = notice.text(s);
        assert!(text.contains(s.restore_origin_unknown));
        assert!(text.contains(s.file_not_run) && text.contains('3'));
    }
    Ok(())
}

#[test]
fn late_receipts_only_deselect_successes_in_the_original_selection() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    for name in ["a", "b"] {
        std::fs::write(root.join(name), b"ok")?;
    }
    let volume = VolumeId(1);
    let coordinator =
        IndexCoordinator::rescan_volume(apfs::volume(volume, &root)?, &ScanProgress::default())?;
    let mut c = Catalog::default();
    c.volumes.insert(
        volume,
        Loaded::for_test(coordinator, root.join("index.idx")),
    );
    let key = |name: &[u8]| Key {
        volume,
        entry: c
            .index(volume)
            .unwrap()
            .child(fs_index::EntryId::ROOT, name)
            .unwrap(),
    };
    let (a, b) = (key(b"a"), key(b"b"));
    let mut selected = crate::browser::Selection::default();
    selected.select(&c, a, None, egui::Modifiers::NONE);
    selected.select(&c, b, None, egui::Modifiers::COMMAND);
    let rev = selected.user_revision();
    remove_if_unchanged(&mut selected, rev, &c, &[a]);
    assert_eq!(selected.primary, Some(b));
    assert!(!selected.contains(a) && selected.contains(b));
    selected.select(&c, a, None, egui::Modifiers::NONE);
    remove_if_unchanged(&mut selected, rev, &c, &[a]);
    assert_eq!(selected.primary, Some(a));
    let entry = PendingEntry::capture(&c, a, &EN)?;
    let mut stamp = entry.stamp;
    assert!(current(&c, a, stamp));
    stamp.instance += 1;
    assert!(!current(&c, a, stamp));
    Ok(())
}
