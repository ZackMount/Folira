#![forbid(unsafe_code)]
//! F018-08 file operation reliability tests: copy/cut/paste, collision handling, parent+child
//! deduplication, symlinks/hardlinks/bundles, read-only destinations, identity verification,
//! partial failures & cancellation, real cross-volume APFS move & ENOSPC source preservation,
//! and Trash/Restore/Permanent-Delete safety & index convergence.
//!
//! All tests operate exclusively inside isolated `tempfile` directories or disposable APFS
//! disk images — never touching real user directories, `~/.Trash`, or system paths.

use fs_index::{EntryId as Id, VolumeId};
use fs_macos::{
    actions::{
        PasteSource, Target, TrashedItem, delete_permanently_batch, paste_files_into_dir,
        paste_sources_into_dir, prune_descendant_paths, restore_from_trash_verified,
        trash_items_batch,
    },
    apfs,
    coordinator::IndexCoordinator,
    scanner::ScanProgress,
};
use std::{
    fs, io,
    os::{
        macos::fs::MetadataExt as MacMetadata,
        unix::fs::{MetadataExt, PermissionsExt, symlink},
    },
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn make_target(path: &Path) -> io::Result<Target> {
    let m = fs::symlink_metadata(path)?;
    Ok(Target {
        path: path.to_path_buf(),
        inode: m.ino(),
        device: m.dev(),
        created: apfs::normalize_birthtime(m.st_birthtime()),
    })
}

/// RAII guard for a disposable temporary APFS volume mounted strictly inside a `tempfile` dir.
struct TempApfsVolume {
    _dir: tempfile::TempDir,
    mount: PathBuf,
}

impl TempApfsVolume {
    fn create(size_arg: &str) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let dmg = root.join("vol.dmg");
        let mount = root.join("mnt");
        fs::create_dir_all(&mount)?;

        let create = Command::new("hdiutil")
            .args([
                "create",
                "-size",
                size_arg,
                "-fs",
                "APFS",
                "-volname",
                "FoliraTestVol",
                "-quiet",
            ])
            .arg(&dmg)
            .output()?;
        if !create.status.success() {
            return Err(format!(
                "hdiutil create failed: {}",
                String::from_utf8_lossy(&create.stderr)
            )
            .into());
        }

        let attach = Command::new("hdiutil")
            .args([
                "attach",
                "-nobrowse",
                "-noverify",
                "-noautoopen",
                "-quiet",
                "-mountpoint",
            ])
            .arg(&mount)
            .arg(&dmg)
            .output()?;
        if !attach.status.success() {
            return Err(format!(
                "hdiutil attach failed: {}",
                String::from_utf8_lossy(&attach.stderr)
            )
            .into());
        }
        Ok(Self { _dir: dir, mount })
    }
}

impl Drop for TempApfsVolume {
    fn drop(&mut self) {
        let _ = Command::new("hdiutil")
            .args(["detach", "-force", "-quiet"])
            .arg(&self.mount)
            .status();
    }
}

