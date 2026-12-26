#![forbid(unsafe_code)]

use fs_index::{
    EntryFlags, EntryId, Metadata, Totals, Volume, VolumeId, VolumeIndex,
    snapshot::SnapshotError,
    sort::{SortColumn, SortOrder},
};
use std::fs;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const ROOT: EntryId = EntryId::ROOT;
const COUNT: u32 = 100_003;

fn volume() -> Volume {
    Volume {
        id: VolumeId(4),
        mount: "/build".into(),
        uuid: "test".into(),
        name: "build".into(),
    }
}

fn metadata(i: u32) -> Metadata {
    Metadata {
        inode: u64::from(i) + 1,
        logical: u64::from(i),
        allocated: 4096,
        ..Metadata::default()
    }
}

fn name(i: u32) -> String {
    format!("asset.{:06}", COUNT - i)
}

fn build(count: u32) -> Result<VolumeIndex> {
    let mut index = VolumeIndex::new(volume(), metadata(0))?;
    for i in 1..=count {
        index.append_scanned(ROOT, name(i).as_bytes(), metadata(i))?;
    }
    index.finish_build();
    Ok(index)
}

fn check_sorted(index: &VolumeIndex) {
    let rows = index.sorted(SortColumn::Extension, SortOrder::Asc);
    let descending = index.sorted(SortColumn::Extension, SortOrder::Desc);
    assert_eq!(rows.len(), index.count());
    let extension = |id| index.extension(index.ext(id));
    for i in 1..rows.len() {
        let (a, b) = (rows.at(i - 1), rows.at(i));
        assert!((extension(a), a) < (extension(b), b));
        assert_eq!(descending.at(rows.len() - 1 - i), b);
    }
}

#[test]
fn cold_and_incremental_builds_keep_six_digit_extension_ids() -> Result<()> {
    let index = build(COUNT)?;
    assert_eq!(index.ext(ROOT), 0);
    assert_eq!(index.extension_id(b""), Some(0));
    assert_eq!(index.extension_stats().len(), COUNT as usize + 1);
    for i in 1..=COUNT {
        assert_eq!(index.ext(EntryId(i)), i);
        assert_eq!(index.extension(i), &name(i).as_bytes()[6..]);
        assert_eq!(
            index.extension_stats()[i as usize],
            Totals {
                files: 1,
                logical: u64::from(i),
                allocated: 4096,
                dirs: 0
            }
        );
    }
    check_sorted(&index);
    let mut short = [EntryId(65_535), EntryId(1), EntryId(65_536), EntryId(COUNT)];
    index.sort_ids(&mut short, SortColumn::Extension);
    assert_eq!(
        short,
        [EntryId(COUNT), EntryId(65_536), EntryId(65_535), EntryId(1)]
    );
    let mut incremental = build(65_534)?;
    incremental.edit_batch(|v| -> Result<()> {
        for i in 65_535..=COUNT {
            let id = v.insert(ROOT, name(i).as_bytes(), metadata(i))?;
            assert_eq!(v.ext(id), i);
        }
        Ok(())
    })?;
    assert_eq!(incremental.extension_stats(), index.extension_stats());
    check_sorted(&incremental);
    Ok(())
}

#[test]
fn wide_unicode_ids_survive_rename_recycling_compaction_and_reload() -> Result<()> {
    let mut index = build(COUNT)?;
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("wide.idx");
    let first = index.insert(ROOT, "工具.CAFE\u{301}".as_bytes(), metadata(COUNT + 1))?;
    let id = index.ext(first);
    assert_eq!(id, COUNT + 1);
    let second = index.insert(ROOT, "second.café".as_bytes(), metadata(COUNT + 2))?;
    assert_eq!(index.ext(second), id);
    assert_eq!(index.extension_stats()[id as usize].files, 2);
    check_sorted(&index);
    index.move_entry(first, ROOT, "工具.数据".as_bytes())?;
    assert_eq!(index.extension(index.ext(first)), "数据".as_bytes());
    assert_eq!(index.extension(id), "café".as_bytes());
    assert_eq!(index.extension_stats()[id as usize].files, 1);
    assert_eq!(index.extension_epoch(), 0);
    index.move_entry(second, ROOT, b"second.REPLACED")?;
    assert_eq!(index.ext(second), id);
    assert_eq!(index.extension_id("café".as_bytes()), None);
    assert_eq!(index.extension(id), b"replaced");
    assert_eq!(index.extension_epoch(), 1);
    let dir = index.insert(
        ROOT,
        b"folder.001",
        Metadata {
            flags: EntryFlags::IS_DIR,
            ..metadata(COUNT + 3)
        },
    )?;
    assert_eq!(index.ext(dir), 0);
    let hidden = index.insert(ROOT, b".env", metadata(COUNT + 4))?;
    assert_eq!(index.ext(hidden), 0);
    let child = index.insert(dir, b"child.scratch", metadata(COUNT + 5))?;
    let reuse = index.ext(child);
    index.remove(dir);
    assert_eq!(index.extension_stats()[reuse as usize].files, 0);
    let fresh = index.insert(ROOT, b"fresh.object", metadata(COUNT + 6))?;
    assert_eq!(index.ext(fresh), reuse);
    assert_eq!(index.extension_id(b"scratch"), None);
    assert_eq!(index.extension_epoch(), 2);
    index.remove(EntryId(65_535));
    index.compact_names();
    check_sorted(&index);
    index.save(&file)?;
    let mut loaded = VolumeIndex::load(volume(), &file)?;
    assert_eq!(loaded.extension_epoch(), 0);
    check_sorted(&loaded);
    assert_eq!(loaded.extension_stats(), index.extension_stats());
    for row in index.ids() {
        assert_eq!(loaded.ext(row), index.ext(row));
        assert_eq!(
            loaded.extension(loaded.ext(row)),
            index.extension(index.ext(row))
        );
    }
    let refill = loaded.insert(ROOT, b"new.opaque", metadata(COUNT + 7))?;
    assert_eq!(loaded.ext(refill), 65_535);
    assert_eq!(loaded.extension(65_535), b"opaque");
    assert_eq!(loaded.extension_epoch(), 1);
    check_sorted(&loaded);
    Ok(())
}

