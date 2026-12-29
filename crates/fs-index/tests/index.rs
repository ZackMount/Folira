#![forbid(unsafe_code)]
use fs_index::{
    EntryFlags as F, EntryId as Id, Metadata, Totals, Volume, VolumeId, VolumeIndex,
    snapshot::SnapshotError,
    sort::{SortColumn as Col, SortOrder as Order},
};
use std::fs;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn volume() -> Volume {
    Volume {
        id: VolumeId(1),
        mount: "/测试".into(),
        name: "test".into(),
        uuid: "test".into(),
    }
}
fn item(inode: u64, flags: F) -> Metadata {
    Metadata {
        inode,
        flags,
        logical: inode,
        allocated: 4096,
        modified: inode.cast_signed() - 50,
        created: -10,
    }
}
fn check(v: &VolumeIndex) {
    let mut expected = vec![Totals::default(); v.slots()];
    let mut stats = vec![Totals::default(); v.extension_stats().len()];
    for n in v.ids() {
        let dir = v.is_dir(n);
        let (logical, allocated) = if dir {
            (0, 0)
        } else {
            (v.logical(n), v.allocated(n))
        };
        if !dir {
            let s = &mut stats[v.ext(n) as usize];
            s.logical += logical;
            s.allocated += allocated;
            s.files += 1;
        }
        let mut parent = v.parent(n);
        while parent != Id::NONE {
            let t = &mut expected[parent.0 as usize];
            t.logical += logical;
            t.allocated += allocated;
            t.files += u32::from(!dir);
            t.dirs += u32::from(dir);
            parent = v.parent(parent);
        }
    }
    for n in v.ids().filter(|&n| v.is_dir(n)) {
        assert_eq!(v.totals(n), expected[n.0 as usize]);
        for child in v.children(n) {
            assert_eq!(v.parent(child), n);
        }
    }
    assert_eq!(stats, v.extension_stats());
}
#[test]
fn changes_match_independent_ancestor_walk() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let left = v.insert(Id::ROOT, b"a", item(2, F::IS_DIR))?;
    let right = v.insert(Id::ROOT, b"b", item(3, F::IS_DIR))?;
    let sub = v.insert(left, b"sub", item(4, F::IS_DIR))?;
    let first = v.insert(sub, "İ.TXT".as_bytes(), item(5, F::MULTILINK))?;
    assert_eq!(v.lower(first), "i\u{307}.txt".as_bytes());
    let other = v.insert(right, b"alias.bin", item(5, F::MULTILINK))?;
    assert_eq!(v.allocated(other), 0);
    check(&v);
    v.update(
        first,
        Metadata {
            logical: 8000,
            allocated: 8192,
            ..item(5, F::MULTILINK)
        },
    );
    assert_eq!(v.logical(other), 8000);
    check(&v);
    v.move_entry(other, left, b"alias.pdf")?;
    check(&v);
    v.move_entry(sub, right, b"moved")?;
    check(&v);
    assert!(v.move_entry(right, sub, b"cycle").is_err());
    v.remove(right);
    assert_eq!(v.allocated(other), 8192);
    check(&v);
    let cloud = v.insert(left, b"cloud", item(7, F::IS_DATALESS))?;
    assert_eq!(v.allocated(cloud), 0);
    check(&v);
    v.rebuild_rollups();
    check(&v);
    Ok(())
}
#[test]
fn interleaved_snapshot_rollups_preserve_newer_parents_unicode_and_link_charges() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("interleaved.idx");
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let mut dirs = Vec::new();
    for i in 0..109 {
        dirs.push(v.append_scanned(
            Id::ROOT,
            format!("project{i}").as_bytes(),
            item(i + 2, F::IS_DIR),
        )?);
    }
    for i in 0..66_000 {
        let name = format!("İ-{i}.RS");
        v.append_scanned(
            dirs[i % dirs.len()],
            name.as_bytes(),
            item(i as u64 + 200, F::empty()),
        )?;
    }
    v.finish_build();
    let parent = v.insert(Id::ROOT, b"later", item(70_000, F::IS_DIR))?;
    v.move_entry(dirs[0], parent, b"earlier")?;
    let link = Metadata {
        allocated: 13,
        logical: 1 << 36,
        ..item(77_777, F::MULTILINK)
    };
    let a = v.insert(dirs[0], b"link", link)?;
    let b = v.insert(dirs[1], b"alias", link)?;
    v.remove(dirs[2]);
    v.insert(parent, b"reused", item(88_888, F::IS_DIR))?;
    let before = v.totals(Id::ROOT);
    v.rebuild_rollups();
    check(&v);
    assert_eq!(v.totals(Id::ROOT), before);
    v.save(&path)?;
    let copy = VolumeIndex::load(volume(), &path)?;
    check(&copy);
    assert_eq!(copy.totals(Id::ROOT), before);
    assert_eq!(copy.allocated(a) + copy.allocated(b), 13);
    for id in v.ids() {
        assert_eq!(copy.name(id), v.name(id));
        assert_eq!(copy.lower(id), v.lower(id));
        assert_eq!(copy.parent(id), v.parent(id));
        if v.is_dir(id) {
            assert_eq!(copy.child_bounds(id), v.child_bounds(id));
        }
    }
    Ok(())
}

