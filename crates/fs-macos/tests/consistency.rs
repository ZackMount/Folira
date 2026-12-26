#![forbid(unsafe_code)]
//! F018-07 real macOS filesystem consistency tests: drives real `FSEvents`, `IndexCoordinator`
//! incremental maintenance, exclusions, gap repair, and snapshot checkpoint/reload inside isolated
//! `tempfile` directories and verifies full structural, metadata, hardlink, rollup, extension, and
//! sorted-view equality against an independent fresh `scanner::scan`.

use fs_events::RawFsEvent;
use fs_index::{
    EntryFlags as F, EntryId as Id, Totals, Volume, VolumeId, VolumeIndex,
    sort::{SortColumn, SortOrder},
};
use fs_macos::{
    apfs::{self, AccessScope},
    coordinator::{IndexCoordinator, Ready, State},
    scanner::{ScanProgress, scan},
};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::symlink,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Debug, PartialEq, Eq)]
struct EntrySnapshot {
    is_dir: bool,
    is_symlink: bool,
    is_hidden: bool,
    inode: u64,
    logical: u64,
    /// Exact `mtime` for files & symlinks (macOS `FileEvents` notifies changed child paths
    /// rather than parent directory mtime, so directory mtime is omitted here).
    file_modified: Option<i64>,
    created: Option<i64>,
    dir_totals: Option<Totals>,
}

fn snapshot_tree(index: &VolumeIndex) -> BTreeMap<Vec<u8>, EntrySnapshot> {
    let mut out = BTreeMap::new();
    let mut buf = Vec::new();
    for id in index.ids() {
        buf.clear();
        index.write_path(id, false, &mut buf);
        let flags = index.flags(id);
        let is_dir = flags.contains(F::IS_DIR);
        out.insert(
            buf.clone(),
            EntrySnapshot {
                is_dir,
                is_symlink: flags.contains(F::IS_SYMLINK),
                is_hidden: flags.contains(F::IS_HIDDEN),
                inode: index.metadata(id).inode,
                logical: index.logical(id),
                file_modified: (!is_dir).then(|| index.modified(id)),
                created: index.created(id),
                dir_totals: is_dir.then(|| index.totals(id)),
            },
        );
    }
    out
}

fn hardlink_alloc_groups(index: &VolumeIndex) -> BTreeMap<u64, u64> {
    let mut out = BTreeMap::new();
    for id in index.ids() {
        if !index.is_dir(id) {
            *out.entry(index.metadata(id).inode).or_insert(0) += index.allocated(id);
        }
    }
    out
}

fn extension_map(index: &VolumeIndex) -> BTreeMap<Vec<u8>, Totals> {
    let mut out = BTreeMap::new();
    for (i, stats) in index.extension_stats().iter().enumerate() {
        if stats.files > 0 {
            out.insert(index.extension(i as u32).to_vec(), *stats);
        }
    }
    out
}

fn assert_sorts_consistent(index: &VolumeIndex, phase: &str) {
    for col in [
        SortColumn::Name,
        SortColumn::Path,
        SortColumn::LogicalSize,
        SortColumn::AllocSize,
        SortColumn::Modified,
        SortColumn::Created,
        SortColumn::Extension,
    ] {
        let mut cold: Vec<Id> = index.ids().collect();
        index.sort_ids(&mut cold, col);
        let cached = index.sorted(col, SortOrder::Asc);
        assert_eq!(
            cached.shared().as_slice(),
            cold.as_slice(),
            "phase={phase} cached vs cold sort mismatch for {col:?}"
        );
    }
}

fn assert_matches_fresh(actual: &VolumeIndex, fresh: &VolumeIndex, phase: &str) {
    assert_eq!(
        actual.count(),
        fresh.count(),
        "phase={phase} entry count mismatch"
    );
    assert_eq!(
        snapshot_tree(actual),
        snapshot_tree(fresh),
        "phase={phase} entry tree/metadata/rollup mismatch"
    );
    assert_eq!(
        hardlink_alloc_groups(actual),
        hardlink_alloc_groups(fresh),
        "phase={phase} hardlink physical allocation group mismatch"
    );
    assert_eq!(
        extension_map(actual),
        extension_map(fresh),
        "phase={phase} extension stats mismatch"
    );
    assert_sorts_consistent(actual, phase);
}

