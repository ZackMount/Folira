use super::{BULK_THRESHOLD, Selection, SelectionSummary, Stamp};
use crate::{
    disk::{Object, Request},
    engine::{Catalog, Engine, Filter},
};
use fs_index::{EntryId as Id, GlobalEntryId as Key, VolumeId, VolumeIndex as Index};
use std::collections::HashSet;
use std::time::{Duration, Instant};

impl Selection {
    pub(crate) fn select_single_for_test(&mut self, key: Key, index: &Index) {
        self.clear();
        self.items.insert(key, Stamp::new(index, key.entry));
        self.primary = Some(key);
        self.primary_stamp = Some(Stamp::new(index, key.entry));
        let is_dir = index.is_dir(key.entry);
        self.summary = SelectionSummary {
            count: 1,
            files: usize::from(!is_dir),
            dirs: usize::from(is_dir),
            logical: index.logical(key.entry),
            allocated: index.allocated(key.entry),
        };
        self.single_volume = Some(key.volume);
        self.revision = self.revision.wrapping_add(1);
    }

    pub(crate) fn select_many_for_test(&mut self, keys: &[Key], index: &Index) {
        self.clear();
        for &key in keys {
            self.items.insert(key, Stamp::new(index, key.entry));
        }
        self.primary = keys.first().copied();
        self.primary_stamp = self.primary.map(|k| Stamp::new(index, k.entry));
        let mut out = SelectionSummary::default();
        for &k in self.items.keys() {
            out.count += 1;
            if index.is_dir(k.entry) {
                out.dirs += 1;
            } else {
                out.files += 1;
            }
            if !self.has_selected_ancestor_in_items(index, k) {
                out.logical = out.logical.saturating_add(index.logical(k.entry));
                out.allocated = out.allocated.saturating_add(index.allocated(k.entry));
            }
        }
        self.summary = out;
        self.single_volume = keys.first().map(|k| k.volume);
        self.revision = self.revision.wrapping_add(1);
    }
}

fn wait_catalog(engine: &Engine, mut pred: impl FnMut(&Catalog) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if pred(&engine.catalog.read().unwrap()) {
            return;
        }
        let _ = engine.notices.recv_timeout(Duration::from_millis(10));
    }
    panic!("timed out waiting for catalog state");
}

