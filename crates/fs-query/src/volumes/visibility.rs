use super::{EntryId, Key, MergedRows, Node, VolumeId, Word};
use rayon::prelude::*;
use std::{collections::HashMap, sync::Arc};

/// Temporary membership for one journal slice. A sparse batch must not allocate
/// a bitmap sized for a whole volume just because one high slot was deleted.
pub struct Removed<'a> {
    ids: &'a [EntryId],
    first_word: usize,
    bits: Vec<u64>,
}

impl<'a> Removed<'a> {
    #[must_use]
    pub fn new(ids: &'a [EntryId]) -> Self {
        if ids.len() <= 8 {
            return Self {
                ids,
                first_word: 0,
                bits: Vec::new(),
            };
        }
        // Siblings often occupy a short run near the end of a large volume.
        // Only allocate the span that actually contains removed slots.
        let (first_word, last_word) = ids
            .iter()
            .map(|id| id.0 as usize / 64)
            .fold((usize::MAX, 0), |(lo, hi), word| {
                (lo.min(word), hi.max(word))
            });
        let mut bits = vec![0; last_word - first_word + 1];
        for id in ids {
            bits[id.0 as usize / 64 - first_word] |= 1 << (id.0 % 64);
        }
        Self {
            ids,
            first_word,
            bits,
        }
    }