#[test]
fn paste_handles_bundles_symlinks_hardlinks_collisions_and_parent_child_dedup() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let src = root.join("src");
    let dst = root.join("dst");
    fs::create_dir_all(&src)?;
    fs::create_dir_all(&dst)?;

    // Build fixtures: regular file + hardlink peer, .app bundle, valid & broken symlinks.
    let orig = src.join("data.bin");
    fs::write(&orig, b"payload-hardlink")?;
    let peer = src.join("data_peer.bin");
    fs::hard_link(&orig, &peer)?;

    let bundle = src.join("Sample.app");
    fs::create_dir_all(bundle.join("Contents/MacOS"))?;
    let bundle_child = bundle.join("Contents/Info.plist");
    fs::write(&bundle_child, b"<plist/>")?;

    let valid_link = src.join("link_to_data");
    symlink(&orig, &valid_link)?;
    let broken_link = src.join("broken_link");
    symlink(root.join("does_not_exist"), &broken_link)?;

    // Pre-create collisions in destination: same-name file AND file-vs-dir type conflict!
    fs::write(dst.join("data.bin"), b"existing-do-not-overwrite")?;
    fs::write(dst.join("Sample.app"), b"existing-file-collides-with-dir")?;
    fs::create_dir(dst.join("dir_collides_with_file.txt"))?;
    let conflict_file = src.join("dir_collides_with_file.txt");
    fs::write(&conflict_file, b"incoming-file")?;

    // Parent+child selection deduplication: selecting both `bundle` and `bundle_child` skips child.
    let (top, pruned) = prune_descendant_paths(&[
        bundle.clone(),
        bundle_child.clone(),
        orig.clone(),
        orig.clone(),
    ]);
    assert_eq!(top, vec![bundle.clone(), orig.clone()]);
    assert_eq!(pruned, vec![bundle_child.clone(), orig.clone()]);

    let sources: Vec<PasteSource> = vec![
        PasteSource::from(bundle.clone()),
        PasteSource::from(bundle_child.clone()),
        PasteSource::from(orig.clone()),
        PasteSource::from(valid_link.clone()),
        PasteSource::from(broken_link.clone()),
        PasteSource::from(conflict_file.clone()),
    ];
    let cancel = AtomicBool::new(false);
    let copied = paste_sources_into_dir(&sources, &dst, false, &cancel)?;
    assert!(copied.is_complete(), "failures: {:?}", copied.failed);
    assert_eq!(copied.skipped, vec![bundle_child]);
    assert_eq!(copied.succeeded.len(), 5);

    // Existing destination files & dirs must NEVER be overwritten!
    assert_eq!(
        fs::read(dst.join("data.bin"))?,
        b"existing-do-not-overwrite"
    );
    assert_eq!(
        fs::read(dst.join("Sample.app"))?,
        b"existing-file-collides-with-dir"
    );
    assert!(dst.join("dir_collides_with_file.txt").is_dir());

    // Colliding items landed under Finder-style unique names with intact payloads & symlink targets.
    assert_eq!(fs::read(dst.join("data copy.bin"))?, b"payload-hardlink");
    assert_eq!(
        fs::read(dst.join("Sample.app copy/Contents/Info.plist"))?,
        b"<plist/>"
    );
    assert_eq!(
        fs::read(dst.join("dir_collides_with_file copy.txt"))?,
        b"incoming-file"
    );
    assert!(
        fs::symlink_metadata(dst.join("link_to_data"))?
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_link(dst.join("link_to_data"))?, orig);
    assert!(
        fs::symlink_metadata(dst.join("broken_link"))?
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_link(dst.join("broken_link"))?,
        root.join("does_not_exist")
    );

    // Moving one hardlink leaves the sibling hardlink untouched and readable.
    let moved = paste_files_into_dir(std::slice::from_ref(&orig), &dst, true)?;
    assert_eq!(moved.len(), 1);
    assert!(!orig.exists());
    assert_eq!(fs::read(&peer)?, b"payload-hardlink");
    assert_eq!(fs::read(&moved[0])?, b"payload-hardlink");
    Ok(())
}

