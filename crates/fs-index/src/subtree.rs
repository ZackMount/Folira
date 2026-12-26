use super::{EntryId as Id, VolumeIndex as Index};
use std::ops::Range;

/// For broad scopes, scan contiguous columns instead of chasing millions of sibling links.
/// Build against one revision in chunks, then test live rows in any order.
pub struct DirectoryMask {
    inside: Vec<u64>,
    outside: Vec<u64>,
}
impl DirectoryMask {
    #[must_use]
    pub fn for_large_tree(v: &Index, root: Id) -> Option<Self> {
        Self::for_large_view(&v.view(), root)
    }
    #[must_use]
    pub fn for_large_view(v: &super::IndexView<'_>, root: Id) -> Option<Self> {
        let t = v.totals(root);
        let entries = (t.files + t.dirs) as usize;
        if entries < 65536 || entries < v.slots() / 8 {
            return None;
        }
        let len = v.slots().div_ceil(64);
        let mut mask = Self {
            inside: vec![0; len],
            outside: vec![0; len],
        };
        set(&mut mask.inside, root);
        if root != Id::ROOT {
            set(&mut mask.outside, Id::ROOT);
        }
        Some(mask)
    }
    pub fn observe(&mut self, v: &Index, slots: Range<usize>) {
        self.observe_view(&v.view(), slots);
    }
    pub fn observe_view(&mut self, v: &super::IndexView<'_>, slots: Range<usize>) {
        for slot in slots {
            let id = Id(slot as u32);
            if !v.live(id) || !v.is_dir(id) {
                continue;
            }
            let mut p = id;
            while !get(&self.inside, p) && !get(&self.outside, p) {
                p = v.parent(p);
            }
            let group = if get(&self.inside, p) {
                &mut self.inside
            } else {
                &mut self.outside
            };
            let mut current = id;
            while current != p {
                set(group, current);
                current = v.parent(current);
            }
        }
    }
    #[must_use]
    pub fn contains(&self, v: &Index, id: Id) -> bool {
        self.contains_view(&v.view(), id)
    }
    #[must_use]
    pub fn contains_view(&self, v: &super::IndexView<'_>, id: Id) -> bool {
        id != Id::ROOT && v.live(id) && get(&self.inside, v.parent(id))
    }
}
fn set(words: &mut [u64], id: Id) {
    words[id.0 as usize / 64] |= 1 << (id.0 % 64);
}
fn get(words: &[u64], id: Id) -> bool {
    words[id.0 as usize / 64] & (1 << (id.0 % 64)) != 0
}

#[test]
fn mask_follows_moved_parents_even_if_child_precedes_parent() {
    use super::{Metadata, Volume, VolumeId};
    let mut v = Index::new(
        Volume {
            id: VolumeId(0),
            uuid: "v".into(),
            mount: "/".into(),
            name: "v".into(),
        },
        Metadata::default(),
    )
    .unwrap();
    let dir = Metadata {
        flags: super::EntryFlags::IS_DIR,
        ..Metadata::default()
    };
    let sub = v.insert(Id::ROOT, b"sub", dir).unwrap();
    let other = v.insert(Id::ROOT, b"other", dir).unwrap();
    let root = v.insert(Id::ROOT, b"folder", dir).unwrap();
    for i in 0..65536 {
        v.insert(sub, i.to_string().as_bytes(), Metadata::default())
            .unwrap();
    }
    v.move_entry(sub, root, b"renamed").unwrap();
    let mut mask = DirectoryMask::for_large_tree(&v, root).unwrap();
    mask.observe(&v, 0..v.slots());
    assert!(!mask.contains(&v, root));
    assert!(!mask.contains(&v, other));
    assert_eq!(v.ids().filter(|&id| mask.contains(&v, id)).count(), 65537);
}