    #[must_use]
    pub fn contains(&self, id: EntryId) -> bool {
        if self.bits.is_empty() {
            self.ids.contains(&id)
        } else {
            self.bits
                .get((id.0 as usize / 64).wrapping_sub(self.first_word))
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

// Small batches are common while file receipts arrive. Check entire runs
// before enumerating matches so the compiler can compare IDs in parallel.
fn scan_few<'a, const N: usize>(
    ids: &'a [EntryId],
    targets: &'a [EntryId; N],
    base: usize,
) -> impl Iterator<Item = usize> + 'a {
    const LANES: usize = 16;
    let (blocks, tail) = ids.as_chunks::<LANES>();
    blocks
        .iter()
        .enumerate()
        .filter_map(move |(i, block)| {
            let mut hit = false;
            for &id in block {
                for &target in targets {
                    hit |= id == target;
                }
            }
            hit.then_some((base + i * LANES, block.as_slice()))
        })
        .chain(std::iter::once((base + blocks.len() * LANES, tail)))
        .flat_map(move |(start, part)| {
            part.iter()
                .enumerate()
                .filter_map(move |(i, id)| targets.contains(id).then_some(start + i))
        })
}

fn single_hit(ids: &[EntryId], id: EntryId) -> Option<usize> {
    const BLOCK: usize = 32_768;
    let targets = [id];
    if ids.len() < 4 * BLOCK {
        return scan_few(ids, &targets, 0).next();
    }
    ids.par_chunks(BLOCK)
        .enumerate()
        .find_map_any(|(block, part)| scan_few(part, &targets, block * BLOCK).next())
}

fn batch_hits(ids: &[EntryId], removed: &Removed<'_>) -> Vec<usize> {
    const BLOCK: usize = 65_536;
    let scan_part = |(j, part): (usize, &[EntryId])| {
        let base = j * BLOCK;
        let mut out = Vec::new();
        match removed.ids {
            [a, b] => out.extend(scan_few(part, &[*a, *b], base)),
            [a, b, c] => out.extend(scan_few(part, &[*a, *b, *c], base)),
            [a, b, c, d] => out.extend(scan_few(part, &[*a, *b, *c, *d], base)),
            [first, ..] if removed.bits.is_empty() => {
                let mut targets = [*first; 8];
                targets[..removed.ids.len()].copy_from_slice(removed.ids);
                out.extend(scan_few(part, &targets, base));
            }
            _ => {
                for (i, &id) in part.iter().enumerate() {
                    if removed.contains(id) {
                        out.push(base + i);
                    }
                }
            }
        }
        out
    };
    if ids.len() < 2 * BLOCK {
        return scan_part((0, ids));
    }
    ids.par_chunks(BLOCK)
        .enumerate()
        .flat_map_iter(scan_part)
        .collect()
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
                    single_hit(ids, *id).into_iter().collect()
                } else {
                    batch_hits(ids, removed)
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
        if removed.is_empty() {
            return false;
        }
        let Some(holes) = self
            .root
            .as_ref()
            .and_then(|r| r.positions(volume, removed))
        else {
            return false;
        };
        let old_len = self.hidden.len();
        // The same deletion may reach us twice. Retain the original row order
        // for pinned exports while reusing the live vector whenever possible.
        match holes.as_slice() {
            [] => return false,
            [one] => {
                let Err(at) = self.hidden.binary_search(one) else {
                    return false;
                };
                Arc::make_mut(&mut self.hidden).insert(at, *one);
            }
            _ if old_len == 0 => self.hidden = Arc::new(holes),
            _ => {
                let indices = Arc::make_mut(&mut self.hidden);
                let ordered = indices[old_len - 1] < holes[0];
                indices.extend(holes);
                if !ordered {
                    indices.sort_unstable();
                    indices.dedup();
                    if indices.len() == old_len {
                        return false;
                    }
                }
            }
        }
        if self.is_empty() {
            *self = Self::default();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::volumes::Source;

    #[test]
    fn sparse_high_slots_only_allocate_the_covered_words() {
        let ids = (0..12)
            .map(|n| EntryId(u32::MAX - 60 - n))
            .collect::<Vec<_>>();
        let removed = Removed::new(&ids);
        assert_eq!(removed.bits.len(), 2);
        assert!(ids.iter().all(|&id| removed.contains(id)));
        for id in [
            EntryId::ROOT,
            EntryId(u32::MAX - 59),
            EntryId(u32::MAX - 72),
        ] {
            assert!(!removed.contains(id));
        }
    }

    #[test]
    fn multi_chunk_holes_preserve_pinned_order_across_runs_and_tails() {
        let n = 2 * 65_536 + 17;
        let volume = VolumeId(17);
        let ids = Arc::new((0..n).map(EntryId).collect::<Vec<_>>());
        for reverse in [false, true] {
            let original = MergedRows {
                root: Some(Arc::new(Node::Leaf(Source {
                    volume,
                    ids: ids.clone(),
                    scores: None,
                    reverse,
                }))),
                ..MergedRows::default()
            };
            let page = |rows: &MergedRows, range| {
                rows.page(range, |_| unreachable!())
                    .map(|k| k.entry)
                    .collect::<Vec<_>>()
            };
            let mut rows = original.clone();
            let all = page(&original, 0..usize::MAX);
            let mut expected = all.clone();
            assert!(!rows.remove(volume, &Removed::new(&[])));
            let mut pinned = Vec::new();
            for len in 1..=9usize {
                let mut batch = vec![
                    expected[len],
                    expected[expected.len() - 2],
                    expected[65_536],
                    expected[31],
                    expected[999],
                    expected[70_002],
                    expected[18],
                    expected[19],
                    expected[20],
                ];
                batch.truncate(len);
                if len == 3 {
                    batch[1] = batch[0];
                }
                let removed = Removed::new(&batch);
                pinned.push((rows.clone(), expected.clone()));
                assert!(rows.remove(volume, &removed));
                assert!(!rows.remove(volume, &removed));
                expected.retain(|id| !removed.contains(*id));
                assert_eq!(page(&rows, 0..usize::MAX), expected);
            }
            let batch = &expected[25..expected.len() - 22];
            assert!(rows.remove(volume, &Removed::new(batch)));
            let joined: Vec<_> = expected[..25]
                .iter()
                .chain(&expected[expected.len() - 22..])
                .copied()
                .collect();
            for start in 0..=joined.len() {
                assert_eq!(page(&rows, start..usize::MAX), joined[start..]);
            }
            assert!(rows.remove(volume, &Removed::new(&joined)));
            assert!(rows.is_empty());
            for (archive, reference) in pinned {
                assert_eq!(page(&archive, 0..usize::MAX), reference);
            }
            assert_eq!(page(&original, 0..usize::MAX), all);
        }
    }
}