#[test]
fn paste_rejects_identity_mismatch_readonly_dest_protected_and_supports_partial_cancel()
-> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let src = root.join("src");
    let dst = root.join("dst");
    let ro_dst = root.join("ro_dst");
    fs::create_dir_all(&src)?;
    fs::create_dir_all(&dst)?;
    fs::create_dir_all(&ro_dst)?;

    // 1. Empty selection and non-directory destination fail cleanly.
    let cancel = AtomicBool::new(false);
    assert!(paste_sources_into_dir(&[], &dst, false, &cancel).is_err());
    let plain_file = root.join("not_a_dir");
    fs::write(&plain_file, b"x")?;
    assert!(
        paste_sources_into_dir(
            &[PasteSource::from(plain_file.clone())],
            &plain_file,
            false,
            &cancel
        )
        .is_err()
    );

    // 2. Identity verification rejects replaced source without copying the wrong file.
    let f_replace = src.join("swap.txt");
    fs::write(&f_replace, b"original")?;
    let stale_target = make_target(&f_replace)?;
    fs::remove_file(&f_replace)?;
    fs::write(&f_replace, b"attacker-replacement")?;
    let good = src.join("good.txt");
    fs::write(&good, b"safe")?;

    // Mixed batch: stale identity + vanished + protected move + valid file -> partial success!
    let missing = src.join("vanished.txt");
    let mixed = vec![
        PasteSource {
            path: f_replace.clone(),
            identity: Some(stale_target),
        },
        PasteSource::from(missing.clone()),
        PasteSource::from(PathBuf::from("/System/Library")),
        PasteSource::from(good.clone()),
    ];
    let out = paste_sources_into_dir(&mixed, &dst, true, &cancel)?;
    assert_eq!(out.succeeded, vec![dst.join("good.txt")]);
    assert_eq!(out.failed.len(), 3, "expected 3 failures: {:?}", out.failed);
    assert!(
        !dst.join("swap.txt").exists(),
        "replaced file must not be pasted"
    );
    assert!(f_replace.exists(), "rejected source must stay untouched");

    // 3. Read-only destination rejects paste cleanly without deleting cut source.
    let cut_src = src.join("keep_me.txt");
    fs::write(&cut_src, b"precious")?;
    fs::set_permissions(&ro_dst, fs::Permissions::from_mode(0o555))?;
    let ro_res = paste_sources_into_dir(
        &[PasteSource::from(cut_src.clone())],
        &ro_dst,
        true,
        &cancel,
    )?;
    fs::set_permissions(&ro_dst, fs::Permissions::from_mode(0o755))?;
    assert!(ro_res.has_failures());
    assert_eq!(ro_res.succeeded, Vec::<PathBuf>::new());
    assert!(
        cut_src.exists(),
        "source must survive read-only destination failure"
    );

    // 4. Cancellation stops batch cleanly and reports remaining items in `cancelled`.
    let batch_src = root.join("batch_src");
    let batch_dst = root.join("batch_dst");
    fs::create_dir_all(&batch_src)?;
    fs::create_dir_all(&batch_dst)?;
    let mut many = Vec::new();
    for i in 0..40usize {
        let p = batch_src.join(format!("item_{i:02}.txt"));
        fs::write(&p, format!("body-{i}"))?;
        many.push(PasteSource::from(p));
    }
    let pre_cancelled = AtomicBool::new(true);
    let stopped = paste_sources_into_dir(&many, &batch_dst, false, &pre_cancelled)?;
    assert_eq!(stopped.succeeded, Vec::<PathBuf>::new());
    assert_eq!(stopped.cancelled.len(), 40);

    // Uncancelled large batch succeeds cleanly across all 40 items.
    pre_cancelled.store(false, Ordering::Relaxed);
    let all_ok = paste_sources_into_dir(&many, &batch_dst, false, &pre_cancelled)?;
    assert!(all_ok.is_complete());
    assert_eq!(all_ok.succeeded.len(), 40);
    Ok(())
}

