#![forbid(unsafe_code)]

use fs_index::{
    EntryFlags as F, EntryId as Id, Metadata, ReadSnapshot, Totals, Volume, VolumeId, VolumeIndex,
};
use std::io;

fn item(inode: u64, flags: F) -> Metadata {
    Metadata {
        flags,
        inode,
        logical: inode + 17,
        allocated: 4096,
        modified: -1,
        created: fs_index::CREATED_UNKNOWN,
    }
}

fn volume(mount: &str) -> io::Result<VolumeIndex> {
    VolumeIndex::new(
        Volume {
            id: VolumeId(7),
            mount: mount.into(),
            uuid: "read-snapshot-test".into(),
            name: "Test".into(),
        },
        item(1, F::IS_DIR),
    )
}

// Use an eager test oracle to catch changes to entries outside the directly
// edited subtree, including former predecessors and hard-link siblings.
struct Row {
    name: Vec<u8>,
    path: Vec<u8>,
    parent: Id,
    first: Option<Id>,
    next: Option<Id>,
    metadata: Metadata,
    totals: Totals,
}

struct Saved {
    rows: Vec<Option<Row>>,
    snapshot: ReadSnapshot,
}

impl Saved {
    fn capture(v: &VolumeIndex) -> Self {
        let rows = (0..v.slots())
            .map(|slot| {
                let id = Id(u32::try_from(slot).unwrap());
                v.live(id).then(|| {
                    let mut path = Vec::new();
                    v.write_path(id, false, &mut path);
                    Row {
                        name: v.name(id).to_vec(),
                        path,
                        parent: v.parent(id),
                        first: v.children(id).next(),
                        next: v.next_sibling(id),
                        metadata: v.metadata(id),
                        totals: v.totals(id),
                    }
                })
            })
            .collect();
        Self {
            rows,
            snapshot: v.pin(),
        }
    }

    fn check(&self, v: &VolumeIndex) {
        let view = self.snapshot.view(v).expect("unchanged volume instance");
        assert_eq!(view.slots(), self.rows.len());
        let mut path = Vec::new();
        for (slot, row) in self.rows.iter().enumerate() {
            let id = Id(u32::try_from(slot).unwrap());
            assert_eq!(view.live(id), row.is_some(), "slot {slot}");
            if let Some(row) = row {
                assert_eq!(view.is_dir(id), row.metadata.flags.contains(F::IS_DIR));
                assert_eq!(view.name(id), row.name, "name of {slot}");
                assert_eq!(view.metadata(id), row.metadata, "metadata of {slot}");
                assert_eq!(view.parent(id), row.parent, "parent of {slot}");
                assert_eq!(view.first_child(id), row.first, "first child of {slot}");
                assert_eq!(view.next_sibling(id), row.next, "sibling of {slot}");
                assert_eq!(view.totals(id), row.totals, "totals of {slot}");
                view.write_path(id, &mut path);
                assert_eq!(path, row.path, "path of {slot}");
            }
        }
    }
}

#[test]
fn trash_bits_promote_to_history_per_reader_before_rename_removal_and_reuse() -> io::Result<()> {
    let mut v = volume("/")?;
    let dir = v.insert(Id::ROOT, b"project", item(2, F::IS_DIR))?;
    let edited = v.insert(dir, b"draft", item(3, F::empty()))?;
    let replaced = v.insert(dir, b"bundle", item(4, F::empty()))?;
    let renamed = v.insert(dir, b"old", item(5, F::empty()))?;
    let before = Saved::capture(&v);
    assert_eq!(v.set_trashed_subtree(dir, true), 4);
    let in_trash = Saved::capture(&v);
    assert!(v.set_trashed_single(edited, false));
    assert!(!v.set_trashed_single(edited, false));
    let mixed = Saved::capture(&v);
    v.update(
        edited,
        Metadata {
            modified: 777,
            ..item(3, F::IS_HIDDEN)
        },
    );
    v.move_entry(renamed, Id::ROOT, b"moved")?;
    v.remove(replaced);
    let absent = Saved::capture(&v);
    let new = v.insert(dir, b"new-folder", item(6, F::IS_DIR))?;
    assert_eq!(new, replaced);
    let child = v.insert(new, b"file", item(7, F::empty()))?;
    let after = Saved::capture(&v);
    for flag in [true, false, true] {
        v.set_trashed_subtree(dir, flag);
        v.set_trashed_single(renamed, flag);
        for saved in [&before, &in_trash, &mixed, &absent, &after] {
            saved.check(&v);
        }
    }
    drop(mixed);
    v.remove(child);
    v.remove(dir);
    v.compact_names();
    for saved in [&before, &in_trash, &absent, &after] {
        saved.check(&v);
    }
    Ok(())
}

