use super::{
    Id, Index, Key, VolumeId, VolumeSet,
    bits::{has_selected_ancestor_in_bits, mark_ancestors, visit_all_top_level},
};
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub(super) struct TrashMix {
    epoch: u64,
    live: Option<Id>,
    trash: Option<Id>,
}

impl TrashMix {
    fn observe(&mut self, v: &Index, id: Id) {
        if crate::browser::is_in_trash(v, id) {
            self.trash.get_or_insert(id);
        } else {
            self.live.get_or_insert(id);
        }
    }
}

impl VolumeSet {
    // A live marquee may change by just one file per frame. Keep one witness
    // for each menu mode instead of walking the entire selection on every delta.
    pub(super) fn membership_change(&self, v: Option<&Index>, id: Id, adding: bool) {
        let cache = self.cache();
        cache.covered.set(None);
        let Some(mut mix) = cache.trash.take() else {
            return;
        };
        let (
            Some(v),
            Self::Bits {
                words, has_dirs, ..
            },
        ) = (v, self)
        else {
            return;
        };
        if mix.epoch != v.trash_epoch() || v.is_dir(id) {
            return;
        }
        if adding {
            let mixed = mix.trash.is_some() && mix.live.is_some();
            if !(mixed || *has_dirs && has_selected_ancestor_in_bits(v, words, id)) {
                mix.observe(v, id);
            }
        } else if mix.live == Some(id) || mix.trash == Some(id) {
            return;
        }
        cache.trash.set(Some(mix));
    }

    pub(in crate::browser) fn remove_descendants(
        &mut self,
        v: &Index,
        roots: &HashSet<Id>,
        covered: impl Fn(Id) -> bool,
    ) {
        let mut descendants = 0_u64;
        for &root in roots {
            let t = v.totals(root);
            descendants += u64::from(t.files) + u64::from(t.dirs);
        }
        if let Self::Bits { count, words, .. } = self
            && descendants > *count as u64
        {
            let len = words.len();
            for i in 0..len {
                let Self::Bits { words, .. } = self else {
                    unreachable!()
                };
                let mut word = words[i];
                while word != 0 {
                    let id = Id((i * 64 + word.trailing_zeros() as usize) as u32);
                    word &= word - 1;
                    if covered(id) {
                        self.remove(Some(v), id);
                    }
                }
            }
            return;
        }
        for &root in roots {
            let mut next = v.children(root).next();
            while let Some(id) = next {
                if self.contains(id) {
                    self.remove(Some(v), id);
                }
                next = v.children(id).next();
                let mut cursor = id;
                while next.is_none() && cursor != root {
                    next = v.next_sibling(cursor);
                    cursor = v.parent(cursor);
                }
            }
        }
    }

    /// Menus and file operations must classify the same top-level items, even
    /// when the only trashed item is past the first page of a large selection.
    fn visit_top_level(&self, v: &Index, mut visit: impl FnMut(Id) -> bool) {
        match self {
            Self::All { excluded, .. } => {
                let mut ancestors = HashSet::new();
                for &id in excluded {
                    mark_ancestors(v, id, &mut ancestors);
                }
                visit_all_top_level(v, excluded, &ancestors, Id::ROOT, &mut visit);
            }
            Self::Bits {
                words, has_dirs, ..
            } => {
                for (wi, &word) in words.iter().enumerate() {
                    let mut w = word;
                    while w != 0 {
                        let bit = w.trailing_zeros() as usize;
                        w &= w - 1;
                        let id = Id((wi * 64 + bit) as u32);
                        if (id.0 as usize) < v.slots()
                            && v.live(id)
                            && (!*has_dirs || !has_selected_ancestor_in_bits(v, words, id))
                            && !visit(id)
                        {
                            return;
                        }
                    }
                }
            }
        }
    }

    pub(in crate::browser) fn collect_top_level(
        &self,
        v: &Index,
        volume: VolumeId,
        out: &mut Vec<(Key, u64)>,
    ) {
        self.visit_top_level(v, |entry| {
            out.push((Key { volume, entry }, v.allocated(entry)));
            true
        });
    }

    /// Returns (contains trashed items, contains live items). In-place Trash
    /// flags have their own epoch, independent of the index generation.
    pub(in crate::browser) fn trash_mix(&self, v: &Index) -> (bool, bool) {
        let cache = self.cache();
        if cache.revision == Some(v.revision().1)
            && let Some(mix) = cache.trash.get()
            && v.trash_epoch() == mix.epoch
        {
            return (mix.trash.is_some(), mix.live.is_some());
        }
        let mut mix = TrashMix {
            epoch: v.trash_epoch(),
            live: None,
            trash: None,
        };
        self.visit_top_level(v, |id| {
            mix.observe(v, id);
            mix.trash.is_none() || mix.live.is_none()
        });
        cache.trash.set(Some(mix));
        (mix.trash.is_some(), mix.live.is_some())
    }
}