fn wait_until(
    coord: &mut IndexCoordinator,
    cond: impl Fn(&IndexCoordinator) -> bool,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(12);
    while !cond(coord) {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() || !coord.pump(rem)? {
            return Err(format!(
                "timed out waiting for FSEvents convergence; state={:?} count={}",
                coord.state,
                coord.index.count()
            )
            .into());
        }
    }
    // Drain any immediately queued follow-up events so assertions run against a settled state.
    while coord.pending() {
        let _ = coord.pump(Duration::from_millis(50))?;
    }
    Ok(())
}

fn assert_live_matches_scan(
    coord: &mut IndexCoordinator,
    volume: &Volume,
    phase: &str,
) -> Result<()> {
    let fresh = scan(volume.clone(), &ScanProgress::default())?;
    assert_eq!(
        fresh.errors.len(),
        0,
        "fresh scan errors: {:?}",
        fresh.errors
    );
    let expected_tree = snapshot_tree(&fresh.index);
    if let Err(err) = wait_until(coord, |c| {
        c.state == State::Live && snapshot_tree(&c.index) == expected_tree
    }) {
        assert_eq!(
            snapshot_tree(&coord.index),
            expected_tree,
            "phase={phase} did not converge ({err})"
        );
        return Err(err);
    }
    // Re-scan once settled so timestamps/inodes are compared against exact post-convergence disk.
    let settled_fresh = scan(volume.clone(), &ScanProgress::default())?;
    assert_matches_fresh(&coord.index, &settled_fresh.index, phase);
    Ok(())
}

fn warm_all_sorts(index: &VolumeIndex) {
    for col in [
        SortColumn::Name,
        SortColumn::Path,
        SortColumn::LogicalSize,
        SortColumn::AllocSize,
        SortColumn::Modified,
        SortColumn::Created,
        SortColumn::Extension,
    ] {
        let _ = index.sorted(col, SortOrder::Asc);
    }
}

fn run_hardlink_and_symlink_phase(
    coord: &mut IndexCoordinator,
    volume: &Volume,
    root: &Path,
) -> Result<()> {
    let hl_a = root.join("hl_owner.bin");
    let hl_b = root.join("hl_peer1.bin");
    let hl_c = root.join("hl_peer2.bin");
    fs::write(&hl_a, vec![0xAB; 16_384])?;
    fs::hard_link(&hl_a, &hl_b)?;
    fs::hard_link(&hl_a, &hl_c)?;
    assert_live_matches_scan(coord, volume, "hardlinks_created")?;

    // Grow hardlinked inode and verify physical allocation is counted once.
    fs::write(&hl_b, vec![0xCD; 24_576])?;
    assert_live_matches_scan(coord, volume, "hardlinks_updated")?;

    // Remove first owner -> physical allocation transfers cleanly to surviving peer.
    fs::remove_file(&hl_a)?;
    assert_live_matches_scan(coord, volume, "hardlink_owner_removed")?;

    fs::remove_file(&hl_b)?;
    fs::remove_file(&hl_c)?;
    assert_live_matches_scan(coord, volume, "hardlinks_all_removed")?;

    // Valid and broken symlinks: create, rename, remove.
    let target = root.join("link_target.txt");
    fs::write(&target, b"target-data")?;
    let valid_link = root.join("sym_valid");
    let broken_link = root.join("sym_broken");
    symlink(&target, &valid_link)?;
    symlink(root.join("missing_target"), &broken_link)?;
    assert_live_matches_scan(coord, volume, "symlinks_created")?;

    let renamed_link = root.join("sym_valid_renamed");
    fs::rename(&valid_link, &renamed_link)?;
    fs::remove_file(&broken_link)?;
    assert_live_matches_scan(coord, volume, "symlinks_renamed_removed")?;
    Ok(())
}