#[test]
fn wide_hardlink_owner_transfers_bytes_before_recycling() -> Result<()> {
    let mut v = build(65_535)?;
    let meta = Metadata {
        flags: EntryFlags::MULTILINK,
        ..metadata(COUNT + 1)
    };
    let owner = v.insert(ROOT, b"first.library", meta)?;
    let alias = v.insert(ROOT, b"second.package", meta)?;
    let a = v.ext(owner);
    let b = v.ext(alias);
    assert!(a > u32::from(u16::MAX) && b > a);
    assert_eq!(v.extension_stats()[a as usize].allocated, 4096);
    assert_eq!(v.extension_stats()[b as usize].allocated, 0);
    let total = v.totals(ROOT).allocated;
    v.remove(owner);
    assert_eq!(v.totals(ROOT).allocated, total);
    assert_eq!(v.extension_stats()[a as usize], Totals::default());
    assert_eq!(v.extension_stats()[b as usize].allocated, 4096);
    let next = v.insert(ROOT, b"replacement.asset", metadata(COUNT + 2))?;
    assert_eq!(v.ext(next), a);
    assert_eq!(v.extension(v.ext(alias)), b"package");
    assert_eq!(v.totals(ROOT).allocated, total + 4096);
    Ok(())
}

#[test]
fn no_recycling_a_revived_key_and_cancellation_keeps_sort_unpublished() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut index = build(65_536)?;
    let high = index.insert(ROOT, b"dup.live", metadata(65_537))?;
    let suffix = index.ext(high);
    index.remove(high);
    let revived = index.insert(ROOT, b"revived.live", metadata(65_538))?;
    let other = index.insert(ROOT, b"new.distinct", metadata(65_539))?;
    assert_eq!(index.ext(revived), suffix);
    assert_ne!(index.ext(other), suffix);
    assert_eq!(index.extension(suffix), b"live");
    let polls = AtomicUsize::new(0);
    assert!(
        index
            .try_sorted(SortColumn::Extension, SortOrder::Asc, &|| polls
                .fetch_add(1, Ordering::Relaxed)
                > 10)
            .is_err()
    );
    assert!(
        index
            .cached(SortColumn::Extension, SortOrder::Asc)
            .is_none()
    );
    check_sorted(&index);
    Ok(())
}

#[test]
fn version_four_count_is_bounded_even_with_a_valid_checksum() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("small.idx");
    let v = build(10)?;
    v.save(&path)?;
    let initial = fs::read(&path)?;
    assert_eq!(&initial[..8], b"AEFS0004");
    let pos = 64 + 4 + v.volume.uuid.len() + 4 + v.volume.mount.as_os_str().len();
    assert_eq!(&initial[pos..pos + 4], &11u32.to_le_bytes());
    for count in [0, 65_537, u32::MAX] {
        let mut data = initial.clone();
        data[pos..pos + 4].copy_from_slice(&count.to_le_bytes());
        let mut digest = blake3::Hasher::new();
        digest.update(&data[..32]).update(&data[64..]);
        data[32..64].copy_from_slice(digest.finalize().as_bytes());
        fs::write(&path, data)?;
        assert!(matches!(
            VolumeIndex::load(volume(), &path),
            Err(SnapshotError::Corrupted)
        ));
    }
    Ok(())
}
