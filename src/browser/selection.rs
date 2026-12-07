use super::volume_set::VolumeSet;
use crate::{disk::Object, engine::Catalog};
use anyhow::{Result, ensure};
use fs_index::{EntryId as Id, GlobalEntryId as Key, VolumeId, VolumeIndex as Index};
use std::collections::{BTreeMap, HashMap};

/// Switch range selections above this size to a per-volume bitset (`~512 KB` for 4M entries)
/// instead of per-entry `HashMap` allocations.
const BULK_THRESHOLD: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub instance: u64,
    pub object: Object,
}

impl Stamp {
    pub fn new(v: &Index, id: Id) -> Self {
        Self {
            instance: v.revision().0,
            object: Object::new(v, id),
        }
    }

    pub fn current(self, v: &Index) -> bool {
        self.instance == v.revision().0 && self.object.current(v)
    }
}

#[derive(Default)]
pub struct Selection {
    /// Explicit selection for single-click and small multi-selects.
    /// Invariant: no key's volume exists in both `items` and `bulk`.
    items: HashMap<Key, Stamp>,
    /// Compact per-volume sets for unlimited `Cmd+A` and large `Shift+Click` ranges.
    bulk: HashMap<VolumeId, VolumeSet>,
    /// Temporary snapshot kept only while an additive (`Cmd+drag`) marquee is in progress.
    marquee_base: Option<(HashMap<Key, Stamp>, HashMap<VolumeId, VolumeSet>)>,
    pub primary: Option<Key>,
    primary_stamp: Option<Stamp>,
    total_count: usize,
    total_bytes: u64,
    pub anchor: Option<(usize, Key)>,
    pub search_cursor: Option<usize>,
    pub tree_anchor: Option<(usize, Key)>,
    pub scroll_tree: bool,
    pub scroll_tree_row: Option<usize>,
    pub scroll_search: Option<usize>,
    pub scroll_ext: Option<usize>,
    pub search_horiz_delta: f32,
}

impl Selection {
    #[must_use]
    pub fn len(&self) -> usize {
        self.total_count
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.total_count == 0
    }

    #[must_use]
    pub fn allocated_bytes(&self) -> u64 {
        self.total_bytes
    }

    #[must_use]
    pub fn contains(&self, key: Key) -> bool {
        if let Some(set) = self.bulk.get(&key.volume) {
            set.contains(key.entry)
        } else {
            self.items.contains_key(&key)
        }
    }

    #[must_use]
    pub fn primary_current(&self, c: &Catalog) -> Option<Key> {
        let key = self.primary?;
        let stamp = self.primary_stamp?;
        let v = c.index(key.volume)?;
        (self.contains(key) && stamp.current(v)).then_some(key)
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.bulk.clear();
        self.marquee_base = None;
        self.primary = None;
        self.primary_stamp = None;
        self.total_count = 0;
        self.total_bytes = 0;
        self.anchor = None;
        self.search_cursor = None;
        self.tree_anchor = None;
    }

    pub fn end_marquee(&mut self) {
        self.marquee_base = None;
    }

    pub fn retain(&mut self, c: &Catalog) {
        self.items
            .retain(|key, stamp| c.index(key.volume).is_some_and(|v| stamp.current(v)));
        self.bulk
            .retain(|&vol, set| c.index(vol).is_some_and(|v| set.retain(v)));
        if self.primary_current(c).is_none() {
            let next = self.first_live_key(c);
            self.set_primary(c, next);
        }
        self.refresh_summary(c);
    }