#[test]
fn incremental_fsevents_matches_fresh_rescan_across_real_fs_operations() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?.join("watched");
    fs::create_dir_all(&root)?;
    let snap = tmp.path().join("cons.idx");
    let volume = apfs::volume(VolumeId(1), &root)?;

    let mut coord = IndexCoordinator::open(volume.clone(), &snap, &ScanProgress::default())?;
    warm_all_sorts(&coord.index);

    // Phase 1: creates (files, dirs, Unicode NFC/NFD, dotfiles).
    let dir_a = root.join("Alpha");
    let dir_b = root.join("Beta");
    fs::create_dir_all(dir_a.join("nested"))?;
    fs::create_dir_all(&dir_b)?;
    fs::write(dir_a.join("Cafe\u{0301}.pdf"), b"nfd-cafe")?;
    fs::write(dir_a.join(".hidden_cfg"), b"secret=1")?;
    fs::write(dir_a.join("nested/deep.rs"), b"fn deep() {}")?;
    assert_live_matches_scan(&mut coord, &volume, "phase1_creates")?;

    // Phase 2: content edits, truncate, and sparse file `set_len`.
    fs::write(
        dir_a.join("nested/deep.rs"),
        b"fn deep() { println!(\"edited\"); }",
    )?;
    let sparse = dir_b.join("sparse.img");
    let f = fs::File::create(&sparse)?;
    f.set_len(2 * 1024 * 1024)?;
    drop(f);
    assert_live_matches_scan(&mut coord, &volume, "phase2_edits_sparse")?;

    // Phase 3: file rename, dir rename, cross-dir move, subtree move.
    fs::rename(
        dir_a.join("nested/deep.rs"),
        dir_a.join("nested/renamed.rs"),
    )?;
    let dir_a_renamed = root.join("Alpha_Renamed");
    fs::rename(&dir_a, &dir_a_renamed)?;
    fs::rename(dir_a_renamed.join("nested"), dir_b.join("moved_subtree"))?;
    assert_live_matches_scan(&mut coord, &volume, "phase3_renames_moves")?;

    // Phase 4: delete + recreate same filename (different inode & birthtime).
    let recreated = dir_b.join("recreate.log");
    fs::write(&recreated, b"v1")?;
    assert_live_matches_scan(&mut coord, &volume, "phase4_pre_recreate")?;
    fs::remove_file(&recreated)?;
    fs::write(&recreated, b"v2-longer-content")?;
    assert_live_matches_scan(&mut coord, &volume, "phase4_post_recreate")?;

    // Phase 5: hardlinks & symlinks.
    run_hardlink_and_symlink_phase(&mut coord, &volume, &root)?;

    // Phase 6: rapid nested bulk burst (create 48, edit 16, move 8, delete 20).
    let burst = root.join("burst");
    for d in 0..4usize {
        fs::create_dir_all(burst.join(format!("sub_{d}")))?;
        for f_idx in 0..12usize {
            fs::write(
                burst.join(format!("sub_{d}/f_{f_idx:02}.txt")),
                format!("payload-{d}-{f_idx}"),
            )?;
        }
    }
    for d in 0..4usize {
        for f_idx in 0..4usize {
            fs::write(
                burst.join(format!("sub_{d}/f_{f_idx:02}.txt")),
                format!("edited-longer-{d}-{f_idx}"),
            )?;
        }
        fs::rename(
            burst.join(format!("sub_{d}/f_04.txt")),
            burst.join(format!("sub_{d}/moved_04.txt")),
        )?;
        fs::rename(
            burst.join(format!("sub_{d}/f_05.txt")),
            burst.join(format!("sub_{d}/moved_05.txt")),
        )?;
        for f_idx in 6..11usize {
            fs::remove_file(burst.join(format!("sub_{d}/f_{f_idx:02}.txt")))?;
        }
    }
    assert_live_matches_scan(&mut coord, &volume, "phase6_bulk_burst")?;
    Ok(())
}