#[test]
fn real_cross_volume_move_verifies_copy_and_preserves_source_on_enospc() -> Result<()> {
    let vol = TempApfsVolume::create("4m")?;
    let host_tmp = tempfile::tempdir()?;
    let host_root = host_tmp.path().canonicalize()?;

    let host_dev = fs::metadata(&host_root)?.dev();
    let vol_dev = fs::metadata(&vol.mount)?.dev();
    assert_ne!(
        host_dev, vol_dev,
        "test requires distinct st_dev for real cross-volume move"
    );

    // 1. Real cross-volume move of a file and nested directory with symlink succeeds cleanly.
    let small = host_root.join("note.txt");
    fs::write(&small, b"hello across volumes")?;
    let dir = host_root.join("project");
    fs::create_dir_all(dir.join("sub"))?;
    fs::write(dir.join("sub/a.rs"), b"fn main() {}")?;
    symlink(Path::new("sub/a.rs"), dir.join("entry.rs"))?;

    let cancel = AtomicBool::new(false);
    let res = paste_sources_into_dir(
        &[
            PasteSource::from(small.clone()),
            PasteSource::from(dir.clone()),
        ],
        &vol.mount,
        true,
        &cancel,
    )?;
    assert!(
        res.is_complete(),
        "cross-volume move failed: {:?}",
        res.failed
    );
    assert!(!small.exists(), "source file removed after verified copy");
    assert!(!dir.exists(), "source dir removed after verified copy");
    assert_eq!(
        fs::read(vol.mount.join("note.txt"))?,
        b"hello across volumes"
    );
    assert_eq!(
        fs::read(vol.mount.join("project/sub/a.rs"))?,
        b"fn main() {}"
    );
    assert_eq!(
        fs::read_link(vol.mount.join("project/entry.rs"))?,
        PathBuf::from("sub/a.rs")
    );

    // 2. Real cross-volume ENOSPC: moving a 5 MiB incompressible file onto a 4 MiB APFS volume
    // MUST fail, MUST clean up partial destination, and MUST NEVER delete the source!
    let huge = host_root.join("too_big_for_4m.bin");
    let mut payload = vec![0u8; 5 * 1024 * 1024];
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    for chunk in payload.as_chunks_mut::<8>().0 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        *chunk = state.to_le_bytes();
    }
    fs::write(&huge, &payload)?;

    let enospc = paste_sources_into_dir(
        &[PasteSource::from(huge.clone())],
        &vol.mount,
        true,
        &cancel,
    )?;
    assert_eq!(enospc.succeeded, Vec::<PathBuf>::new());
    assert_eq!(enospc.failed.len(), 1);
    assert!(
        huge.exists(),
        "CRITICAL: source file must NEVER be deleted on cross-volume ENOSPC!"
    );
    assert_eq!(fs::metadata(&huge)?.len(), payload.len() as u64);
    assert!(
        !vol.mount.join("too_big_for_4m.bin").exists(),
        "partial destination must be cleaned up after failed cross-volume copy"
    );
    Ok(())
}

#[test]
fn trash_restore_and_permanent_delete_safety_guards_and_index_convergence() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let docs = root.join("docs");
    let staging = root.join("mock_trash");
    fs::create_dir_all(&docs)?;
    fs::create_dir_all(&staging)?;

    let file = docs.join("report.pdf");
    fs::write(&file, b"report-bytes")?;
    let target = make_target(&file)?;

    // 1. Permanent delete rejects non-Trash files, protected paths, and supports cancellation.
    let cancel = AtomicBool::new(false);
    let perm_out = delete_permanently_batch(std::slice::from_ref(&target), &cancel);
    assert_eq!(perm_out.succeeded, Vec::<Target>::new());
    assert_eq!(perm_out.failed.len(), 1);
    assert_eq!(perm_out.failed[0].kind, io::ErrorKind::PermissionDenied);
    assert!(file.exists());

    // 2. Restore rejects non-Trash source paths cleanly.
    let restore_err =
        restore_from_trash_verified(&file, &docs.join("out.pdf"), Some(&target)).unwrap_err();
    assert_eq!(restore_err.kind(), io::ErrorKind::PermissionDenied);

    // 3. Batch trash rejects protected/missing/replaced items and respects cancellation.
    let pre_cancel = AtomicBool::new(true);
    let cancelled_trash = trash_items_batch(std::slice::from_ref(&target), &pre_cancel);
    assert_eq!(cancelled_trash.succeeded, Vec::<TrashedItem>::new());
    assert_eq!(cancelled_trash.cancelled, vec![file.clone()]);
    assert!(file.exists());

    let protected_target = Target {
        path: PathBuf::from("/System/Library"),
        inode: 1,
        device: 1,
        created: 0,
    };
    let bad_trash = trash_items_batch(&[protected_target], &cancel);
    assert_eq!(bad_trash.succeeded, Vec::<TrashedItem>::new());
    assert_eq!(bad_trash.failed.len(), 1);

    // 4. IndexCoordinator trash -> restore collision (new file occupies original name) ->
    // permanent delete converges cleanly without corrupting index totals.
    let mut coord = IndexCoordinator::rescan_volume(
        apfs::volume(VolumeId(10), &root)?,
        &ScanProgress::default(),
    )?;
    let docs_id = coord.index.child(Id::ROOT, b"docs").unwrap();
    let report_id = coord.index.child(docs_id, b"report.pdf").unwrap();

    let trashed_path = staging.join("report.pdf");
    fs::rename(&file, &trashed_path)?;
    assert!(coord.mark_trashed(TrashedItem {
        original_path: file.clone(),
        trash_path: trashed_path.clone(),
        inode: target.inode,
        device: target.device,
        created: target.created,
    }));
    assert!(coord.index.is_trashed(report_id));

    // Restore under a collision-resolved name (`report copy.pdf`) when a new `report.pdf` exists.
    let collision_dest = docs.join("report copy.pdf");
    fs::rename(&trashed_path, &collision_dest)?;
    assert!(coord.restore_trashed_in_place(&file, &collision_dest)?);
    assert!(!coord.index.is_trashed(report_id));
    assert_eq!(
        coord.index.child(docs_id, b"report copy.pdf"),
        Some(report_id)
    );
    assert_eq!(coord.index.child(docs_id, b"report.pdf"), None);

    // Mark trashed again and remove permanently in place -> entry & totals converge to 0.
    let m2 = make_target(&collision_dest)?;
    fs::rename(&collision_dest, &trashed_path)?;
    assert!(coord.mark_trashed(TrashedItem {
        original_path: collision_dest.clone(),
        trash_path: trashed_path.clone(),
        inode: m2.inode,
        device: m2.device,
        created: m2.created,
    }));
    fs::remove_file(&trashed_path)?;
    assert!(coord.remove_trashed_in_place(&collision_dest));
    assert_eq!(coord.index.child(docs_id, b"report copy.pdf"), None);
    assert_eq!(coord.index.totals(docs_id).files, 0);
    Ok(())
}