#[test]
fn snapshot_roundtrip_and_rejection() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("v.idx");
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let temp = v.insert(Id::ROOT, b"temp", item(2, F::empty()))?;
    let file = v.insert(Id::ROOT, "中文İ.TXT".as_bytes(), item(3, F::empty()))?;
    v.remove(temp);
    v.last_fsevent_id = 6789;
    v.save(&path)?;
    v.save(&path)?;
    let mut loaded = VolumeIndex::load(volume(), &path)?;
    assert_eq!(loaded.last_fsevent_id, 6789);
    assert_eq!(loaded.name(file), v.name(file));
    assert_eq!(loaded.metadata(file), v.metadata(file));
    check(&loaded);
    assert_eq!(
        loaded.insert(Id::ROOT, b"reuse", item(4, F::empty()))?,
        temp
    );
    let original = fs::read(&path)?;
    for pos in [0, 16, 32, original.len() - 1] {
        let mut bad = original.clone();
        bad[pos] ^= 1;
        fs::write(&path, bad)?;
        assert!(matches!(
            VolumeIndex::load(volume(), &path),
            Err(SnapshotError::Corrupted)
        ));
    }
    fs::write(&path, &original[..50])?;
    assert!(VolumeIndex::load(volume(), &path).is_err());
    let mut bad = original;
    bad[8] = 5;
    fs::write(&path, bad)?;
    assert!(matches!(
        VolumeIndex::load(volume(), &path),
        Err(SnapshotError::VersionMismatch(5))
    ));
    Ok(())
}
#[test]
fn parallel_radix_matches_reference_and_invalidates() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    for i in 2..70_000u64 {
        let key = i.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        v.insert(
            Id::ROOT,
            i.to_string().as_bytes(),
            Metadata {
                logical: key >> 20,
                modified: key.cast_signed(),
                ..item(i, F::empty())
            },
        )?;
    }
    for col in [Col::LogicalSize, Col::AllocSize, Col::Modified] {
        let key = |v: &VolumeIndex, n| match col {
            Col::LogicalSize => i128::from(v.logical(n)),
            Col::AllocSize => i128::from(v.allocated(n)),
            _ => i128::from(v.modified(n)),
        };
        let mut expected: Vec<_> = v.ids().map(|n| key(&v, n)).collect();
        expected.sort_unstable();
        let rows = v.sorted(col, Order::Asc);
        let ids: Vec<_> = (0..rows.len()).map(|i| rows.at(i)).collect();
        assert_eq!(
            ids.iter().map(|&n| key(&v, n)).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(v.sorted(col, Order::Desc).at(0), ids[ids.len() - 1]);
    }
    v.remove(Id(10));
    assert_eq!(v.sorted(Col::Modified, Order::Asc).len(), 69_998);
    Ok(())
}

#[test]
fn wide_directory_rename_reuse_and_new_hardlink() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    for i in 2..160 {
        v.insert(
            Id::ROOT,
            format!("File-{i}").as_bytes(),
            item(i, F::empty()),
        )?;
    }
    let owner = v.child(Id::ROOT, b"File-2").unwrap();
    v.move_entry(owner, Id::ROOT, "İ-new".as_bytes())?;
    assert!(v.child(Id::ROOT, b"File-2").is_none());
    assert_eq!(v.child(Id::ROOT, "İ-new".as_bytes()), Some(owner));
    let link = v.insert(Id::ROOT, b"new-link", item(2, F::MULTILINK))?;
    assert_eq!(v.allocated(link), 0);
    v.remove(owner);
    assert_eq!(v.allocated(link), 4096);
    let separate = v.insert(
        Id::ROOT,
        b"data-device",
        item(2, F::MULTILINK | F::DATA_DEVICE),
    )?;
    assert_eq!(v.allocated(separate), 4096);
    check(&v);
    Ok(())
}

#[test]
fn path_and_extension_are_lexical() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let dir = v.insert(Id::ROOT, b"a", item(2, F::IS_DIR))?;
    let z = v.insert(dir, b"b.zz", item(3, F::empty()))?;
    let a = v.insert(Id::ROOT, b"a.aa", item(4, F::empty()))?;
    let mut ids = [z, a, dir, Id::ROOT];
    v.sort_ids(&mut ids, Col::Path);
    assert_eq!(ids, [Id::ROOT, dir, a, z]);
    v.sort_ids(&mut ids, Col::Extension);
    assert_eq!(&ids[2..], &[a, z]);
    Ok(())
}