    pub fn select(
        &mut self,
        c: &Catalog,
        key: Key,
        row: Option<usize>,
        modifiers: egui::Modifiers,
    ) {
        self.marquee_base = None;
        if !modifiers.command {
            self.items.clear();
            self.bulk.clear();
        }
        if modifiers.shift
            && !c.rows_pending
            && let (Some(end), Some((start, anchor))) = (row, self.anchor)
            && end < c.rows.len()
            && start < c.rows.len()
            && c.at(start) == anchor
        {
            let range = start.min(end)..start.max(end) + 1;
            let use_bulk = range.len() > BULK_THRESHOLD || !self.bulk.is_empty();
            for k in c.page(range) {
                if c.live(k) {
                    if use_bulk {
                        self.insert_bulk_key(c, k);
                    } else {
                        self.insert_key(c, k);
                    }
                }
            }
        } else {
            self.anchor = row.map(|i| (i, key));
            if modifiers.command && self.contains(key) {
                self.remove_key(c, key);
            } else {
                self.insert_key(c, key);
            }
        }
        self.search_cursor = row;
        let next_primary = if self.contains(key) {
            Some(key)
        } else {
            self.first_live_key(c)
        };
        self.set_primary(c, next_primary);
        self.refresh_summary(c);
    }

    pub fn select_tree(
        &mut self,
        c: &Catalog,
        key: Key,
        row: Option<usize>,
        modifiers: egui::Modifiers,
    ) {
        self.marquee_base = None;
        if !modifiers.command {
            self.items.clear();
            self.bulk.clear();
        }
        if modifiers.shift
            && let (Some(end), Some((start, anchor))) = (row, self.tree_anchor)
            && end < c.disk.tree.len()
            && start < c.disk.tree.len()
            && c.disk.tree[start].0.id == anchor.entry
            && anchor.volume == key.volume
            && let Some(v) = c.index(key.volume)
        {
            let slice = &c.disk.tree[start.min(end)..=start.max(end)];
            let use_bulk = slice.len() > BULK_THRESHOLD || !self.bulk.is_empty();
            for &(obj, _) in slice {
                if obj.current(v) {
                    let k = Key {
                        volume: key.volume,
                        entry: obj.id,
                    };
                    if use_bulk {
                        self.insert_bulk_key(c, k);
                    } else {
                        self.insert_key(c, k);
                    }
                }
            }
        } else {
            self.tree_anchor = row.map(|i| (i, key));
            if modifiers.command && self.contains(key) {
                self.remove_key(c, key);
            } else {
                self.insert_key(c, key);
            }
        }
        self.search_cursor = row;
        let next_primary = if self.contains(key) {
            Some(key)
        } else {
            self.first_live_key(c)
        };
        self.set_primary(c, next_primary);
        self.refresh_summary(c);
    }

    /// Truly select every row in the current Search results with no item cap.
    /// Full-volume queries use `O(1)` memory; filtered queries use a `1 bit / slot` bitset.
    pub fn select_all_search(&mut self, c: &Catalog) {
        if c.rows_pending || c.rows.is_empty() {
            return;
        }
        self.marquee_base = None;
        self.items.clear();
        self.bulk.clear();
        c.rows.for_each_source(|vol, ids| {
            if let Some(v) = c.index(vol)
                && let Some(set) = VolumeSet::from_ids(v, ids)
            {
                self.bulk.insert(vol, set);
            }
        });
        let first_key = c.page(0..c.rows.len()).find(|&k| c.live(k));
        self.set_primary(c, first_key);
        self.anchor = first_key.map(|k| (0, k));
        self.search_cursor = first_key.map(|_| 0);
        self.refresh_summary(c);
    }

    /// Truly select every visible row in the current Disk Tree with no item cap.
    pub fn select_all_tree(&mut self, c: &Catalog, volume: VolumeId) {
        if c.disk.tree.is_empty() {
            return;
        }
        let Some(v) = c.index(volume) else {
            return;
        };
        self.marquee_base = None;
        self.items.clear();
        self.bulk.clear();
        let ids: Vec<Id> = c
            .disk
            .tree
            .iter()
            .filter_map(|&(obj, _)| obj.current(v).then_some(obj.id))
            .collect();
        let first_key = ids.first().map(|&entry| Key { volume, entry });
        if let Some(set) = VolumeSet::from_ids(v, &ids) {
            self.bulk.insert(volume, set);
        }
        self.set_primary(c, first_key);
        self.tree_anchor = first_key.map(|k| (0, k));
        self.refresh_summary(c);
    }