#[test]
fn select_all_search_and_tree_cover_all_rows_and_support_bulk_shift_and_toggle() {
    let _registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let root = home.join("scope");
    let dir = root.join("batch");
    std::fs::create_dir_all(&dir).unwrap();
    let file_count = 2_400usize;
    for i in 0..file_count {
        std::fs::write(dir.join(format!("f-{i:04}.rlib")), b"abcd").unwrap();
    }

    let ctx = egui::Context::default();
    let vol = VolumeId(1);
    let mut engine = Engine::new(&ctx, &home, vec![root.clone()]).unwrap();
    engine
        .load(vol, fs_macos::volumes::inspect(&root).unwrap(), false)
        .unwrap();
    wait_catalog(&engine, |c| c.index(vol).is_some());

    let mut filter = Filter {
        enabled: HashSet::from([vol]),
        ..Default::default()
    };
    engine.panels(true, true, false).unwrap();
    let ticket = engine.query(filter.clone()).unwrap();
    wait_catalog(&engine, |c| {
        c.ticket == ticket && !c.rows_pending && c.rows.len() == file_count + 2
    });

    {
        let c = engine.catalog.read().unwrap();
        let v = c.index(vol).unwrap();
        let total_rows = c.rows.len();
        let mut sel = Selection::default();
        sel.select_all_search(&c);
        assert_eq!(sel.len(), total_rows);
        assert_eq!(sel.allocated_bytes(), v.allocated(Id::ROOT));
        assert!(sel.contains(c.at(total_rows - 1)));
        assert!(
            sel.collect_top_level_trash(&c, "changed", "protected")
                .is_err()
        );

        let target = c.at(total_rows - 1);
        sel.select(&c, target, Some(total_rows - 1), egui::Modifiers::COMMAND);
        assert!(!sel.contains(target));
        assert_eq!(sel.len(), total_rows - 1);
        assert_eq!(
            sel.collect_keys(&c, "changed").unwrap().len(),
            total_rows - 1
        );

        sel.clear();
        let end = BULK_THRESHOLD + 200;
        sel.select(&c, c.at(0), Some(0), egui::Modifiers::NONE);
        sel.select(&c, c.at(end), Some(end), egui::Modifiers::SHIFT);
        assert_eq!(sel.len(), end + 1);
        assert!(sel.contains(c.at(end)));
        assert!(!sel.contains(c.at(end + 1)));

        // Incremental marquee growth/shrinkage across the bulk threshold stays exact and
        // deduplicates directory+child bytes cleanly upon marquee release.
        sel.clear();
        sel.select_search_range(&c, Some((0, 120)), 120, false, true);
        assert_eq!(sel.len(), 121);
        sel.select_search_range(&c, Some((0, end)), end, false, false);
        assert_eq!(sel.len(), end + 1);
        assert!(sel.contains(c.at(end)));
        sel.select_search_range(&c, Some((10, end - 50)), end - 50, false, false);
        assert_eq!(sel.len(), end - 59);
        assert!(!sel.contains(c.at(0)));
        assert!(sel.contains(c.at(10)));
        assert!(!sel.contains(c.at(end)));
        sel.end_marquee_with_catalog(&c);
        assert_eq!(sel.len(), end - 59);
    }

    filter.state.text = "ext:rlib".into();
    let ticket = engine.query(filter).unwrap();
    let batch_req = {
        let c = engine.catalog.read().unwrap();
        let v = c.index(vol).unwrap();
        let mut req = Request::new(v);
        req.root = Object::new(v, v.child(Id::ROOT, b"batch").unwrap());
        req
    };
    engine.disk(Some(batch_req)).unwrap();
    wait_catalog(&engine, |c| {
        c.ticket == ticket
            && !c.rows_pending
            && c.rows.len() == file_count
            && c.disk.tree.len() == file_count + 1
    });

    {
        let c = engine.catalog.read().unwrap();
        let mut sel = Selection::default();
        sel.select_all_search(&c);
        assert_eq!(sel.len(), file_count);
        assert!(!sel.contains(Key {
            volume: vol,
            entry: Id::ROOT
        }));
        sel.select_all_tree(&c, vol);
        assert_eq!(sel.len(), file_count + 1);
        let v = c.index(vol).unwrap();
        let batch_id = v.child(Id::ROOT, b"batch").unwrap();
        assert_eq!(sel.allocated_bytes(), v.allocated(batch_id));
    }

    engine.shutdown().unwrap();
}

const VOL: VolumeId = VolumeId(1);

fn fixture(count: usize) -> anyhow::Result<(tempfile::TempDir, Catalog)> {
    use crate::engine::Loaded;
    let home = tempfile::tempdir()?;
    let root = home.path().canonicalize()?;
    let mut coordinator = fs_macos::coordinator::IndexCoordinator::rescan_volume(
        fs_macos::apfs::volume(VOL, &root)?,
        &fs_macos::scanner::ScanProgress::default(),
    )?;
    for i in 0..count {
        coordinator.index.insert(
            Id::ROOT,
            format!("k-{i:05}.txt").as_bytes(),
            fs_index::Metadata {
                inode: 1000 + i as u64,
                logical: 4,
                allocated: 8,
                ..Default::default()
            },
        )?;
    }
    let mut c = Catalog::default();
    c.volumes
        .insert(VOL, Loaded::for_test(coordinator, root.join("index")));
    publish(&mut c, fs_index::sort::SortOrder::Asc);
    Ok((home, c))
}