#[test]
fn shared_sort_survives_mutation_without_becoming_current() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let id = v.insert(Id::ROOT, b"a", item(2, F::empty()))?;
    let first = v.sorted(Col::LogicalSize, Order::Desc).shared();
    let second = v.sorted(Col::LogicalSize, Order::Asc).shared();
    assert!(std::sync::Arc::ptr_eq(&first, &second));
    let revision = v.directory_revision(Id::ROOT);
    v.remove(id);
    assert!(v.directory_revision(Id::ROOT) > revision);
    assert!(v.cached(Col::LogicalSize, Order::Desc).is_none());
    assert_eq!(first.len(), 2);
    assert_eq!(v.sorted(Col::LogicalSize, Order::Desc).len(), 1);
    Ok(())
}

#[test]
fn metadata_keeps_unaffected_sort_orders() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let id = v.insert(Id::ROOT, b"entry", item(2, F::empty()))?;
    v.warm_numeric();
    v.sorted(Col::Name, Order::Asc);
    v.update(
        id,
        Metadata {
            modified: 42,
            ..item(2, F::empty())
        },
    );
    assert!(v.cached(Col::Modified, Order::Asc).is_none());
    assert!(v.cached(Col::LogicalSize, Order::Asc).is_some());
    assert!(v.cached(Col::Name, Order::Asc).is_some());
    v.update(
        id,
        Metadata {
            logical: 100,
            ..item(2, F::empty())
        },
    );
    assert!(v.cached(Col::LogicalSize, Order::Asc).is_none());
    check(&v);
    Ok(())
}
#[test]
fn allocation_escape_values_and_signed_dates_round_trip() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    for (i, allocated) in [513, 4096, u64::from(u32::MAX) * 512, 1 << 45]
        .into_iter()
        .enumerate()
    {
        v.insert(
            Id::ROOT,
            format!("item-{i}").as_bytes(),
            Metadata {
                allocated,
                logical: allocated + 1,
                created: -42,
                modified: 1 << 40,
                ..item(i as u64 + 2, F::empty())
            },
        )?;
    }
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("packed.idx");
    v.save(&path)?;
    let loaded = VolumeIndex::load(volume(), &path)?;
    for id in v.ids() {
        assert_eq!(v.metadata(id), loaded.metadata(id));
    }
    check(&loaded);
    Ok(())
}

#[test]
fn churn_compacts_both_arenas_and_preserves_snapshot() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let dir = v.insert(Id::ROOT, b"Mixed", item(2, F::IS_DIR))?;
    let keep = v.insert(dir, "Über.TXT".as_bytes(), item(3, F::empty()))?;
    let moving = v.insert(dir, b"moving", item(4, F::empty()))?;
    for i in 0..24_000 {
        let name = format!("{}-{i}.LOG", "Ab".repeat(100));
        let id = v.insert(dir, name.as_bytes(), item(5, F::empty()))?;
        v.remove(id);
        v.move_entry(moving, dir, name.as_bytes())?;
    }
    let (lower, originals) = v.name_bytes();
    assert!(lower < 4_200_000 && originals < 4_200_000);
    v.defer_compaction();
    for i in 0..22_000 {
        let name = format!("{}-{i}.LOG", "Ab".repeat(100));
        v.move_entry(moving, dir, name.as_bytes())?;
    }
    let replacement = v.pending_compaction().expect("deferred arena reclamation");
    drop(v.install_compaction(replacement));
    assert!(v.pending_compaction().is_none());
    assert!(v.name_bytes().0 < 512 && v.name_bytes().1 < 512);
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("churn.idx");
    v.save(&path)?;
    let loaded = VolumeIndex::load(volume(), &path)?;
    for index in [&v, &loaded] {
        assert_eq!(index.child(dir, "Über.TXT".as_bytes()), Some(keep));
        assert_eq!(index.lower(keep), "über.txt".as_bytes());
        let mut full = vec![];
        index.write_path(keep, false, &mut full);
        assert_eq!(full, "/测试/Mixed/Über.TXT".as_bytes());
        assert_eq!(index.name(moving), v.name(moving));
        check(index);
    }
    Ok(())
}
#[test]
fn bounded_cache_and_batched_sibling_rollups() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let dir = v.insert(Id::ROOT, b"dir", item(2, F::IS_DIR))?;
    let before = v.revision().1;
    v.edit_batch(|index| -> std::io::Result<()> {
        for n in 0..512 {
            index.insert(dir, n.to_string().as_bytes(), item(n + 3, F::empty()))?;
        }
        Ok(())
    })?;
    assert_eq!(v.revision().1, before + 1);
    check(&v);
    let saved = v.sorted(Col::Name, Order::Asc);
    v.sorted(Col::Modified, Order::Asc);
    v.sorted(Col::AllocSize, Order::Asc);
    assert!(v.cached(Col::Name, Order::Asc).is_none());
    assert_eq!(saved.len(), 514);
    let ids: Vec<_> = v.children(dir).collect();
    v.edit_batch(|index| {
        for id in ids {
            index.remove(id);
        }
    });
    assert_eq!(v.totals(Id::ROOT).files, 0);
    check(&v);
    Ok(())
}