    pub fn select_search_range(
        &mut self,
        c: &Catalog,
        range: Option<(usize, usize)>,
        primary_row: usize,
        additive: bool,
        begin: bool,
    ) {
        if c.rows_pending || c.rows.is_empty() {
            return;
        }
        self.prepare_marquee(additive, begin);
        let mut next_primary = None;
        if let Some((start, end)) = range
            && start <= end
            && start < c.rows.len()
        {
            let clamped_end = end.min(c.rows.len() - 1);
            let span = start..clamped_end + 1;
            let use_bulk = span.len() > BULK_THRESHOLD || !self.bulk.is_empty();
            for k in c.page(span) {
                if c.live(k) {
                    if use_bulk {
                        self.insert_bulk_key(c, k);
                    } else {
                        self.insert_key(c, k);
                    }
                }
            }
            let p_row = primary_row.clamp(start, clamped_end);
            let p_key = c.at(p_row);
            if begin {
                self.anchor = Some((p_row, p_key));
            }
            self.search_cursor = Some(p_row);
            if self.contains(p_key) {
                next_primary = Some(p_key);
            }
        }
        let chosen = next_primary.or_else(|| self.first_live_key(c));
        self.set_primary(c, chosen);
        self.refresh_summary(c);
    }

    pub fn select_tree_range(
        &mut self,
        c: &Catalog,
        volume: VolumeId,
        range: Option<(usize, usize)>,
        primary_row: usize,
        additive: bool,
        begin: bool,
    ) {
        if c.disk.tree.is_empty() {
            return;
        }
        let Some(v) = c.index(volume) else {
            return;
        };
        self.prepare_marquee(additive, begin);
        let mut next_primary = None;
        if let Some((start, end)) = range
            && start <= end
            && start < c.disk.tree.len()
        {
            let clamped_end = end.min(c.disk.tree.len() - 1);
            let slice = &c.disk.tree[start..=clamped_end];
            let use_bulk = slice.len() > BULK_THRESHOLD || !self.bulk.is_empty();
            for &(obj, _) in slice {
                if obj.current(v) {
                    let k = Key {
                        volume,
                        entry: obj.id,
                    };
                    if use_bulk {
                        self.insert_bulk_key(c, k);
                    } else {
                        self.insert_key(c, k);
                    }
                }
            }
            let p_row = primary_row.clamp(start, clamped_end);
            let p_key = Key {
                volume,
                entry: c.disk.tree[p_row].0.id,
            };
            if begin {
                self.tree_anchor = Some((p_row, p_key));
            }
            self.search_cursor = Some(p_row);
            if self.contains(p_key) {
                next_primary = Some(p_key);
            }
        }
        let chosen = next_primary.or_else(|| self.first_live_key(c));
        self.set_primary(c, chosen);
        self.refresh_summary(c);
    }

    pub fn select_entries(
        &mut self,
        c: &Catalog,
        volume: VolumeId,
        entries: &[Id],
        primary: Option<Id>,
        additive: bool,
        begin: bool,
    ) {
        self.prepare_marquee(additive, begin);
        if let Some(v) = c.index(volume) {
            let use_bulk = entries.len() > BULK_THRESHOLD || !self.bulk.is_empty();
            for &entry in entries {
                if (entry.0 as usize) < v.slots() && v.live(entry) {
                    let k = Key { volume, entry };
                    if use_bulk {
                        self.insert_bulk_key(c, k);
                    } else {
                        self.insert_key(c, k);
                    }
                }
            }
        }
        let next_primary = primary
            .map(|entry| Key { volume, entry })
            .filter(|&k| self.contains(k))
            .or_else(|| self.first_live_key(c));
        self.set_primary(c, next_primary);
        self.refresh_summary(c);
    }