fn publish(c: &mut Catalog, order: fs_index::sort::SortOrder) {
    let v = c.index(VOL).unwrap();
    let generation = fs_query::executor::Generation::default();
    let rows = fs_query::volumes::VolumeSearch::default()
        .prepare(
            [v],
            &fs_query::parser::parse("ext:txt").unwrap(),
            fs_index::sort::SortColumn::Name,
            order,
            &generation,
            generation.next(),
        )
        .unwrap();
    let mut projection = crate::disk::Projection::default();
    let mut req = Request::new(v);
    req.tree_sort = crate::disk::TreeSort::Name;
    req.tree_order = order;
    projection.build(v, &req, &mut crate::disk::Ordering::default());
    c.disk = std::sync::Arc::new(projection);
    c.rows = rows;
    c.publication += 1;
}

fn index_mut(c: &mut Catalog) -> &mut Index {
    &mut c.volumes.get_mut(&VOL).unwrap().coordinator.index
}

#[test]
fn marquee_tracks_tree_replacement_even_when_epoch_and_count_stay_equal() -> anyhow::Result<()> {
    use fs_index::sort::SortOrder;
    let (_temp, mut c) = fixture(9)?;
    let mut sel = Selection::default();
    let epoch = c.epoch;
    sel.select_tree_range(&c, VOL, Some((2, 9)), 9, false, true);
    assert!(!sel.marquee_needs_update(&c, true));
    let last = c.disk.tree[9].0.id;
    index_mut(&mut c).remove(last);
    publish(&mut c, SortOrder::Asc);
    assert_eq!(c.epoch, epoch);
    assert!(sel.marquee_needs_update(&c, true));
    sel.select_tree_range(&c, VOL, Some((2, 8)), 8, false, false);
    assert_eq!(sel.len(), 7);
    assert!(!sel.contains(Key {
        volume: VOL,
        entry: last
    }));
    sel.select_tree_range(&c, VOL, Some((2, 3)), 3, false, false);
    publish(&mut c, SortOrder::Desc);
    assert!(sel.marquee_needs_update(&c, true));
    sel.select_tree_range(&c, VOL, Some((2, 3)), 3, false, false);
    assert_eq!(sel.len(), 2);
    for row in 2..=3 {
        assert!(sel.contains(Key {
            volume: VOL,
            entry: c.disk.tree[row].0.id
        }));
    }
    assert_eq!(sel.current_tree_row(&c, VOL), Some(3));
    Ok(())
}

#[test]
fn search_marquee_and_anchors_follow_publications_and_shift_follows_identity() -> anyhow::Result<()>
{
    use egui::Modifiers;
    use fs_index::sort::SortOrder;
    let (_temp, mut c) = fixture(10)?;
    let mut sel = Selection::default();
    let key = c.at(1);
    sel.select_search_range(&c, Some((1, 3)), 3, false, true);
    assert!(!sel.marquee_needs_update(&c, false));
    publish(&mut c, SortOrder::Desc);
    assert!(sel.marquee_needs_update(&c, false));
    sel.select_search_range(&c, Some((1, 3)), 3, false, false);
    assert_eq!(sel.len(), 3);
    assert!(!sel.contains(key));
    for row in 1..=3 {
        assert!(sel.contains(c.at(row)));
    }
    sel.end_marquee_with_catalog(&c);
    sel.select(&c, c.at(1), Some(1), Modifiers::NONE);
    publish(&mut c, SortOrder::Asc);
    assert_eq!(sel.current_search_row(&c), Some(8));
    c.result_dirty = true;
    sel.select(&c, c.at(5), Some(5), Modifiers::SHIFT);
    assert_eq!(sel.len(), 4);
    for row in 5..=8 {
        assert!(sel.contains(c.at(row)));
    }
    sel.select_tree(&c, key, Some(2), Modifiers::NONE);
    publish(&mut c, SortOrder::Desc);
    assert_eq!(sel.current_tree_row(&c, VOL), Some(9));
    let key2 = Key {
        volume: VOL,
        entry: c.disk.tree[7].0.id,
    };
    sel.select_tree(&c, key2, Some(7), Modifiers::SHIFT);
    assert_eq!(sel.len(), 3);
    assert!(sel.contains(key));
    assert!(sel.contains(key2));
    Ok(())
}