#[test]
fn rekey_directory_updates_inode_without_disturbing_children_or_rollups() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let dir = v.insert(Id::ROOT, b"Users", item(999_999, F::IS_DIR))?;
    let child = v.insert(dir, b"doc.txt", item(50, F::empty()))?;
    let before = v.totals(Id::ROOT);
    v.rekey_directory(dir, item(18_471, F::IS_DIR | F::DATA_DEVICE));
    assert_eq!(v.metadata(dir).inode, 18_471);
    assert!(v.flags(dir).contains(F::DATA_DEVICE));
    assert_eq!(v.child(dir, b"doc.txt"), Some(child));
    assert_eq!(v.totals(Id::ROOT), before);
    check(&v);
    Ok(())
}

#[test]
fn random_edits_match_cold_order_for_every_column() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let left = v.insert(Id::ROOT, b"foo", item(2, F::IS_DIR))?;
    let right = v.insert(Id::ROOT, b"foo-bar", item(3, F::IS_DIR))?;
    v.insert(Id::ROOT, b"foo_bar", item(4, F::empty()))?;
    let columns = [
        Col::Name,
        Col::Path,
        Col::AllocSize,
        Col::LogicalSize,
        Col::Modified,
        Col::Extension,
    ];
    let mut rng = 37u64;
    for i in 0..500u64 {
        let name = format!("Item-{i:04}.bin");
        v.insert(left, name.as_bytes(), item(i + 5, F::empty()))?;
    }
    for col in columns {
        v.sorted(col, Order::Asc);
        for step in 0..98u64 {
            rng = rng.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let id = Id(4 + (rng >> 32) as u32 % 500);
            let m = v.metadata(id);
            match rng % 4 {
                0 => v.move_entry(id, right, format!("z-{id:?}.txt").as_bytes())?,
                1 => {
                    let parent = v.parent(id);
                    v.remove(id);
                    assert_eq!(
                        v.insert(
                            parent,
                            format!("{step}-reused").as_bytes(),
                            item(800 + step, F::empty())
                        )?,
                        id
                    );
                }
                2 => v.update(
                    id,
                    Metadata {
                        logical: rng >> 30,
                        allocated: (rng >> 34) * 512,
                        modified: step.cast_signed(),
                        ..m
                    },
                ),
                _ => v.move_entry(left, Id::ROOT, if step % 2 == 0 { b"a.f" } else { b"f-s" })?,
            }
            let mut expected: Vec<_> = v.ids().collect();
            v.sort_ids(&mut expected, col);
            if col == Col::Path {
                let mut reference: Vec<_> = v
                    .ids()
                    .map(|key| {
                        let mut buf = vec![];
                        v.write_path(key, true, &mut buf);
                        (buf, key)
                    })
                    .collect();
                reference.sort_unstable();
                assert_eq!(
                    expected,
                    reference
                        .into_iter()
                        .map(|(_, key)| key)
                        .collect::<Vec<_>>()
                );
            }
            let rows = v.sorted(col, Order::Asc);
            assert_eq!(rows.shared().as_slice(), expected);
            let reversed = v.sorted(col, Order::Desc);
            assert!(
                (0..expected.len()).all(|i| reversed.at(i) == expected[expected.len() - 1 - i])
            );
        }
    }
    Ok(())
}

#[test]
fn snapshot_context_is_checksummed_and_plain_snapshots_still_load() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("snapshot.idx");
    let index = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    index.save(&path)?;
    let (_, old) = VolumeIndex::load_with_context(volume(), &path)?;
    assert_eq!(old, b"");
    let writer = fs_index::snapshot::SnapshotFile::create(&path)?;
    index.encode_snapshot_with_context(&writer, b"scan record")?;
    writer.commit()?;
    let (restored, record) = VolumeIndex::load_with_context(volume(), &path)?;
    assert_eq!(record, b"scan record");
    assert_eq!(restored.count(), index.count());
    let mut data = fs::read(&path)?;
    data[64] ^= 1;
    fs::write(&path, data)?;
    assert!(matches!(
        VolumeIndex::load(volume(), &path),
        Err(SnapshotError::Corrupted)
    ));
    Ok(())
}

