mod collect;
mod marquee;
mod rows;

use super::volume_set::{SelectionSummary, VolumeSet};
use crate::{disk::Object, engine::Catalog};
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
    marquee_order: Option<marquee::Order>,
    marquee_span: Option<(usize, usize)>,
    /// True when a live bulk marquee used O(1) raw totals and should deduplicate bytes on release.
    marquee_deferred_summary: bool,
    pub primary: Option<Key>,
    primary_stamp: Option<Stamp>,
    summary: SelectionSummary,
    single_volume: Option<VolumeId>,
    revision: u64,
    user_revision: u64,
    anchor_stamp: Option<Stamp>,
    tree_anchor_stamp: Option<Stamp>,
    tree_cursor: Option<usize>,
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
        self.summary.count
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.summary.count == 0
    }

    #[must_use]
    pub fn allocated_bytes(&self) -> u64 {
        self.summary.allocated
    }

    #[must_use]
    pub fn summary(&self) -> SelectionSummary {
        self.summary
    }

    #[must_use]
    pub fn single_volume(&self) -> Option<VolumeId> {
        self.single_volume
    }

    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn user_revision(&self) -> u64 {
        self.user_revision
    }

    fn user_changed(&mut self) {
        self.user_revision = self.user_revision.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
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

    pub(crate) fn explicit_keys(&self) -> Option<Vec<Key>> {
        if !self.bulk.is_empty() {
            return None;
        }
        let mut keys: Vec<_> = self.items.keys().copied().collect();
        keys.sort_unstable_by_key(|k| (k.volume, k.entry));
        Some(keys)
    }
    pub(crate) fn all_paths(&self, volume: VolumeId) -> bool {
        matches!(self.bulk.get(&volume), Some(VolumeSet::All { .. }))
    }
    pub(crate) fn freeze(&self, c: &Catalog) -> Option<(Vec<VolumeId>, Self)> {
        if self
            .items
            .iter()
            .any(|(k, s)| !c.index(k.volume).is_some_and(|v| s.current(v)))
        {
            return None;
        }
        // A deletion can land between the last selection refresh and this
        // command without changing the slot count or the reuse epoch.
        let mut bulk = self.bulk.clone();
        let mut live = self.items.len();
        for (&vol, set) in &mut bulk {
            let v = c.index(vol)?;
            if !set.current(v) || !set.retain(v) {
                return None;
            }
            live += match set {
                VolumeSet::All { excluded, .. } => v.count() - excluded.len(),
                VolumeSet::Bits { count, .. } => *count,
            };
        }
        if live != self.len() {
            return None;
        }
        let mut volumes: Vec<_> = self
            .items
            .keys()
            .map(|k| k.volume)
            .chain(self.bulk.keys().copied())
            .collect();
        volumes.sort_unstable();
        volumes.dedup();
        Some((
            volumes,
            Self {
                items: self.items.clone(),
                bulk,
                revision: self.revision,
                summary: self.summary,
                ..Self::default()
            },
        ))
    }
    pub fn clear(&mut self) {
        self.items.clear();
        self.bulk.clear();
        self.end_marquee();
        self.marquee_deferred_summary = false;
        self.primary = None;
        self.primary_stamp = None;
        self.summary = SelectionSummary::default();
        self.single_volume = None;
        self.user_changed();
        self.anchor = None;
        self.tree_cursor = None;
        self.anchor_stamp = None;
        self.tree_anchor_stamp = None;
        self.search_cursor = None;
        self.tree_anchor = None;
    }

    pub fn retain(&mut self, c: &Catalog) {
        let count = self.len();
        if let Some((items, bulk)) = &mut self.marquee_base {
            items.retain(|key, stamp| c.index(key.volume).is_some_and(|v| stamp.current(v)));
            bulk.retain(|&vol, set| c.index(vol).is_some_and(|v| set.retain(v)));
        }
        self.items
            .retain(|key, stamp| c.index(key.volume).is_some_and(|v| stamp.current(v)));
        self.bulk
            .retain(|&vol, set| c.index(vol).is_some_and(|v| set.retain(v)));
        if self.primary_current(c).is_none() {
            let next = self.first_live_key(c);
            self.set_primary(c, next);
        }
        self.refresh_summary_inner(c, self.marquee_deferred_summary);
        // Retention can only remove keys. Metadata edits do not change membership.
        if self.len() != count {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// A batch receipt changes membership, but does not supersede the user's next receipt.
    pub fn remove_completed(&mut self, c: &Catalog, keys: &[Key]) {
        let mut removed = false;
        let mut folders = HashMap::<VolumeId, std::collections::HashSet<Id>>::new();
        for &key in keys {
            if self.contains(key) {
                if let Some(v) = c.index(key.volume)
                    && v.is_dir(key.entry)
                    && v.child_count(key.entry) != 0
                {
                    folders.entry(key.volume).or_default().insert(key.entry);
                }
                self.remove_key(c, key);
                removed = true;
            }
        }
        for (volume, roots) in folders {
            let v = c.volumes[&volume].index();
            // Moving a folder to Trash keeps its descendants live at the old index path.
            // Match the already-deduplicated batch once per volume, not once per key.
            let covered = |mut id: Id| {
                while id != Id::ROOT {
                    id = v.parent(id);
                    if roots.contains(&id) {
                        return true;
                    }
                }
                false
            };
            if let Some(set) = self.bulk.get_mut(&volume) {
                set.remove_descendants(v, &roots, covered);
                if set.is_empty_for(v) {
                    self.bulk.remove(&volume);
                }
            } else {
                self.items
                    .retain(|k, _| k.volume != volume || !covered(k.entry));
            }
        }
        if removed {
            if self.primary_current(c).is_none() {
                self.set_primary(c, self.first_live_key(c));
            }
            self.refresh_summary_inner(c, false);
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn select(
        &mut self,
        c: &Catalog,
        key: Key,
        row: Option<usize>,
        modifiers: egui::Modifiers,
    ) {
        self.end_marquee();
        self.marquee_deferred_summary = false;
        if !modifiers.command {
            self.items.clear();
            self.bulk.clear();
        }
        if modifiers.shift
            && !c.rows_pending
            && let Some(end) = row
            && end < c.rows.len()
            && c.at(end) == key
            && let Some(start) = self.search_anchor_row(c)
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
            self.set_search_anchor(c, row, key);
            if modifiers.command && self.contains(key) {
                self.remove_key(c, key);
            } else {
                self.insert_key(c, key);
            }
        }
        self.tree_cursor = None;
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
        self.end_marquee();
        self.marquee_deferred_summary = false;
        if !modifiers.command {
            self.items.clear();
            self.bulk.clear();
        }
        if modifiers.shift
            && let Some(end) = row
            && c.disk.tree.get(end).is_some_and(|r| r.0.id == key.entry)
            && let Some(start) = self.tree_anchor_row(c, key.volume)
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
            self.set_tree_anchor(c, row, key);
            if modifiers.command && self.contains(key) {
                self.remove_key(c, key);
            } else {
                self.insert_key(c, key);
            }
        }
        self.tree_cursor = row;
        self.search_cursor = None;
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
        self.end_marquee();
        self.marquee_deferred_summary = false;
        self.items.clear();
        self.bulk.clear();
        c.rows.for_each_partition(|vol, ids, hidden| {
            if let Some(v) = c.index(vol)
                && let Some(set) = VolumeSet::from_partition(v, ids, hidden)
            {
                self.bulk.insert(vol, set);
            }
        });
        let first_key = c.page(0..c.rows.len()).find(|&k| c.live(k));
        self.set_primary(c, first_key);
        if let Some(key) = first_key {
            self.set_search_anchor(c, Some(0), key);
        }
        self.tree_cursor = None;
        self.search_cursor = first_key.map(|_| 0);
        self.refresh_summary(c);
    }

    /// Truly select every visible row in the current Disk Tree with no item cap.
    pub fn select_all_tree(&mut self, c: &Catalog, volume: VolumeId) {
        if c.disk.tree.is_empty() || c.disk.request.as_ref().is_some_and(|r| r.volume != volume) {
            return;
        }
        let Some(v) = c.index(volume) else {
            return;
        };
        self.end_marquee();
        self.marquee_deferred_summary = false;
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
        if let Some(key) = first_key {
            self.set_tree_anchor(c, Some(0), key);
        }
        self.tree_cursor = first_key.map(|_| 0);
        self.search_cursor = None;
        self.refresh_summary(c);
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
            set.remove(c.index(key.volume), key.entry);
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
        self.refresh_summary_inner(c, false);
        self.user_changed();
    }

    fn refresh_summary_live(&mut self, c: &Catalog) {
        self.refresh_summary_inner(c, true);
        self.user_changed();
    }

    fn refresh_summary_inner(&mut self, c: &Catalog, fast_bulk: bool) {
        let mut summary = SelectionSummary::default();
        let mut single_vol: Option<VolumeId> = None;
        let mut multi_vol = false;
        let mut deferred = false;
        let mut track_vol = |vol: VolumeId| match single_vol {
            None => single_vol = Some(vol),
            Some(prev) if prev != vol => multi_vol = true,
            Some(_) => {}
        };
        for &k in self.items.keys() {
            if let Some(v) = c.index(k.volume)
                && c.live(k)
            {
                track_vol(k.volume);
                summary.count += 1;
                if v.is_dir(k.entry) {
                    summary.dirs += 1;
                } else {
                    summary.files += 1;
                }
                if !self.has_selected_ancestor_in_items(v, k) {
                    summary.logical = summary.logical.saturating_add(v.logical(k.entry));
                    summary.allocated = summary.allocated.saturating_add(v.allocated(k.entry));
                }
            }
        }
        for (&vol, set) in &self.bulk {
            if let Some(v) = c.index(vol) {
                let vs = if fast_bulk {
                    if matches!(set, VolumeSet::Bits { has_dirs: true, .. }) {
                        deferred = true;
                    }
                    set.fast_summary(v)
                } else {
                    set.summary(v)
                };
                if vs.count > 0 {
                    track_vol(vol);
                    summary.merge(vs);
                }
            }
        }
        self.marquee_deferred_summary = deferred;
        self.summary = summary;
        self.single_volume = (!multi_vol).then_some(single_vol).flatten();
    }
}

#[cfg(test)]
mod tests;