fn finish_repairs(
    coord: &mut IndexCoordinator,
    repairs: Vec<fs_macos::coordinator::Repair>,
) -> Result<()> {
    for repair in repairs {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut stream = repair.start(Arc::new(move || {
            let _ = tx.send(());
        }))?;
        loop {
            match stream.ready() {
                Ready::Waiting => rx.recv_timeout(Duration::from_secs(5))?,
                Ready::Finished => break,
                Ready::Slice => {
                    if stream.commit(coord)? {
                        stream.advance();
                    }
                }
            }
        }
        stream.finish()?;
    }
    Ok(())
}

#[test]
fn exclusions_gap_repair_and_snapshot_reload_match_fresh_rescan() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?.join("watched");
    let keep = root.join("keep");
    let skip = root.join("skip_me");
    fs::create_dir_all(&keep)?;
    fs::create_dir_all(skip.join("deep"))?;
    fs::write(keep.join("a.txt"), b"keep-a")?;
    fs::write(skip.join("deep/b.log"), b"skip-b")?;

    let snap = tmp.path().join("excl.idx");
    let volume = apfs::volume(VolumeId(2), &root)?;
    let mut coord = IndexCoordinator::open(volume.clone(), &snap, &ScanProgress::default())?;
    warm_all_sorts(&coord.index);

    // 1. Dynamically exclude `skip_me` -> pruned subtree matches fresh excluded scan.
    let delta_add =
        coord.update_exclusions(std::slice::from_ref(&skip), &AccessScope::default())?;
    finish_repairs(&mut coord, delta_add.repairs)?;
    let fresh_excl = IndexCoordinator::configured(
        volume.clone(),
        None,
        &ScanProgress::default(),
        None,
        std::slice::from_ref(&skip),
    )?;
    assert_matches_fresh(&coord.index, &fresh_excl.index, "exclusion_added");

    // 2. Remove exclusion -> repair restores `skip_me` and matches full fresh scan.
    let delta_rm = coord.update_exclusions(&[], &AccessScope::default())?;
    finish_repairs(&mut coord, delta_rm.repairs)?;
    let fresh_all = scan(volume.clone(), &ScanProgress::default())?;
    assert_matches_fresh(&coord.index, &fresh_all.index, "exclusion_removed");

    // 3. Forced FSEvents MustScanSubDirs gap repair after deep offline mutations.
    fs::write(skip.join("deep/c.rs"), b"pub fn repaired() {}")?;
    fs::remove_file(skip.join("deep/b.log"))?;
    let fid = coord.index.last_fsevent_id;
    coord.apply(&[RawFsEvent {
        id: fid,
        flags: 0x1 | 0x2, // MustScanSubDirs | UserDropped
        path: skip.clone(),
    }])?;
    let fresh_gap = scan(volume.clone(), &ScanProgress::default())?;
    assert_matches_fresh(&coord.index, &fresh_gap.index, "forced_gap_repair");

    // 4. Snapshot checkpoint -> close -> offline disk edits -> reopen replays history cleanly.
    coord.checkpoint(&snap)?;
    drop(coord);

    fs::write(keep.join("offline_new.md"), b"# created while closed")?;
    fs::rename(keep.join("a.txt"), keep.join("a_renamed.txt"))?;

    let mut reopened = IndexCoordinator::open(volume.clone(), &snap, &ScanProgress::default())?;
    assert!(reopened.discarded.is_none());
    assert_live_matches_scan(&mut reopened, &volume, "snapshot_reload_and_replay")?;
    Ok(())
}