#[test]
fn snapshot_name_blocks_skip_dead_slots_and_preserve_split_utf8() -> Result<()> {
    const BLOCK: usize = 1024 * 1024;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("boundary.idx");
    for split in [None, Some(0), Some(1), Some(2)] {
        let mut index = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
        let padding = BLOCK - index.name(Id::ROOT).len() - split.unwrap_or(0);
        for n in 0..padding / 250 {
            let name = format!("{n:0250}");
            index.append_scanned(Id::ROOT, name.as_bytes(), item(n as u64 + 2, F::empty()))?;
        }
        let tail = vec![b'x'; padding % 250];
        index.append_scanned(Id::ROOT, &tail, item(8000, F::empty()))?;
        let dead = index.append_scanned(Id::ROOT, b"removed", item(8001, F::empty()))?;
        if split.is_some() {
            index.append_scanned(Id::ROOT, "测量İ.Foo".as_bytes(), item(8002, F::empty()))?;
            index.append_scanned(Id::ROOT, b"last.bin", item(8003, F::empty()))?;
        }
        index.finish_build();
        index.remove(dead);
        index.save(&file)?;
        let bytes = fs::read(&file)?;
        index.save(&file)?;
        assert_eq!(bytes, fs::read(&file)?);
        let loaded = VolumeIndex::load(volume(), &file)?;
        assert_eq!(loaded.slots(), index.slots());
        assert!(!loaded.live(dead));
        assert_eq!(loaded.totals(Id::ROOT), index.totals(Id::ROOT));
        for id in index.ids() {
            assert_eq!(loaded.name(id), index.name(id));
            assert_eq!(loaded.lower(id), index.lower(id));
        }
    }
    Ok(())
}

#[test]
fn multi_block_v2_snapshot_roundtrip() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let dir = v.insert(Id::ROOT, b"MixedRoot", item(2, F::IS_DIR))?;
    for i in 3..70_000u64 {
        let name = if i % 2 == 0 {
            format!("File-{i:06}.TXT")
        } else {
            format!("item-{i:06}.bin")
        };
        let meta = Metadata {
            logical: if i % 10_000 == 0 { 1 << 40 } else { i * 17 },
            allocated: if i % 15_000 == 0 {
                u64::from(u32::MAX) * 512
            } else {
                4096
            },
            modified: i.cast_signed() * 3 - 100,
            created: if i == 5 { -500 } else { i.cast_signed() },
            ..item(i * 13, F::empty())
        };
        v.append_scanned(dir, name.as_bytes(), meta)?;
    }
    v.finish_build();
    v.remove(Id(100));
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("multi.idx");
    v.save(&path)?;
    let loaded = VolumeIndex::load(volume(), &path)?;
    assert_eq!(loaded.slots(), v.slots());
    assert_eq!(loaded.count(), v.count());
    assert_eq!(loaded.totals(Id::ROOT), v.totals(Id::ROOT));
    assert_eq!(loaded.extension_stats(), v.extension_stats());
    for i in (0..v.slots()).step_by(97) {
        let id = Id(i as u32);
        assert_eq!(loaded.live(id), v.live(id));
        if v.live(id) {
            assert_eq!(loaded.parent(id), v.parent(id));
            assert_eq!(loaded.name(id), v.name(id));
            assert_eq!(loaded.metadata(id), v.metadata(id));
        }
    }
    let wrong = Volume {
        uuid: "other".into(),
        ..volume()
    };
    assert!(matches!(
        VolumeIndex::load(wrong, &path),
        Err(SnapshotError::WrongVolume)
    ));
    Ok(())
}

#[test]
fn cancellation_leaves_cold_cache_unpublished() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let root = v.insert(Id::ROOT, b"foo", item(2, F::IS_DIR))?;
    for i in 0..100_000 {
        v.insert(
            root,
            format!("f{i}").as_bytes(),
            Metadata {
                logical: i,
                ..item(i + 3, F::empty())
            },
        )?;
    }
    for col in [Col::LogicalSize, Col::Path, Col::Name] {
        let count = AtomicUsize::new(0);
        assert!(
            v.try_sorted(col, Order::Asc, &|| count.fetch_add(1, Ordering::Relaxed)
                > 15)
                .is_err()
        );
        assert!(v.cached(col, Order::Asc).is_none());
    }
    Ok(())
}

