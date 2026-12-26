use super::{Selection, VolumeSet};
use crate::engine::Catalog;
use anyhow::{Result, ensure};
use fs_index::{EntryId as Id, GlobalEntryId as Key, VolumeId};
use std::collections::BTreeMap;

impl Selection {
    pub fn trash_state(&self, c: &Catalog) -> (bool, bool) {
        let (mut trash, mut live) = (false, false);
        for (&key, &stamp) in &self.items {
            let Some(v) = c.index(key.volume) else {
                continue;
            };
            if !stamp.current(v) || self.has_selected_ancestor_in_items(v, key) {
                continue;
            }
            if crate::browser::is_in_trash(v, key.entry) {
                trash = true;
            } else {
                live = true;
            }
            if trash && live {
                return (true, false);
            }
        }
        for (&volume, set) in &self.bulk {
            if let Some(v) = c.index(volume)
                && set.current(v)
            {
                let (t, l) = set.trash_mix(v);
                trash |= t;
                live |= l;
                if trash && live {
                    return (true, false);
                }
            }
        }
        (trash, trash && !live)
    }

    /// Collect up to `limit` live selected keys for bounded OS operations (e.g. native file drag).
    #[must_use]
    pub fn collect_keys_limit(&self, c: &Catalog, limit: usize) -> Vec<Key> {
        let mut out = Vec::with_capacity(self.summary.count.min(limit));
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
                && set.current(v)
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
            ensure!(set.current(v), "{changed_msg}");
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
            ensure!(set.current(v), "{changed_msg}");
            set.collect_top_level(v, vol, &mut out);
        }
        Ok(out)
    }
}