    fn prepare_marquee(&mut self, additive: bool, begin: bool) {
        if additive {
            if begin || self.marquee_base.is_none() {
                self.marquee_base = Some((self.items.clone(), self.bulk.clone()));
            }
            if let Some((base_items, base_bulk)) = &self.marquee_base {
                self.items = base_items.clone();
                self.bulk = base_bulk.clone();
            }
        } else {
            self.marquee_base = None;
            self.items.clear();
            self.bulk.clear();
        }
    }

    /// Collect up to `limit` live selected keys for bounded OS operations (e.g. native file drag).
    #[must_use]
    pub fn collect_keys_limit(&self, c: &Catalog, limit: usize) -> Vec<Key> {
        let mut out = Vec::with_capacity(self.total_count.min(limit));
        for (&k, &stamp) in &self.items {
            if out.len() >= limit {
                return out;
            }
            if c.index(k.volume).is_some_and(|v| stamp.current(v)) {
                out.push(k);
            }
        }
        let ordered: BTreeMap<VolumeId, &VolumeSet> =
            self.bulk.iter().map(|(&vol, set)| (vol, set)).collect();
        for (vol, set) in ordered {
            if out.len() >= limit {
                break;
            }
            if let Some(v) = c.index(vol)
                && v.revision().0 == set.identity()
            {
                set.collect_live_limit(v, vol, limit, &mut out);
            }
        }
        out
    }

    /// Collect all live selected keys after verifying volume identities and entry stamps.
    pub fn collect_keys(&self, c: &Catalog, changed_msg: &str) -> Result<Vec<Key>> {
        let mut out = Vec::with_capacity(self.items.len());
        for (&k, &stamp) in &self.items {
            let loaded = c
                .volumes
                .get(&k.volume)
                .ok_or_else(|| anyhow::anyhow!("{changed_msg}"))?;
            ensure!(stamp.current(loaded.index()), "{changed_msg}");
            out.push(k);
        }
        let ordered: BTreeMap<VolumeId, &VolumeSet> =
            self.bulk.iter().map(|(&vol, set)| (vol, set)).collect();
        for (vol, set) in ordered {
            let loaded = c
                .volumes
                .get(&vol)
                .ok_or_else(|| anyhow::anyhow!("{changed_msg}"))?;
            let v = loaded.index();
            ensure!(v.revision().0 == set.identity(), "{changed_msg}");
            set.collect_live(v, vol, &mut out);
        }
        Ok(out)
    }

    /// Collect only top-level selected entries (deduplicating descendants of selected folders)
    /// for Trash confirmation; fails fast if any volume root is selected.
    pub fn collect_top_level_trash(
        &self,
        c: &Catalog,
        changed_msg: &str,
        protected_msg: &str,
    ) -> Result<Vec<(Key, u64)>> {
        for &vol in self.bulk.keys() {
            if self.contains(Key {
                volume: vol,
                entry: Id::ROOT,
            }) {
                anyhow::bail!("{protected_msg}");
            }
        }
        let mut out = Vec::new();
        for (&k, &stamp) in &self.items {
            let loaded = c
                .volumes
                .get(&k.volume)
                .ok_or_else(|| anyhow::anyhow!("{changed_msg}"))?;
            let v = loaded.index();
            ensure!(stamp.current(v), "{changed_msg}");
            ensure!(k.entry != Id::ROOT, "{protected_msg}");
            if !self.has_selected_ancestor_in_items(v, k) {
                out.push((k, v.allocated(k.entry)));
            }
        }
        let ordered: BTreeMap<VolumeId, &VolumeSet> =
            self.bulk.iter().map(|(&vol, set)| (vol, set)).collect();
        for (vol, set) in ordered {
            let loaded = c
                .volumes
                .get(&vol)
                .ok_or_else(|| anyhow::anyhow!("{changed_msg}"))?;
            let v = loaded.index();
            ensure!(v.revision().0 == set.identity(), "{changed_msg}");
            set.collect_top_level(v, vol, &mut out);
        }
        Ok(out)
    }