#[test]
fn single_link_promoted_to_multilink_via_update_and_insert() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    // Case A: single file updated to MULTILINK first, then second link inserted.
    let first = v.insert(Id::ROOT, b"first.bin", item(10, F::empty()))?;
    v.update(first, item(10, F::MULTILINK));
    let second = v.insert(Id::ROOT, b"second.bin", item(10, F::MULTILINK))?;
    assert_eq!(v.allocated(first), 4096);
    assert_eq!(v.allocated(second), 0);
    v.remove(first);
    assert_eq!(v.allocated(second), 4096);

    // Case B: single file NOT updated first; second link inserted directly finds original.
    let orig = v.insert(Id::ROOT, b"orig.bin", item(20, F::empty()))?;
    let alias = v.insert(Id::ROOT, b"alias.bin", item(20, F::MULTILINK))?;
    assert!(v.flags(orig).contains(F::MULTILINK));
    assert_eq!(v.allocated(orig), 4096);
    assert_eq!(v.allocated(alias), 0);
    v.remove(orig);
    assert_eq!(v.allocated(alias), 4096);
    check(&v);
    Ok(())
}

#[test]
fn compact_names_preserve_non_utf8_and_hardlink_mutations() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let id = v.insert(Id::ROOT, b"UPPER-\xff", item(7, F::empty()))?;
    let duplicate = v.insert(Id::ROOT, "İ-中文".as_bytes(), item(7, F::MULTILINK))?;
    v.update(
        duplicate,
        Metadata {
            allocated: 8192,
            ..item(7, F::MULTILINK)
        },
    );
    assert_eq!(v.allocated(id), 8192);
    assert_eq!(v.allocated(duplicate), 0);
    assert_eq!(v.name(id), b"UPPER-\xff");
    assert_eq!(v.name(duplicate), "İ-中文".as_bytes());
    let d = tempfile::tempdir()?;
    let path = d.path().join("names.idx");
    v.save(&path)?;
    let mut v = VolumeIndex::load(volume(), &path)?;
    assert_eq!(v.name(id), b"UPPER-\xff");
    assert_eq!(v.name(duplicate), "İ-中文".as_bytes());
    v.remove(id);
    assert_eq!(v.allocated(duplicate), 8192);
    v.update(
        duplicate,
        Metadata {
            allocated: 512,
            ..item(7, F::empty())
        },
    );
    assert_eq!(v.allocated(duplicate), 512);
    v.remove(duplicate);
    assert_eq!(v.allocated(Id::ROOT), 0);
    Ok(())
}

#[test]
fn full_path_walk_merges_folded_sibling_subtrees() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let a = v.insert(Id::ROOT, b"Foo", item(2, F::IS_DIR))?;
    let b = v.insert(Id::ROOT, b"foo", item(3, F::IS_DIR))?;
    for (i, (parent, name)) in [(b, b"ab"), (a, b"ac"), (b, b"ad"), (Id::ROOT, b"f-")]
        .into_iter()
        .enumerate()
    {
        v.insert(parent, name, item(i as u64 + 4, F::empty()))?;
    }
    let mut expected: Vec<_> = v
        .ids()
        .map(|id| {
            let mut path = vec![];
            v.write_path(id, true, &mut path);
            (path, id)
        })
        .collect();
    expected.sort_unstable();
    assert_eq!(
        v.sorted(Col::Path, Order::Asc).shared().as_slice(),
        expected.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn unsupported_snapshot_magic_or_version_is_rejected() -> Result<()> {
    let vol = volume();
    let dir = tempfile::tempdir()?;

    let junk = dir.path().join("junk_magic.idx");
    let mut header = [0u8; 64];
    header[..8].copy_from_slice(b"NOPE0000");
    header[8..12].copy_from_slice(&1u32.to_le_bytes());
    fs::write(&junk, header)?;
    assert!(matches!(
        VolumeIndex::load(vol.clone(), &junk),
        Err(SnapshotError::Corrupted)
    ));

    // Legacy v0.1.7 AEFS0003 (and earlier AEFS0001/0002) snapshots report VersionMismatch so
    // IndexCoordinator triggers a clean automatic rescan without keeping stale birthtimes.
    for (magic, ver) in [(b"AEFS0001", 1u32), (b"AEFS0003", 3u32)] {
        let legacy = dir.path().join(format!("legacy_{ver}.idx"));
        header[..8].copy_from_slice(magic);
        header[8..12].copy_from_slice(&ver.to_le_bytes());
        fs::write(&legacy, header)?;
        assert!(matches!(
            VolumeIndex::load(vol.clone(), &legacy),
            Err(SnapshotError::VersionMismatch(v)) if v == ver
        ));
    }

    let bad_ver = dir.path().join("bad_version.idx");
    header[..8].copy_from_slice(b"AEFS0004");
    header[8..12].copy_from_slice(&99u32.to_le_bytes());
    fs::write(&bad_ver, header)?;
    assert!(matches!(
        VolumeIndex::load(vol, &bad_ver),
        Err(SnapshotError::VersionMismatch(99))
    ));
    Ok(())
}

#[test]
fn snapshot_preserves_sparse_compressed_hardlinks_and_mixed_case() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let dir = v.insert(Id::ROOT, b"Applications", item(2, F::IS_DIR))?;
    let sparse = v.insert(
        dir,
        b"SparseImage.qcow2",
        Metadata {
            inode: 100,
            logical: 10 * 1024 * 1024,
            allocated: 4096,
            modified: 1_700_000_000,
            created: 1_700_000_000,
            flags: F::empty(),
        },
    )?;
    let dataless = v.insert(
        dir,
        b"CloudDoc.PDF",
        Metadata {
            inode: 101,
            logical: 8192,
            allocated: 8192,
            modified: 1_700_000_100,
            created: 1_699_000_000,
            flags: F::IS_DATALESS,
        },
    )?;
    let link_a = v.insert(
        dir,
        b"HardLinkA.bin",
        Metadata {
            inode: 200,
            logical: 12_345,
            allocated: 16_384,
            modified: 1_700_000_200,
            created: 1_700_000_200,
            flags: F::MULTILINK,
        },
    )?;
    let link_b = v.insert(
        dir,
        b"HardLinkB.bin",
        Metadata {
            inode: 200,
            logical: 12_345,
            allocated: 16_384,
            modified: 1_700_000_200,
            created: 1_700_000_200,
            flags: F::MULTILINK,
        },
    )?;
    let dead = v.insert(dir, b"TempDeleted.TMP", item(300, F::empty()))?;
    v.remove(dead);

    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("v3_edge.idx");
    v.save(&path)?;
    let loaded = VolumeIndex::load(volume(), &path)?;
    for id in [Id::ROOT, dir, sparse, dataless, link_a, link_b] {
        assert_eq!(loaded.name(id), v.name(id));
        assert_eq!(loaded.lower(id), v.lower(id));
        assert_eq!(loaded.metadata(id), v.metadata(id));
    }
    assert!(!loaded.live(dead));
    assert_eq!(loaded.totals(Id::ROOT), v.totals(Id::ROOT));
    assert_eq!(loaded.extension_stats(), v.extension_stats());
    check(&loaded);
    Ok(())
}