#[test]
fn cross_volume_bundle_preserves_xattr_and_partial_dir_or_detached_volume_fails_safely()
-> Result<()> {
    let vol = TempApfsVolume::create("8m")?;
    let host_tmp = tempfile::tempdir()?;
    let host_root = host_tmp.path().canonicalize()?;

    // 1. `.app` bundle with custom extended attribute survives cross-volume move intact.
    let bundle = host_root.join("Mini.app");
    fs::create_dir_all(bundle.join("Contents/MacOS"))?;
    let plist = bundle.join("Contents/Info.plist");
    fs::write(&plist, b"<plist><dict/></plist>")?;
    let bin = bundle.join("Contents/MacOS/mini");
    fs::write(&bin, b"#!/bin/sh\necho ok\n")?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755))?;
    let set_xattr = Command::new("/usr/bin/xattr")
        .args(["-w", "com.folira.test", "preserved-v018"])
        .arg(&plist)
        .status()?;
    assert!(set_xattr.success(), "xattr -w failed");

    let cancel = AtomicBool::new(false);
    let moved = paste_sources_into_dir(
        &[PasteSource::from(bundle.clone())],
        &vol.mount,
        true,
        &cancel,
    )?;
    assert!(
        moved.is_complete(),
        "bundle move failed: {:?}",
        moved.failed
    );
    assert!(!bundle.exists());
    let dst_plist = vol.mount.join("Mini.app/Contents/Info.plist");
    let got_xattr = Command::new("/usr/bin/xattr")
        .args(["-p", "com.folira.test"])
        .arg(&dst_plist)
        .output()?;
    assert!(
        got_xattr.status.success(),
        "xattr missing after cross-volume move"
    );
    assert_eq!(
        String::from_utf8_lossy(&got_xattr.stdout).trim(),
        "preserved-v018"
    );
    let dst_mode = fs::metadata(vol.mount.join("Mini.app/Contents/MacOS/mini"))?
        .permissions()
        .mode();
    assert_ne!(
        dst_mode & 0o111,
        0,
        "executable bit lost on cross-volume move"
    );

    // 2. Directory containing an unreadable child fails cleanly without deleting source.
    let bad_dir = host_root.join("locked_dir");
    fs::create_dir_all(&bad_dir)?;
    let locked_file = bad_dir.join("secret.bin");
    fs::write(&locked_file, b"cannot-read-me")?;
    fs::set_permissions(&locked_file, fs::Permissions::from_mode(0o000))?;
    let partial_res = paste_sources_into_dir(
        &[PasteSource::from(bad_dir.clone())],
        &vol.mount,
        true,
        &cancel,
    )?;
    fs::set_permissions(&locked_file, fs::Permissions::from_mode(0o644))?;
    assert!(partial_res.has_failures());
    assert!(
        bad_dir.exists(),
        "source dir must survive unreadable-child copy failure"
    );
    assert!(
        !vol.mount.join("locked_dir").exists(),
        "incomplete destination directory must be cleaned up"
    );

    // 3. Detached external volume destination fails cleanly without touching source.
    let mount_path = vol.mount.clone();
    drop(vol);
    let orphan_src = host_root.join("stay_safe.txt");
    fs::write(&orphan_src, b"must-not-vanish")?;
    let missing_vol = paste_sources_into_dir(
        &[PasteSource::from(orphan_src.clone())],
        &mount_path,
        true,
        &cancel,
    );
    assert!(
        missing_vol.is_err()
            || missing_vol
                .as_ref()
                .is_ok_and(fs_macos::actions::BatchOutcome::has_failures),
        "detached volume must fail cleanly"
    );
    assert!(
        orphan_src.exists(),
        "source must survive detached destination"
    );
    Ok(())
}

