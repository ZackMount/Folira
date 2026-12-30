//! Line layouts and match spans may be read twice in the same batch: once
//! when preparing a viewport and again when painting it. A newly shaped row
//! must not evict a still-visible hit just because the scroll reversed.
use rustc_hash::FxHashMap;
use std::{
    borrow::Borrow,
    cell::Cell,
    collections::{VecDeque, hash_map::Entry},
    hash::Hash,
};

pub(crate) struct TextCache<K, V> {
    entries: FxHashMap<K, (V, Cell<u64>)>,
    order: VecDeque<K>,
    batch: u64,
}

impl<K, V> Default for TextCache<K, V> {
    fn default() -> Self {
        Self {
            entries: FxHashMap::default(),
            order: VecDeque::new(),
            batch: 1,
        }
    }
}

impl<K: Clone + Hash + Eq, V> TextCache<K, V> {
    pub fn begin_batch(&mut self) {
        self.batch = self.batch.wrapping_add(1).max(1);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn get<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.entries.get(key).map(|(value, _)| value)
    }

    pub fn visible<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        let (value, mark) = self.entries.get(key)?;
        mark.set(self.batch);
        Some(value)
    }

    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        match self.entries.entry(key) {
            // A glyph hit may have missed its highlight (or vice versa).
            // Refreshing the value must preserve its mark and queue position.
            Entry::Occupied(mut slot) => Some(std::mem::replace(&mut slot.get_mut().0, value)),
            Entry::Vacant(slot) => {
                self.order.push_back(slot.key().clone());
                slot.insert((value, Cell::new(0)));
                None
            }
        }
    }

    pub fn evict(&mut self) -> V {
        loop {
            let key = self.order.pop_front().expect("nonempty text cache");
            // Clear the mark when moving it. Even if the entire working set
            // is visible, one trip around the queue permits eviction.
            if self.entries[&key].1.replace(0) == self.batch {
                self.order.push_back(key);
            } else {
                return self.entries.remove(&key).expect("queued entry").0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_scroll_keeps_visible_hits_even_when_the_other_cache_missed() {
        let mut rows = TextCache::default();
        for key in 0..64 {
            rows.insert(key, key);
        }
        rows.begin_batch();
        for key in 0..40 {
            assert_eq!(rows.visible(&key), Some(&key));
        }
        for key in (0..40).step_by(2) {
            assert_eq!(rows.insert(key, key + 100), Some(key));
        }
        for next in 64..88 {
            rows.insert(next, next);
            assert_eq!(rows.evict(), next - 24);
            assert_eq!(rows.len(), 64);
        }
        for key in 0..40 {
            assert_eq!(
                rows.get(&key),
                Some(&(if key % 2 == 0 { key + 100 } else { key }))
            );
        }
        assert_eq!(rows.evict(), 64);
        assert_eq!(rows.evict(), 100);
    }

    #[test]
    fn visibility_is_local_to_one_batch_and_never_overrides_the_limit() {
        let mut rows = TextCache::default();
        for i in 0..8 {
            rows.insert(i, i);
        }
        rows.begin_batch();
        assert_eq!(rows.visible(&0), Some(&0));
        rows.begin_batch();
        assert_eq!(rows.evict(), 0);
        for i in 1..8 {
            assert_eq!(rows.visible(&i), Some(&i));
        }
        assert_eq!(rows.evict(), 1);
        assert_eq!(rows.order.len(), rows.len());
        assert_eq!(rows.len(), 6);
    }
}