#[test]
fn regression_dir_rename_and_child_subtree_move_with_zero_spurious_normal_repairs() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?.join("reg_dir_move");
    let alpha = root.join("Alpha");
    let beta = root.join("Beta");
    fs::create_dir_all(alpha.join("nested"))?;
    fs::create_dir_all(&beta)?;
    fs::write(alpha.join("nested/payload.txt"), b"hello-nested")?;
    fs::write(beta.join("sibling.txt"), b"sibling-data")?;

    let volume = apfs::volume(VolumeId(30), &root)?;
    let mut coord = IndexCoordinator::rescan_volume(volume.clone(), &ScanProgress::default())?;

    // 1. Normal same-directory file rename MUST produce 0 directory repairs.
    let old_file = beta.join("sibling.txt");
    let new_file = beta.join("sibling_renamed.txt");
    fs::rename(&old_file, &new_file)?;
    let fid = coord.index.last_fsevent_id + 1;
    let normal_batch = vec![
        RawFsEvent {
            id: fid,
            flags: 0x1_0800,
            path: old_file,
        },
        RawFsEvent {
            id: fid + 1,
            flags: 0x1_0800,
            path: new_file,
        },
    ];
    let probes = coord.plan(&normal_batch);
    let obs = probes
        .into_iter()
        .map(fs_macos::coordinator::Probe::inspect)
        .collect::<std::io::Result<Vec<_>>>()?;
    let repairs = coord.commit(obs)?;
    assert!(
        repairs.is_empty(),
        "normal paired file rename must trigger 0 repairs, got {}",
        repairs.len()
    );
    let fresh1 = scan(volume.clone(), &ScanProgress::default())?;
    assert_matches_fresh(&coord.index, &fresh1.index, "normal_rename");

    // 2. Same-batch directory rename (`Alpha -> Alpha_Renamed`) AND child subtree move out
    // (`Alpha_Renamed/nested -> Beta/moved_subtree`) must leave 0 ghost directories or dup inodes.
    let alpha_renamed = root.join("Alpha_Renamed");
    let moved_subtree = beta.join("moved_subtree");
    fs::rename(&alpha, &alpha_renamed)?;
    fs::rename(alpha_renamed.join("nested"), &moved_subtree)?;
    let fid2 = fid + 10;
    let batch = vec![
        RawFsEvent {
            id: fid2,
            flags: 0x2_0800,
            path: alpha,
        },
        RawFsEvent {
            id: fid2 + 1,
            flags: 0x2_0800,
            path: alpha_renamed.clone(),
        },
        RawFsEvent {
            id: fid2 + 2,
            flags: 0x2_0800,
            path: alpha_renamed.join("nested"),
        },
        RawFsEvent {
            id: fid2 + 3,
            flags: 0x2_0800,
            path: moved_subtree,
        },
    ];
    coord.apply(&batch)?;
    let fresh2 = scan(volume, &ScanProgress::default())?;
    assert_matches_fresh(
        &coord.index,
        &fresh2.index,
        "same_batch_dir_rename_child_move",
    );
    Ok(())
}

#[test]
fn staged_directory_publish_reconciles_writes_reported_under_the_old_name() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let staging = root.join("working");
    let published = root.join("published");
    fs::create_dir_all(staging.join("nested"))?;
    fs::write(staging.join("keep"), b"stable")?;
    fs::write(staging.join("obsolete"), b"obsolete")?;
    fs::write(staging.join("nested/output"), b"old")?;
    let volume = apfs::volume(VolumeId(32), &root)?;
    let mut coord = IndexCoordinator::rescan_volume(volume.clone(), &ScanProgress::default())?;
    let dir = coord.index.child(Id::ROOT, b"working").unwrap();
    let kept = coord.index.child(dir, b"keep").unwrap();
    fs::remove_file(staging.join("obsolete"))?;
    fs::write(staging.join("nested/output"), b"new payload")?;
    for n in 0..64 {
        fs::write(staging.join(format!("part-{n}")), [b'x'; 64])?;
    }
    fs::hard_link(staging.join("part-0"), staging.join("nested/link"))?;
    fs::rename(&staging, &published)?;

    // By the time FSEvents reports the old child path, probing it returns ENOENT.
    let id = coord.index.last_fsevent_id + 1;
    let batch = [
        RawFsEvent {
            id,
            flags: 0x1_0100,
            path: staging.join("part-0"),
        },
        RawFsEvent {
            id: id + 1,
            flags: 0x2_0800,
            path: staging,
        },
        RawFsEvent {
            id: id + 2,
            flags: 0x2_0800,
            path: published.clone(),
        },
    ];
    let observations = coord
        .plan(&batch)
        .into_iter()
        .map(fs_macos::coordinator::Probe::inspect)
        .collect::<std::io::Result<Vec<_>>>()?;
    let repairs = coord.commit(observations)?;
    assert_eq!(repairs.len(), 1);
    assert_eq!(repairs[0].path, published);
    finish_repairs(&mut coord, repairs)?;
    while coord.finish_events() {}
    assert_eq!(coord.index.child(Id::ROOT, b"published"), Some(dir));
    assert_eq!(coord.index.child(dir, b"keep"), Some(kept));
    assert_eq!(coord.index.child(Id::ROOT, b"working"), None);
    let fresh = scan(volume, &ScanProgress::default())?;
    assert_matches_fresh(&coord.index, &fresh.index, "directory_publish");
    let event = coord.events().back().unwrap();
    assert_eq!(event.path, published);
    assert_eq!(
        event.size_delta(),
        Some(i128::from(coord.index.logical(dir)))
    );
    Ok(())
}

