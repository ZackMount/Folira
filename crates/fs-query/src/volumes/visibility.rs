use super::{EntryId, Key, MergedRows, Node, VolumeId, Word};
use rayon::prelude::*;
use std::collections::HashMap;

/// Temporary membership for one journal slice. A sparse batch must not allocate
/// a bitmap sized for a whole volume just because one high slot was deleted.
pub struct Removed<'a> {
    ids: &'a [EntryId],
    bits: Vec<u64>,
}

impl<'a> Removed<'a> {
    #[must_use]
    pub fn new(ids: &'a [EntryId]) -> Self {
        let mut bits = Vec::new();
        if ids.len() > 4 {
            for id in ids {
                let word = id.0 as usize / 64;
                if word >= bits.len() {
                    bits.resize(word + 1, 0);
                }
                bits[word] |= 1 << (id.0 % 64);
            }
        }
        Self { ids, bits }
    }

    #[must_use]
    pub fn contains(&self, id: EntryId) -> bool {
        if self.bits.is_empty() {
            self.ids.contains(&id)
        } else {
            self.bits
                .get(id.0 as usize / 64)
                .is_some_and(|w| w & (1 << (id.0 % 64)) != 0)
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
}

// Invert the existing merge rank table. No second permutation or per-file
// reverse map is retained, even when paging a multi-volume search.
fn parent_position(words: &[Word], right: bool, i: usize) -> usize {
    let before = |w: usize| {
        if right {
            words[w].before
        } else {
            w * 64 - words[w].before
        }
    };
    let (mut lo, mut hi) = (0, words.len());
    while lo + 1 < hi {
        let mid = usize::midpoint(lo, hi);
        if before(mid) <= i {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let mask = words[lo].right;
    let mut bits = if right { mask } else { !mask };
    for _ in before(lo)..i {
        bits &= bits - 1;
    }
    lo * 64 + bits.trailing_zeros() as usize
}

impl Node {
    fn positions(&self, volume: VolumeId, removed: &Removed<'_>) -> Option<Vec<usize>> {
        match self {
            Self::Leaf(source) => {
                if source.volume != volume {
                    return None;
                }
                let ids = &source.ids;
                let mut found = if let [id] = removed.ids {
                    let pos = if ids.len() < 131_072 {
                        ids.iter().position(|item| item == id)
                    } else {
                        ids.par_iter()
                            .with_min_len(32768)
                            .position_any(|item| item == id)
                    };
                    pos.into_iter().collect()
                } else if ids.len() < 131_072 {
                    ids.iter()
                        .enumerate()
                        .filter_map(|(i, &id)| removed.contains(id).then_some(i))
                        .collect()
                } else {
                    ids.par_iter()
                        .enumerate()
                        .with_min_len(32768)
                        .filter_map(|(i, &id)| removed.contains(id).then_some(i))
                        .collect::<Vec<_>>()
                };
                if source.reverse {
                    found.reverse();
                    for i in &mut found {
                        *i = source.index(*i);
                    }
                }
                Some(found)
            }
            Self::Pair {
                left, right, words, ..
            } => {
                let (side, mut found) = if let Some(found) = left.positions(volume, removed) {
                    (false, found)
                } else {
                    (true, right.positions(volume, removed)?)
                };
                for i in &mut found {
                    *i = parent_position(words, side, *i);
                }
                Some(found)
            }
        }
    }
}

impl MergedRows {
    // A physical hole at h[i] follows h[i] - i live rows. Equal ranks represent
    // a contiguous run of deletions. Locate the whole run once per page.
    pub(super) fn skipped_before(&self, row: usize) -> usize {
        let (mut lo, mut hi) = (0, self.hidden.len());
        while lo < hi {
            let mid = usize::midpoint(lo, hi);
            if self.hidden[mid] - mid <= row {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    /// Hide invalidated slots until the next full search. Old clones stay immutable.
    pub fn remove(&mut self, volume: VolumeId, removed: &Removed<'_>) -> bool {
        let Some(mut holes) = self
            .root
            .as_ref()
            .and_then(|r| r.positions(volume, removed))
        else {
            return false;
        };
        if holes.is_empty() {
            return false;
        }
        if !self.hidden.is_empty() {
            holes.extend_from_slice(&self.hidden);
            holes.sort_unstable();
            holes.dedup();
            if holes.len() == self.hidden.len() {
                return false;
            }
        }
        if self
            .root
            .as_ref()
            .is_some_and(|root| root.len() == holes.len())
        {
            *self = Self::default();
        } else {
            self.hidden = holes.into();
        }
        true
    }

    /// Find a surviving anchor after its previous row number changed.
    #[must_use]
    pub fn position(&self, key: Key) -> Option<usize> {
        let i = self
            .root
            .as_ref()?
            .positions(key.volume, &Removed::new(&[key.entry]))?
            .into_iter()
            .next()?;
        self.hidden.binary_search(&i).err().map(|skip| i - skip)
    }

    /// Supply the immutable source and its excluded subset separately so that
    /// full-volume selections don't materialize millions of surviving IDs.
    pub fn for_each_partition(&self, mut f: impl FnMut(VolumeId, &[EntryId], &[EntryId])) {
        let Some(root) = &self.root else {
            return;
        };
        let mut hidden = HashMap::<VolumeId, Vec<EntryId>>::new();
        for &i in self.hidden.iter() {
            let key = root.at(i);
            hidden.entry(key.volume).or_default().push(key.entry);
        }
        root.for_each_source(&mut |volume, ids| {
            f(volume, ids, hidden.get(&volume).map_or(&[], Vec::as_slice));
        });
    }
}