#[test]
fn additive_marquee_does_not_restore_reused_slots_or_stale_shift_anchor() -> anyhow::Result<()> {
    use egui::Modifiers;
    use fs_index::sort::SortOrder;
    let (_temp, mut c) = fixture(10)?;
    let mut sel = Selection::default();
    let old = c.at(0);
    sel.select(&c, old, Some(0), Modifiers::NONE);
    sel.select_search_range(&c, Some((4, 4)), 4, true, true);
    let old_anchor = c.at(4);
    index_mut(&mut c).remove(old.entry);
    index_mut(&mut c).remove(old_anchor.entry);
    for i in [4, 0] {
        index_mut(&mut c).insert(
            Id::ROOT,
            format!("k-{i:05}.txt").as_bytes(),
            fs_index::Metadata {
                inode: 90 + i,
                ..Default::default()
            },
        )?;
    }
    sel.retain(&c);
    sel.select(&c, c.at(7), Some(7), Modifiers::SHIFT);
    assert_eq!(sel.len(), 1);
    sel.select(&c, c.at(0), Some(0), Modifiers::NONE);
    sel.select_search_range(&c, Some((4, 4)), 4, true, true);
    let replaced = c.at(0);
    index_mut(&mut c).remove(replaced.entry);
    index_mut(&mut c).insert(
        Id::ROOT,
        b"other.txt",
        fs_index::Metadata {
            inode: 150,
            ..Default::default()
        },
    )?;
    publish(&mut c, SortOrder::Asc);
    sel.retain(&c);
    sel.select_search_range(&c, Some((4, 5)), 5, true, false);
    assert_eq!(sel.len(), 2);
    assert!(!sel.contains(replaced));
    Ok(())
}

#[test]
fn late_trash_item_and_completion_batches_use_the_entire_selection() -> anyhow::Result<()> {
    let (_temp, mut c) = fixture(2600)?;
    let mut sel = Selection::default();
    sel.select_all_search(&c);
    let user = sel.user_revision();
    assert_eq!(sel.trash_state(&c), (false, false));
    let first = c.at(0);
    let last = c.at(2599);
    assert!(index_mut(&mut c).set_trashed_single(last.entry, true));
    assert_eq!(sel.trash_state(&c), (true, false));
    assert!(!sel.collect_keys_limit(&c, 256).contains(&last));
    sel.remove_completed(&c, &[first, first]);
    assert_eq!(sel.len(), 2599);
    assert_eq!(sel.user_revision(), user);
    sel.retain(&c);
    assert_eq!(sel.user_revision(), user);
    sel.remove_completed(&c, &[last]);
    assert_eq!(sel.len(), 2598);
    assert_eq!(sel.trash_state(&c), (false, false));
    assert_ne!(sel.primary_current(&c), Some(first));
    sel.select(&c, c.at(10), Some(10), egui::Modifiers::NONE);
    assert_ne!(sel.user_revision(), user);
    Ok(())
}

#[test]
fn completed_parent_removes_only_its_descendants_from_mixed_selections() -> anyhow::Result<()> {
    let (_temp, mut c) = fixture(2)?;
    let unaffected = c.at(0);
    let v = index_mut(&mut c);
    let directory = fs_index::Metadata {
        inode: 10,
        flags: fs_index::EntryFlags::IS_DIR,
        ..Default::default()
    };
    let parent = v.insert(Id::ROOT, b"parent", directory)?;
    let nested = v.insert(
        parent,
        b"folder",
        fs_index::Metadata {
            inode: 11,
            ..directory
        },
    )?;
    let mut children = vec![parent, nested];
    for i in 0..3000 {
        children.push(v.insert(
            nested,
            format!("src-{i}.rs").as_bytes(),
            fs_index::Metadata {
                inode: 5000 + i,
                logical: 4,
                allocated: 8,
                ..Default::default()
            },
        )?);
    }
    v.set_trashed_subtree(parent, true);
    for n in [4, 2100, children.len()] {
        let mut sel = Selection::default();
        let mut ids = children[..n].to_vec();
        ids.push(unaffected.entry);
        sel.select_entries(&c, VOL, &ids, Some(parent), false, true);
        sel.end_marquee_with_catalog(&c);
        assert_eq!(sel.len(), n + 1);
        let user = sel.user_revision();
        assert_eq!(sel.trash_state(&c), (true, false));
        sel.remove_completed(
            &c,
            &[Key {
                volume: VOL,
                entry: parent,
            }],
        );
        assert_eq!(sel.user_revision(), user);
        assert_eq!(sel.len(), 1);
        assert_eq!(sel.collect_keys(&c, "changed")?, vec![unaffected]);
        assert_eq!(sel.primary_current(&c), Some(unaffected));
        assert_eq!(sel.trash_state(&c), (false, false));
    }
    Ok(())
}