#[test]
fn directory_publish_preserves_the_next_build_at_the_reused_staging_path() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let staging = root.join("staging");
    let published = root.join("published");
    fs::create_dir(&staging)?;
    fs::write(staging.join("first"), b"A")?;
    let volume = apfs::volume(VolumeId(33), &root)?;
    let mut coord = IndexCoordinator::rescan_volume(volume.clone(), &ScanProgress::default())?;
    fs::rename(&staging, &published)?;
    fs::create_dir(&staging)?;
    fs::write(staging.join("second"), b"BB")?;
    let id = coord.index.last_fsevent_id + 1;
    coord.apply(&[
        RawFsEvent {
            id,
            flags: 0x2_0900,
            path: staging,
        },
        RawFsEvent {
            id: id + 1,
            flags: 0x2_0800,
            path: published,
        },
    ])?;
    let fresh = scan(volume, &ScanProgress::default())?;
    assert_matches_fresh(&coord.index, &fresh.index, "reused_staging");
    Ok(())
}

#[test]
fn regression_simultaneous_hardlink_unlink_and_ownership_transfer_without_spurious_events()
-> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?.join("reg_hardlinks");
    fs::create_dir_all(&root)?;
    let p1 = root.join("hl_1.bin");
    let p2 = root.join("hl_2.bin");
    let p3 = root.join("hl_3.bin");
    fs::write(&p1, vec![b'H'; 12_288])?;
    fs::hard_link(&p1, &p2)?;
    fs::hard_link(&p1, &p3)?;

    let volume = apfs::volume(VolumeId(31), &root)?;
    let mut coord = IndexCoordinator::rescan_volume(volume.clone(), &ScanProgress::default())?;
    let _ = coord.take_events();
    let expected_alloc = coord.index.totals(Id::ROOT).allocated;
    assert!(expected_alloc > 0);

    // 1. Unlink 1 of 3 hardlinks: allocated byte ownership transfers cleanly, and surviving peers
    // emit ZERO spurious LiveEvents.
    fs::remove_file(&p1)?;
    let fid = coord.index.last_fsevent_id + 1;
    coord.apply(&[RawFsEvent {
        id: fid,
        flags: 0x1_0200,
        path: p1,
    }])?;
    let (events, _) = coord.take_events();
    assert_eq!(
        events.len(),
        1,
        "surviving hardlink peers must not emit spurious LiveEvents: {events:?}"
    );
    assert_eq!(
        coord.index.totals(Id::ROOT).allocated,
        expected_alloc,
        "byte ownership must transfer to surviving hardlink"
    );
    let fresh1 = scan(volume.clone(), &ScanProgress::default())?;
    assert_matches_fresh(&coord.index, &fresh1.index, "hardlink_1_of_3_unlinked");

    // 2. Unlink BOTH remaining hardlinks simultaneously while simulating `fseventsd` coalescing
    // (dropping the event for `p3`): peer probe reconciles both and zeroes root allocated bytes.
    fs::remove_file(&p2)?;
    fs::remove_file(&p3)?;
    coord.apply(&[RawFsEvent {
        id: fid + 1,
        flags: 0x1_0200,
        path: p2,
    }])?;
    assert_eq!(coord.index.totals(Id::ROOT).allocated, 0);
    assert_eq!(coord.index.totals(Id::ROOT).files, 0);
    let fresh2 = scan(volume, &ScanProgress::default())?;
    assert_matches_fresh(
        &coord.index,
        &fresh2.index,
        "hardlink_coalesced_full_unlink",
    );
    Ok(())
}