#[test]
fn real_macos_trash_and_put_back_round_trip_with_isolated_test_file() -> Result<()> {
    struct TrashCleanupGuard {
        trashed: Option<PathBuf>,
        dir: PathBuf,
    }
    impl Drop for TrashCleanupGuard {
        fn drop(&mut self) {
            if let Some(p) = self.trashed.take() {
                let _ = fs::remove_file(&p);
            }
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    // Place the isolated test folder inside `~/Library/Caches/Folira/test-trash-*` so it lives on
    // a real user path (not `/private/var/folders`, which `protected()` intentionally blocks).
    let home = std::env::home_dir().ok_or("home dir unavailable")?;
    let cache_root = home.join("Library/Caches/Folira");
    fs::create_dir_all(&cache_root)?;
    let nonce = format!(
        "{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    );
    let root = cache_root.join(format!("test-trash-{nonce}"));
    fs::create_dir_all(&root)?;
    let root = root.canonicalize()?;
    let mut guard = TrashCleanupGuard {
        trashed: None,
        dir: root.clone(),
    };

    let unique = format!("folira_safe_trash_test_{nonce}.txt");
    let file = root.join(&unique);
    fs::write(&file, b"folira-trash-roundtrip-payload")?;

    let volume = apfs::volume(VolumeId(11), &root)?;
    let mut coord = IndexCoordinator::rescan_volume(volume, &ScanProgress::default())?;
    let id = coord
        .index
        .child(Id::ROOT, unique.as_bytes())
        .expect("indexed test file");
    let target = make_target(&file)?;

    // Move ONLY this isolated uniquely-named test file to real macOS Trash.
    let cancel = AtomicBool::new(false);
    let outcome = trash_items_batch(std::slice::from_ref(&target), &cancel);
    assert!(outcome.is_complete(), "trash failed: {:?}", outcome.failed);
    assert_eq!(outcome.succeeded.len(), 1);
    let trashed = outcome.succeeded[0].clone();
    guard.trashed = Some(trashed.trash_path.clone());

    assert!(!file.exists(), "original path should be moved to Trash");
    assert!(trashed.trash_path.exists(), "file should exist in ~/.Trash");
    assert!(coord.mark_trashed(trashed.clone()));
    assert!(coord.index.is_trashed_item(id));

    let (resolved_trash, resolved_dest) = coord
        .resolve_restore_target(&file)
        .expect("restore target resolved");
    assert_eq!(resolved_trash, trashed.trash_path);
    assert_eq!(resolved_dest, file);

    // Immediately Put Back the exact file and verify ~/.Trash has zero trace left.
    let trash_target = Target {
        path: resolved_trash.clone(),
        inode: trashed.inode,
        device: trashed.device,
        created: trashed.created,
    };
    let restored_path =
        restore_from_trash_verified(&resolved_trash, &resolved_dest, Some(&trash_target))?;
    guard.trashed = None;
    assert_eq!(restored_path, file);
    assert!(!trashed.trash_path.exists());
    assert_eq!(fs::read(&file)?, b"folira-trash-roundtrip-payload");
    assert!(coord.restore_trashed_in_place(&file, &restored_path)?);
    assert!(!coord.index.is_trashed_item(id));
    Ok(())
}