#[test]
fn independent_snapshots_preserve_missing_and_reused_slots() -> io::Result<()> {
    let mut v = volume("/")?;
    let id = v.insert(Id::ROOT, b"original", item(2, F::empty()))?;
    let original = Saved::capture(&v);
    v.remove(id);
    let absent = Saved::capture(&v);
    let dir = v.insert(Id::ROOT, b"folder", item(3, F::IS_DIR))?;
    assert_eq!(dir, id);
    let nested = v.insert(dir, b"child", item(4, F::IS_SYMLINK))?;
    assert!(!absent.snapshot.view(&v).unwrap().live(nested));
    let folder = Saved::capture(&v);
    v.remove(dir);
    assert_eq!(
        v.insert(Id::ROOT, b"unrelated", item(5, F::empty()))?,
        nested
    );
    assert_eq!(v.insert(Id::ROOT, b"new", item(6, F::empty()))?, id);
    original.check(&v);
    absent.check(&v);
    folder.check(&v);
    drop(original);
    v.move_entry(id, Id::ROOT, b"other")?;
    absent.check(&v);
    folder.check(&v);
    assert!(folder.snapshot.view(&volume("/")?).is_none());
    Ok(())
}

#[test]
fn frozen_directory_links_survive_head_and_middle_detach() -> io::Result<()> {
    for count in [6_u64, 180] {
        let mut v = volume("/Volumes/Source")?;
        let a = v.insert(Id::ROOT, b"left", item(2, F::IS_DIR))?;
        let b = v.insert(Id::ROOT, b"right", item(3, F::IS_DIR))?;
        let mut ids = Vec::new();
        for i in 0..count {
            ids.push(v.insert(a, format!("item-{i}").as_bytes(), item(4 + i, F::empty()))?);
        }
        let before = Saved::capture(&v);
        v.remove(ids[2]);
        before.check(&v);
        let middle = Saved::capture(&v);
        v.remove(*ids.last().unwrap());
        v.move_entry(ids[4], b, b"moved")?;
        v.move_entry(ids[1], a, b"same-parent")?;
        v.insert(a, b"new-head", item(count + 10, F::empty()))?;
        before.check(&v);
        middle.check(&v);
    }
    Ok(())
}

#[test]
fn pinned_volume_and_paths_are_stable_before_the_first_entry_edit() -> io::Result<()> {
    let mut v = volume("/Volumes/Before")?;
    let leaf = v.insert(Id::ROOT, b"file", item(2, F::empty()))?;
    let start = Saved::capture(&v);
    let original = v.volume.clone();
    v.volume.mount = "/Volumes/After".into();
    v.volume.name = "After".into();
    assert_eq!(start.snapshot.view(&v).unwrap().volume(), &original);
    start.check(&v);
    let later = Saved::capture(&v);
    v.move_entry(leaf, Id::ROOT, b"renamed")?;
    later.check(&v);
    start.check(&v);
    Ok(())
}

#[test]
fn historical_path_uses_original_bytes_across_ancestor_moves_and_compaction() -> io::Result<()> {
    for mount in ["/", "/Volumes/开发盘"] {
        let mut v = volume(mount)?;
        let a = v.insert(Id::ROOT, "Straße".as_bytes(), item(2, F::IS_DIR))?;
        let b = v.insert(Id::ROOT, b"tools", item(3, F::IS_DIR))?;
        let nested = v.insert(a, b"Source", item(4, F::IS_DIR))?;
        let file = v.insert(nested, b"old.\xffR", item(5, F::empty()))?;
        let old = Saved::capture(&v);
        v.move_entry(a, b, b"SOURCE")?;
        v.compact_names();
        old.check(&v);
        let moved = Saved::capture(&v);
        v.move_entry(nested, a, b"source")?;
        v.move_entry(file, b, b"main.rs")?;
        v.compact_names();
        old.check(&v);
        moved.check(&v);
        v.remove(a);
        v.compact_names();
        old.check(&v);
        moved.check(&v);
    }
    Ok(())
}

#[test]
fn frozen_hardlinks_keep_prior_owner_across_update_and_subtree_removal() -> io::Result<()> {
    let mut v = volume("/")?;
    let a = v.insert(Id::ROOT, b"left", item(2, F::IS_DIR))?;
    let b = v.insert(Id::ROOT, b"right", item(3, F::IS_DIR))?;
    let owner = v.insert(a, b"payload", item(4, F::empty()))?;
    let other_device = v.insert(b, b"other-device", item(4, F::DATA_DEVICE | F::MULTILINK))?;
    let original = Saved::capture(&v);
    let peer = v.insert(b, b"alias", item(4, F::MULTILINK))?;
    assert!(v.flags(owner).contains(F::MULTILINK));
    assert!(v.flags(peer).contains(F::IS_HARDLINK_DUP));
    let linked = Saved::capture(&v);
    v.update(
        peer,
        Metadata {
            logical: 1_u64 << 39,
            allocated: (1_u64 << 44) + 13,
            created: -88,
            modified: i64::MAX,
            ..item(4, F::MULTILINK)
        },
    );
    assert_eq!(v.logical(owner), 1_u64 << 39);
    assert_eq!(v.allocated(peer), 0);
    assert_eq!(v.logical(other_device), 21);
    let wide = Saved::capture(&v);
    v.remove(a);
    assert_eq!(v.allocated(peer), (1_u64 << 44) + 13);
    assert!(!v.flags(peer).contains(F::IS_HARDLINK_DUP));
    original.check(&v);
    linked.check(&v);
    wide.check(&v);
    Ok(())
}