#[test]
fn legacy_aefs0003_snapshot_triggers_clean_rescan_matching_fresh_v018() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?.join("upgrade_vol");
    fs::create_dir_all(root.join("Café"))?;
    fs::write(root.join("Café/naïve.txt"), b"unicode-nfc")?;
    fs::write(root.join(".hidden_cfg"), b"secret")?;

    let snap = tmp.path().join("legacy_v3.idx");
    let mut legacy_header = [0u8; 64];
    legacy_header[..8].copy_from_slice(b"AEFS0003");
    legacy_header[8..12].copy_from_slice(&3u32.to_le_bytes());
    fs::write(&snap, legacy_header)?;

    let volume = apfs::volume(VolumeId(32), &root)?;
    let coord = IndexCoordinator::open(volume.clone(), &snap, &ScanProgress::default())?;
    assert!(
        coord
            .discarded
            .as_deref()
            .is_some_and(|why| why.contains("unsupported snapshot version 3")),
        "expected VersionMismatch(3) discard reason, got {:?}",
        coord.discarded
    );
    let fresh = scan(volume.clone(), &ScanProgress::default())?;
    assert_matches_fresh(&coord.index, &fresh.index, "legacy_v3_auto_rescan");

    // Re-checkpointing writes v4 AEFS0004 which reloads cleanly with discarded == None.
    coord.checkpoint(&snap)?;
    let hdr = fs::read(&snap)?;
    assert_eq!(&hdr[..8], b"AEFS0004");
    let reopened = IndexCoordinator::open(volume, &snap, &ScanProgress::default())?;
    assert!(reopened.discarded.is_none());
    assert_matches_fresh(&reopened.index, &fresh.index, "reopened_v4_after_upgrade");
    Ok(())
}

#[test]
fn journal_creation_and_removal_retain_wide_extension_ids() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let volume = apfs::volume(VolumeId(32), &root)?;
    let mut coord = IndexCoordinator::rescan_volume(volume, &ScanProgress::default())?;
    // Seed the dictionary in memory. Only the file under observation needs to exist.
    for i in 1..=u16::MAX {
        coord.index.append_scanned(
            Id::ROOT,
            format!("cache.{i}").as_bytes(),
            fs_index::Metadata::default(),
        )?;
    }
    coord.index.finish_build();
    let path = root.join("main.swift");
    fs::write(&path, b"test")?;
    let fid = coord.index.last_fsevent_id + 1;
    coord.apply(&[RawFsEvent {
        id: fid,
        flags: 0x1_0100,
        path: path.clone(),
    }])?;
    let slot = coord.index.extension_id(b"swift").unwrap();
    assert!(slot > u32::from(u16::MAX));
    fs::remove_file(&path)?;
    coord.apply(&[RawFsEvent {
        id: fid + 1,
        flags: 0x1_0200,
        path: path.clone(),
    }])?;
    let (events, lost) = coord.take_events();
    assert_eq!(lost, 0);
    let changes = events
        .into_iter()
        .filter(|e| e.path == path)
        .map(|event| {
            let fs_events::Origin::Journal {
                ext_id,
                before,
                after,
                ..
            } = event.origin
            else {
                unreachable!()
            };
            (ext_id, before, after)
        })
        .collect::<Vec<_>>();
    assert_eq!(changes, [(slot, None, Some(4)), (slot, Some(4), None)]);
    Ok(())
}