#[test]
fn trash_parent_dirs_converges_across_scan_snapshot_rename_move_and_rebuild() -> Result<()> {
    let vol = Volume {
        id: VolumeId(5),
        mount: "/Users/alice".into(),
        name: "alice".into(),
        uuid: "u-trash-life".into(),
    };
    let mut v = VolumeIndex::new(vol.clone(), item(1, F::IS_DIR))?;
    let docs = v.insert(Id::ROOT, b"Documents", item(2, F::IS_DIR))?;
    let note = v.insert(docs, b"note.txt", item(3, F::empty()))?;
    let trash = v.insert(Id::ROOT, b".Trash", item(4, F::IS_DIR))?;
    let trash_sub = v.insert(trash, b"old_folder", item(5, F::IS_DIR))?;
    let in_trash = v.insert(trash_sub, b"discarded.bin", item(6, F::empty()))?;

    let verify_plan_matches_per_entry = |idx: &VolumeIndex, stage: &str| {
        let (all_trash, dirs) = idx.trash_parent_dirs();
        let dir_set: std::collections::HashSet<Id> = dirs.into_iter().collect();
        for id in idx.ids() {
            let expected = idx.is_trashed_item(id);
            let via_plan = idx.is_trashed(id)
                || (all_trash && id != Id::ROOT)
                || (id != Id::ROOT && dir_set.contains(&idx.parent(id)));
            assert_eq!(via_plan, expected, "{stage}: mismatch on id={id:?}");
        }
    };

    // 1. Initial scan state.
    verify_plan_matches_per_entry(&v, "initial");
    assert!(v.is_trashed_item(in_trash));
    assert!(!v.is_trashed_item(trash));
    assert!(!v.is_trashed_item(note));

    // 2. Snapshot save + reload preserves trash flags and directory sets.
    v.set_trashed_subtree(note, true);
    let tmp = tempfile::tempdir()?;
    let snap = tmp.path().join("trash_life.idx");
    v.save(&snap)?;
    let mut loaded = VolumeIndex::load(vol, &snap)?;
    verify_plan_matches_per_entry(&loaded, "snapshot_reload");
    assert!(loaded.is_trashed_item(note));
    assert!(loaded.is_trashed_item(in_trash));

    // 3. Restore in-place trashed file.
    loaded.set_trashed_subtree(note, false);
    verify_plan_matches_per_entry(&loaded, "restored");
    assert!(!loaded.is_trashed_item(note));

    // 4. Move directory into `.Trash`, rename inside `.Trash`, then move back out.
    loaded.move_entry(docs, trash, b"Documents")?;
    verify_plan_matches_per_entry(&loaded, "moved_into_trash");
    assert!(loaded.is_trashed_item(note));
    loaded.move_entry(docs, trash, b"Documents_Renamed")?;
    verify_plan_matches_per_entry(&loaded, "renamed_in_trash");
    assert!(loaded.is_trashed_item(note));
    loaded.move_entry(docs, Id::ROOT, b"Documents")?;
    verify_plan_matches_per_entry(&loaded, "moved_out_of_trash");
    assert!(!loaded.is_trashed_item(note));

    // 5. Rename `.Trash` itself away and back, then delete trashed item permanently.
    loaded.move_entry(trash, Id::ROOT, b"NotTrash")?;
    verify_plan_matches_per_entry(&loaded, "trash_renamed_away");
    assert!(!loaded.is_trashed_item(in_trash));
    loaded.move_entry(trash, Id::ROOT, b".Trash")?;
    verify_plan_matches_per_entry(&loaded, "trash_renamed_back");
    assert!(loaded.is_trashed_item(in_trash));
    loaded.remove(in_trash);
    verify_plan_matches_per_entry(&loaded, "permanent_delete");
    Ok(())
}