#[test]
fn saved_directories_keep_pre_batch_totals_and_flags() -> io::Result<()> {
    let mut v = volume("/Users/zack")?;
    let outer = v.insert(Id::ROOT, b"docs", item(2, F::IS_DIR))?;
    let inner = v.insert(outer, b"sub", item(3, F::IS_DIR))?;
    let x = v.insert(inner, b"one", item(4, F::empty()))?;
    let y = v.insert(inner, b"two", item(5, F::empty()))?;
    let clean = Saved::capture(&v);
    v.set_trashed_subtree(outer, true);
    let trashed = Saved::capture(&v);
    v.set_trashed_single(inner, false);
    v.rekey_directory(outer, item(800, F::IS_DIR | F::DATA_DEVICE));
    clean.check(&v);
    trashed.check(&v);
    let start = Saved::capture(&v);
    v.edit_batch(|v| {
        v.update(
            x,
            Metadata {
                logical: 9000,
                ..item(4, F::IS_DATALESS)
            },
        );
        v.update(
            y,
            Metadata {
                allocated: 65536,
                ..item(5, F::IS_HIDDEN)
            },
        );
        v.remove(x);
    });
    assert_eq!(v.logical(Id::ROOT), 22);
    assert_eq!(v.allocated(outer), 65536);
    start.check(&v);
    v.rebuild_rollups();
    v.set_trashed_subtree(outer, false);
    start.check(&v);
    trashed.check(&v);
    clean.check(&v);
    Ok(())
}

#[test]
fn moved_directory_is_independent_of_bounded_dirty_and_reuse_logs() -> io::Result<()> {
    let mut v = volume("/")?;
    let dir = v.insert(Id::ROOT, b"old", item(2, F::IS_DIR))?;
    v.edit_batch(|v| -> io::Result<()> {
        for inode in 3..=4104 {
            v.insert_known_links(
                dir,
                format!("file-{inode}").as_bytes(),
                item(inode, F::empty()),
            )?;
        }
        Ok(())
    })?;
    let before = Saved::capture(&v);
    let revision = v.revision();
    v.move_entry(dir, Id::ROOT, b"new")?;
    assert!(v.dirty_since(revision).is_none());
    before.check(&v);
    v.remove(dir);
    v.edit_batch(|v| -> io::Result<()> {
        for inode in 5000..=9101 {
            v.insert_known_links(
                Id::ROOT,
                format!("other-{inode}").as_bytes(),
                item(inode, F::empty()),
            )?;
        }
        Ok(())
    })?;
    before.check(&v);
    Ok(())
}

#[test]
fn interleaved_readers_reject_rebuilt_and_other_volumes_and_release_out_of_order() -> io::Result<()>
{
    let mut v = volume("/Volumes/project")?;
    let mut rebuilt = volume("/Volumes/project")?;
    let mut other = volume("/Volumes/backup")?;
    other.volume.id = VolumeId(8);
    let slot = v.insert(Id::ROOT, b"main", item(2, F::empty()))?;
    for foreign in [&mut rebuilt, &mut other] {
        assert_eq!(
            foreign.insert(Id::ROOT, b"main", item(2, F::empty()))?,
            slot
        );
    }
    let mut readers = Vec::new();
    for n in 0..512_u32 {
        let saved = Saved::capture(&v);
        assert!(saved.snapshot.view(&rebuilt).is_none());
        assert!(saved.snapshot.view(&other).is_none());
        readers.push(saved);
        if readers.len() > 4 {
            drop(readers.swap_remove((n as usize) % 4));
        }
        match n % 3 {
            0 => {
                v.remove(slot);
                assert_eq!(
                    v.insert(Id::ROOT, b"main", item(10 + u64::from(n), F::empty()))?,
                    slot
                );
            }
            1 => v.move_entry(slot, Id::ROOT, format!("main-{n}.rs").as_bytes())?,
            _ => {
                let mut m = v.metadata(slot);
                m.logical += u64::from(n);
                v.update(slot, m);
                v.compact_names();
            }
        }
        for reader in &readers {
            reader.check(&v);
        }
        if n % 32 == 31 {
            readers.clear();
            v.move_entry(slot, Id::ROOT, b"released")?;
        }
    }
    Ok(())
}
