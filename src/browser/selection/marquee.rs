use super::{BULK_THRESHOLD, Selection, VolumeSet};
use crate::engine::Catalog;
use fs_index::{EntryId as Id, GlobalEntryId as Key, VolumeId};

use crate::disk::Object;
use std::sync::{Arc, Weak};

pub(super) enum Order {
    Search {
        publication: u64,
        ticket: u64,
    },
    Tree {
        volume: VolumeId,
        rows: Weak<Vec<(Object, u32)>>,
    },
}

impl Selection {
    /// The pointer can stay still while the worker replaces equally sized lists.
    pub fn marquee_needs_update(&self, c: &Catalog, tree: bool) -> bool {
        match &self.marquee_order {
            Some(Order::Tree { rows, .. }) if tree => {
                !std::ptr::eq(rows.as_ptr(), Arc::as_ptr(&c.disk.tree))
            }
            Some(Order::Search {
                publication,
                ticket,
            }) if !tree => *publication != c.publication || *ticket != c.ticket,
            _ => true,
        }
    }

    pub fn end_marquee(&mut self) {
        self.marquee_base = None;
        self.marquee_order = None;
        self.marquee_span = None;
    }

    pub fn end_marquee_with_catalog(&mut self, c: &Catalog) {
        self.end_marquee();
        if self.marquee_deferred_summary {
            self.marquee_deferred_summary = false;
            self.refresh_summary(c);
        }
    }

    fn insert_selected(&mut self, c: &Catalog, k: Key, use_bulk: bool) {
        if use_bulk {
            self.insert_bulk_key(c, k);
        } else {
            self.insert_key(c, k);
        }
    }

    pub fn select_search_range(
        &mut self,
        c: &Catalog,
        range: Option<(usize, usize)>,
        primary_row: usize,
        additive: bool,
        begin: bool,
    ) {
        if c.rows_pending {
            return;
        }
        let clamped = range.and_then(|(start, end)| {
            (start <= end && start < c.rows.len()).then(|| (start, end.min(c.rows.len() - 1)))
        });
        let reordered = self.marquee_needs_update(c, false);
        if !additive
            && !begin
            && !reordered
            && let (Some((new_s, new_e)), Some((old_s, old_e))) = (clamped, self.marquee_span)
            && new_s <= old_e + 1
            && old_s <= new_e + 1
        {
            let use_bulk = (new_e - new_s + 1) > BULK_THRESHOLD || !self.bulk.is_empty();
            for span in [old_s..new_s, new_e + 1..old_e + 1] {
                if span.start < span.end {
                    for k in c.page(span) {
                        self.remove_key(c, k);
                    }
                }
            }
            for span in [new_s..old_s, old_e + 1..new_e + 1] {
                if span.start < span.end {
                    for k in c.page(span) {
                        if c.live(k) {
                            self.insert_selected(c, k, use_bulk);
                        }
                    }
                }
            }
        } else {
            self.prepare_marquee(c, additive, begin);
            if let Some((start, clamped_end)) = clamped {
                let span = start..clamped_end + 1;
                let use_bulk = span.len() > BULK_THRESHOLD || !self.bulk.is_empty();
                for k in c.page(span) {
                    if c.live(k) {
                        self.insert_selected(c, k, use_bulk);
                    }
                }
            }
        }
        self.marquee_order = Some(Order::Search {
            publication: c.publication,
            ticket: c.ticket,
        });
        self.marquee_span = if additive { None } else { clamped };
        let mut next_primary = None;
        if let Some((start, clamped_end)) = clamped {
            let p_row = primary_row.clamp(start, clamped_end);
            let p_key = c.at(p_row);
            if begin || reordered {
                self.set_search_anchor(c, Some(p_row), p_key);
            }
            self.tree_cursor = None;
            self.search_cursor = Some(p_row);
            if self.contains(p_key) {
                next_primary = Some(p_key);
            }
        }
        self.finish_marquee_update(c, next_primary);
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
        let Some(v) = c.index(volume) else {
            return;
        };
        let clamped = range.and_then(|(start, end)| {
            (start <= end && start < c.disk.tree.len())
                .then(|| (start, end.min(c.disk.tree.len() - 1)))
        });
        let reordered = self.marquee_needs_update(c, true);
        if !additive
            && !begin
            && !reordered
            && matches!(self.marquee_order, Some(Order::Tree { volume: prev, .. }) if prev == volume)
            && let (Some((new_s, new_e)), Some((old_s, old_e))) = (clamped, self.marquee_span)
            && new_s <= old_e + 1
            && old_s <= new_e + 1
        {
            let use_bulk = (new_e - new_s + 1) > BULK_THRESHOLD || !self.bulk.is_empty();
            for span in [old_s..new_s, new_e + 1..old_e + 1] {
                if span.start < span.end {
                    for &(obj, _) in &c.disk.tree[span] {
                        self.remove_key(
                            c,
                            Key {
                                volume,
                                entry: obj.id,
                            },
                        );
                    }
                }
            }
            for span in [new_s..old_s, old_e + 1..new_e + 1] {
                if span.start < span.end {
                    for &(obj, _) in &c.disk.tree[span] {
                        if obj.current(v) {
                            self.insert_selected(
                                c,
                                Key {
                                    volume,
                                    entry: obj.id,
                                },
                                use_bulk,
                            );
                        }
                    }
                }
            }
        } else {
            self.prepare_marquee(c, additive, begin);
            if let Some((start, clamped_end)) = clamped {
                let slice = &c.disk.tree[start..=clamped_end];
                let use_bulk = slice.len() > BULK_THRESHOLD || !self.bulk.is_empty();
                for &(obj, _) in slice {
                    if obj.current(v) {
                        self.insert_selected(
                            c,
                            Key {
                                volume,
                                entry: obj.id,
                            },
                            use_bulk,
                        );
                    }
                }
            }
        }
        self.marquee_order = Some(Order::Tree {
            volume,
            rows: Arc::downgrade(&c.disk.tree),
        });
        self.marquee_span = if additive { None } else { clamped };
        let mut next_primary = None;
        if let Some((start, clamped_end)) = clamped {
            let p_row = primary_row.clamp(start, clamped_end);
            let p_key = Key {
                volume,
                entry: c.disk.tree[p_row].0.id,
            };
            if begin || reordered {
                self.set_tree_anchor(c, Some(p_row), p_key);
            }
            self.tree_cursor = Some(p_row);
            self.search_cursor = None;
            if self.contains(p_key) {
                next_primary = Some(p_key);
            }
        }
        self.finish_marquee_update(c, next_primary);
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
        self.marquee_order = None;
        self.marquee_span = None;
        self.prepare_marquee(c, additive, begin);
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
            .filter(|&k| self.contains(k));
        self.finish_marquee_update(c, next_primary);
    }

    fn finish_marquee_update(&mut self, c: &Catalog, primary: Option<Key>) {
        // Reusing bitsets during a cross-volume drag can leave a cleared mask
        // for a volume outside the new rectangle. It must not be frozen as a source.
        self.bulk
            .retain(|_, set| !matches!(set, VolumeSet::Bits { count: 0, .. }));
        self.set_primary(c, primary.or_else(|| self.first_live_key(c)));
        self.refresh_summary_live(c);
    }

    fn prepare_marquee(&mut self, c: &Catalog, additive: bool, begin: bool) {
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
            // Reuse existing per-volume bitset buffers in place so fast drags never reallocate
            // ~500 KB per frame.
            self.bulk.retain(|&vol, set| {
                if let Some(v) = c.index(vol) {
                    set.clear_in_place(v);
                    true
                } else {
                    false
                }
            });
        }
    }
}
