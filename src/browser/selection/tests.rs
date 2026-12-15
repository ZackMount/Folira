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