    #[cfg(test)]
    pub(crate) fn select_single_for_test(&mut self, key: Key, index: &Index) {
        self.clear();
        self.items.insert(key, Stamp::new(index, key.entry));
        self.primary = Some(key);
        self.primary_stamp = Some(Stamp::new(index, key.entry));
        self.total_count = 1;
        self.total_bytes = index.allocated(key.entry);
    }

    fn set_primary(&mut self, c: &Catalog, key: Option<Key>) {
        self.primary = key;
        self.primary_stamp = key.and_then(|k| {
            let v = c.index(k.volume)?;
            c.live(k).then(|| Stamp::new(v, k.entry))
        });
    }

    fn insert_key(&mut self, c: &Catalog, key: Key) {
        let Some(v) = c.index(key.volume) else {
            return;
        };
        if let Some(set) = self.bulk.get_mut(&key.volume) {
            set.insert(v, key.entry);
        } else {
            self.items.insert(key, Stamp::new(v, key.entry));
        }
    }

    fn insert_bulk_key(&mut self, c: &Catalog, key: Key) {
        let Some(v) = c.index(key.volume) else {
            return;
        };
        if !self.bulk.contains_key(&key.volume) {
            let mut set = VolumeSet::empty_bits(v);
            self.items.retain(|&existing, _| {
                if existing.volume != key.volume {
                    return true;
                }
                if (existing.entry.0 as usize) < v.slots() && v.live(existing.entry) {
                    set.insert(v, existing.entry);
                }
                false
            });
            self.bulk.insert(key.volume, set);
        }
        if let Some(set) = self.bulk.get_mut(&key.volume) {
            set.insert(v, key.entry);
        }
    }

    fn remove_key(&mut self, c: &Catalog, key: Key) {
        self.items.remove(&key);
        if let Some(set) = self.bulk.get_mut(&key.volume) {
            set.remove(key.entry);
            let empty = c.index(key.volume).is_none_or(|v| set.is_empty_for(v));
            if empty {
                self.bulk.remove(&key.volume);
            }
        }
    }

    fn first_live_key(&self, c: &Catalog) -> Option<Key> {
        if let Some(&k) = self.items.keys().find(|&&k| c.live(k)) {
            return Some(k);
        }
        let ordered: BTreeMap<VolumeId, &VolumeSet> =
            self.bulk.iter().map(|(&vol, set)| (vol, set)).collect();
        for (vol, set) in ordered {
            if let Some(v) = c.index(vol)
                && let Some(entry) = set.first_live(v)
            {
                return Some(Key { volume: vol, entry });
            }
        }
        None
    }

    fn has_selected_ancestor_in_items(&self, v: &Index, key: Key) -> bool {
        let mut id = key.entry;
        while id != Id::ROOT {
            let parent = v.parent(id);
            if parent == Id::NONE || parent == id {
                break;
            }
            if self.items.contains_key(&Key {
                volume: key.volume,
                entry: parent,
            }) {
                return true;
            }
            id = parent;
        }
        false
    }

    fn refresh_summary(&mut self, c: &Catalog) {
        let mut count = 0usize;
        let mut bytes = 0u64;
        for &k in self.items.keys() {
            if let Some(v) = c.index(k.volume)
                && c.live(k)
            {
                count += 1;
                if !self.has_selected_ancestor_in_items(v, k) {
                    bytes = bytes.saturating_add(v.allocated(k.entry));
                }
            }
        }
        for (&vol, set) in &self.bulk {
            if let Some(v) = c.index(vol) {
                let (vc, vb) = set.summary(v);
                count = count.saturating_add(vc);
                bytes = bytes.saturating_add(vb);
            }
        }
        self.total_count = count;
        self.total_bytes = bytes;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        disk::Request,
        engine::{Engine, Filter},
    };
    use std::collections::HashSet;
    use std::time::{Duration, Instant};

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
        }

        filter.text = "ext:rlib".into();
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
}