#[test]
fn large_name_sort_checks_unsampled_prefixes_non_utf8_ties_and_cancellation() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let mut ids = Vec::new();
    let prefix = "重复文件名".repeat(7);
    let mut parent = Id::ROOT;
    for n in 0..70_001u64 {
        let mut name = format!("{prefix}-{:07}", n % 18_001).into_bytes();
        match n {
            14_517 => name = prefix.as_bytes().to_vec(),
            23_107 => name = vec![0xf8, 0xfe],
            51_159 => name = b"A".to_vec(),
            63_501 => name[0] = b'a',
            _ => {}
        }
        let group = n / 18_001;
        if n.is_multiple_of(18_001) {
            parent = v.insert(
                Id::ROOT,
                format!("parent-{group}").as_bytes(),
                item(100_001 + group, F::IS_DIR),
            )?;
        }
        ids.push(v.insert(parent, &name, item(n + 2, F::empty()))?);
    }
    ids.reverse();
    let mut expected = ids.clone();
    let calls = AtomicUsize::new(0);
    assert!(
        v.try_sort_ids(&mut ids, Col::Name, &|| calls
            .fetch_add(1, Ordering::Relaxed)
            >= 4)
            .is_err()
    );
    expected.sort_unstable_by(|&a, &b| v.compare_key(Col::Name, a, b));
    v.sort_ids(&mut ids, Col::Name);
    assert_eq!(ids, expected);
    Ok(())
}

#[test]
fn in_place_identity_changes_share_the_bounded_slot_journal() -> Result<()> {
    let mut v = VolumeIndex::new(volume(), item(1, F::IS_DIR))?;
    let dir = v.insert(Id::ROOT, b"workspace", item(2, F::IS_DIR))?;
    let child = v.insert(dir, b"a.rs", item(3, F::empty()))?;
    let base = v.reuse_epoch();
    let mut folder = v.metadata(dir);
    folder.inode += 1;
    v.rekey_directory(dir, folder);
    assert_eq!(v.reused_since(base).unwrap().collect::<Vec<_>>(), [dir]);
    assert_eq!(v.take_rekeys(), [] as [Id; 0]);
    assert_eq!(v.parent(child), dir);
    let after_first = v.reuse_epoch();
    v.track_removals();
    v.edit_batch(|v| {
        folder.inode += 1;
        folder.created += 1;
        folder.flags.toggle(F::DATA_DEVICE);
        v.rekey_directory(dir, folder);
        v.rekey_directory(dir, folder);
        let mut file = v.metadata(child);
        file.created += 1;
        v.update(child, file);
        file.modified += 10;
        v.update(child, file);
    });
    assert_eq!(
        v.reused_since(after_first).unwrap().collect::<Vec<_>>(),
        [dir, child]
    );
    assert_eq!(v.take_rekeys(), [dir, child]);
    assert_eq!(v.take_removals(), [] as [Id; 0]);
    let epoch = v.reuse_epoch();
    let mut file = v.metadata(child);
    v.edit_batch(|v| {
        for _ in 0..4096 {
            file.created += 1;
            v.update(child, file);
        }
    });
    assert_eq!(v.reused_since(epoch).unwrap().count(), 4096);
    file.created += 1;
    v.update(child, file);
    assert!(v.reused_since(epoch).is_none());
    assert_eq!(v.reused_since(epoch + 1).unwrap().count(), 4096);
    Ok(())
}