#[test]
fn non_additive_marquee_discards_unselected_volume_masks() -> anyhow::Result<()> {
    use fs_index::sort::{SortColumn, SortOrder};
    let (_home, mut c) = fixture(8)?;
    let (_other, mut second) = fixture(6)?;
    let other = VolumeId(2);
    let mut loaded = second.volumes.remove(&VOL).unwrap();
    loaded.coordinator.index.volume.id = other;
    c.volumes.insert(other, loaded);
    let g = fs_query::executor::Generation::default();
    c.rows = fs_query::volumes::VolumeSearch::default().prepare(
        c.volumes.values().map(crate::engine::Loaded::index),
        &fs_query::parser::parse("")?,
        SortColumn::Name,
        SortOrder::Asc,
        &g,
        g.next(),
    )?;

    let mut selected = Selection::default();
    for panel in 0..3 {
        selected.select_all_search(&c);
        assert_eq!(selected.len(), 16);
        let row = c
            .page(0..c.rows.len())
            .position(|k| k.volume == VOL && k.entry == Id(1))
            .unwrap();
        match panel {
            0 => selected.select_search_range(&c, Some((row, row)), row, false, true),
            1 => selected.select_tree_range(&c, VOL, Some((1, 1)), 1, false, true),
            _ => selected.select_entries(&c, VOL, &[Id(1)], Some(Id(1)), false, true),
        }
        selected.end_marquee_with_catalog(&c);
        assert_eq!(selected.len(), 1);
        let (volumes, snapshot) = selected.freeze(&c).expect("valid single-volume export");
        assert_eq!(volumes, [VOL]);
        assert!(snapshot.contains(c.at(row)));
    }
    Ok(())
}

#[test]
fn bulk_selection_invalidates_rekeyed_objects_not_ordinary_edits() -> anyhow::Result<()> {
    use fs_index::EntryFlags as F;
    let (_home, mut c) = fixture(8)?;
    let mut files = Selection::default();
    let mut full = Selection::default();
    files.select_all_search(&c);
    full.select_all_tree(&c, VOL);
    assert_eq!((files.len(), full.len()), (8, 9));
    let v = index_mut(&mut c);
    let mut updated = v.metadata(Id(1));
    updated.modified += 10;
    updated.logical += 10;
    v.update(Id(1), updated);
    v.move_entry(Id(2), Id::ROOT, b"renamed.txt")?;
    for selection in [&mut files, &mut full] {
        selection.retain(&c);
        assert!(selection.freeze(&c).is_some());
    }
    assert_eq!((files.len(), full.len()), (8, 9));
    let v = index_mut(&mut c);
    v.edit_batch(|v| {
        let mut changed = v.metadata(Id(3));
        changed.created += 1;
        v.update(Id(3), changed);
        let mut changed = v.metadata(Id(4));
        changed.flags.toggle(F::DATA_DEVICE);
        v.update(Id(4), changed);
    });
    for selection in [&mut files, &mut full] {
        assert!(selection.freeze(&c).is_none());
        selection.retain(&c);
        assert!(selection.freeze(&c).is_some());
        for id in 1..=8 {
            let key = Key {
                volume: VOL,
                entry: Id(id),
            };
            assert_eq!(selection.contains(key), !matches!(id, 3 | 4));
        }
    }
    assert_eq!((files.len(), full.len()), (6, 7));
    Ok(())
}
