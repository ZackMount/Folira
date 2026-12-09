use super::{Cancelled, EntryId as Id, VolumeIndex, check};
use std::{cmp::Ordering, ops::Range};

pub(super) struct Prefixes {
    bytes: Vec<u8>,
    dirs: Vec<(usize, usize)>,
}
impl Prefixes {
    pub fn build(v: &VolumeIndex, cancel: &(impl Fn() -> bool + Sync)) -> Result<Self, Cancelled> {
        let mut bytes = v.names.mount.clone();
        if !bytes.ends_with(b"/") {
            bytes.push(b'/');
        }
        let mut dirs = vec![(0, 0); v.dirs.slot_count()];
        dirs[0] = (0, bytes.len());
        let mut pending = vec![Id::ROOT];
        while let Some(dir) = pending.pop() {
            check(cancel)?;
            let (start, end) = dirs[v.dirs.slot(dir)];
            for (i, id) in v.children(dir).enumerate() {
                if i % 2048 == 0 {
                    check(cancel)?;
                }
                if v.is_dir(id) {
                    let offset = bytes.len();
                    bytes.extend_from_within(start..end);
                    bytes.extend_from_slice(v.lower(id));
                    bytes.push(b'/');
                    dirs[v.dirs.slot(id)] = (offset, bytes.len());
                    pending.push(id);
                }
            }
        }
        Ok(Self { bytes, dirs })
    }
    fn parts<'a>(&'a self, v: &'a VolumeIndex, id: Id) -> [&'a [u8]; 2] {
        if id == Id::ROOT {
            return [&v.names.mount, &[]];
        }
        let (start, end) = self.dirs[v.dirs.slot(v.parent(id))];
        [&self.bytes[Range { start, end }], v.lower(id)]
    }
    pub fn compare(&self, v: &VolumeIndex, a: Id, b: Id) -> Ordering {
        let mut lhs = self.parts(v, a).into_iter();
        let mut rhs = self.parts(v, b).into_iter();
        let (mut left, mut right) = (lhs.next().expect("prefix"), rhs.next().expect("prefix"));
        loop {
            let shared = left.len().min(right.len());
            let order = left[..shared].cmp(&right[..shared]);
            if !order.is_eq() {
                return order;
            }
            left = &left[shared..];
            right = &right[shared..];
            if left.is_empty() {
                left = lhs.next().unwrap_or(&[]);
            }
            if right.is_empty() {
                right = rhs.next().unwrap_or(&[]);
            }
            if left.is_empty() || right.is_empty() {
                return left.len().cmp(&right.len());
            }
        }
    }
}
pub(super) fn sort_sparse(
    v: &VolumeIndex,
    ids: &mut [Id],
    cancel: &(impl Fn() -> bool + Sync),
) -> Result<(), Cancelled> {
    let mut bytes = Vec::new();
    let mut path = Vec::new();
    let mut keys = Vec::with_capacity(ids.len());
    for &id in ids.iter() {
        if keys.len().is_multiple_of(256) {
            check(cancel)?;
        }
        v.write_path(id, true, &mut path);
        let start = bytes.len();
        bytes.extend_from_slice(&path);
        keys.push((id, start, bytes.len()));
    }
    super::text_sort(
        &mut keys,
        |(a, x, y), (b, u, w)| bytes[x..y].cmp(&bytes[u..w]).then(a.cmp(&b)),
        cancel,
    )?;
    for (id, (sorted, _, _)) in ids.iter_mut().zip(keys) {
        *id = sorted;
    }
    Ok(())
}

pub(super) fn compare_names(v: &VolumeIndex, a: Id, b: Id) -> Ordering {
    let (mut left, mut right) = (Vec::new(), Vec::new());
    v.write_path(a, true, &mut left);
    v.write_path(b, true, &mut right);
    left.cmp(&right)
}

// Sibling paths are either a leaf name or a name followed by slash
// for an entire descendant interval. Folded-name collisions share that interval.
#[derive(Default)]
struct Walk {
    pending: Vec<(Id, u8)>,
    groups: Vec<Vec<Id>>,
    children: Vec<(u64, Id, u8)>,
}
const DIRECTORY: u8 = 1;
const SHARED: u8 = 2;

#[inline]
fn sibling_prefix(bytes: &[u8], tag: u8) -> u64 {
    if bytes.len() >= 8 {
        u64::from_be_bytes(bytes[..8].try_into().expect("8 bytes"))
    } else {
        let mut buf = [0u8; 8];
        buf[..bytes.len()].copy_from_slice(bytes);
        if tag == DIRECTORY {
            buf[bytes.len()] = b'/';
        }
        u64::from_be_bytes(buf)
    }
}

impl Walk {
    fn expand(
        &mut self,
        v: &VolumeIndex,
        parents: &[Id],
        cancel: &(impl Fn() -> bool + Sync),
    ) -> Result<(), Cancelled> {
        self.children.clear();
        for &parent in parents {
            for id in v.children(parent) {
                if self.children.len().is_multiple_of(2048) {
                    check(cancel)?;
                }
                let lower = v.lower(id);
                self.children.push((sibling_prefix(lower, 0), id, 0));
                if v.is_dir(id) {
                    self.children
                        .push((sibling_prefix(lower, DIRECTORY), id, DIRECTORY));
                }
            }
        }
        let compare = |(ka, a, ap): (u64, Id, u8), (kb, b, bp): (u64, Id, u8)| {
            ka.cmp(&kb)
                .then_with(|| {
                    let (x, y) = (v.lower(a), v.lower(b));
                    let n = x.len().min(y.len());
                    x[..n].cmp(&y[..n]).then_with(|| {
                        if x.len() == y.len() {
                            return ap.cmp(&bp);
                        }
                        x.get(n)
                            .copied()
                            .or((ap == DIRECTORY).then_some(b'/'))
                            .cmp(&y.get(n).copied().or((bp == DIRECTORY).then_some(b'/')))
                    })
                })
                .then(a.cmp(&b))
        };
        if self.children.len() < 4096 {
            self.children.sort_unstable_by(|&a, &b| compare(a, b));
        } else {
            super::text_sort(&mut self.children, compare, cancel)?;
        }
        let mut i = self.children.len();
        while i > 0 {
            i -= 1;
            let (_, id, tag) = self.children[i];
            if tag == DIRECTORY
                && i > 0
                && self.children[i - 1].2 == DIRECTORY
                && self.children[i - 1].0 == self.children[i].0
                && v.lower(self.children[i - 1].1) == v.lower(id)
            {
                let mut group = vec![id];
                while i > 0
                    && self.children[i - 1].2 == DIRECTORY
                    && self.children[i - 1].0 == self.children[i].0
                    && v.lower(self.children[i - 1].1) == v.lower(id)
                {
                    i -= 1;
                    group.push(self.children[i].1);
                }
                self.pending.push((Id(self.groups.len() as u32), SHARED));
                self.groups.push(group);
            } else {
                self.pending.push((id, tag));
            }
        }
        Ok(())
    }
    fn roots(&mut self, id: Id, tag: u8) -> Roots {
        if tag == SHARED {
            Roots::Shared(std::mem::take(&mut self.groups[id.i()]))
        } else {
            Roots::One(id)
        }
    }
}
enum Roots {
    One(Id),
    Shared(Vec<Id>),
}
impl Roots {
    fn dirs(&self) -> &[Id] {
        match self {
            Self::One(id) => std::slice::from_ref(id),
            Self::Shared(ids) => ids,
        }
    }
    fn count(&self, v: &VolumeIndex) -> usize {
        self.dirs()
            .iter()
            .map(|&id| {
                let t = v.totals(id);
                t.files as usize + t.dirs as usize
            })
            .sum()
    }
}
pub(super) fn walk_order(
    v: &VolumeIndex,
    ids: &mut [Id],
    cancel: &(impl Fn() -> bool + Sync),
) -> Result<(), Cancelled> {
    use rayon::prelude::*;
    ids[0] = Id::ROOT;
    let mut tail = &mut ids[1..];
    let mut walk = Walk::default();
    walk.expand(v, &[Id::ROOT], cancel)?;
    let mut jobs = Vec::new();
    let mut visited = 0usize;
    while let Some((id, tag)) = walk.pending.pop() {
        visited += 1;
        if visited.is_multiple_of(2048) {
            check(cancel)?;
        }
        if tag == 0 {
            let (out, rest) = tail.split_first_mut().expect("one slot per entry");
            *out = id;
            tail = rest;
        } else {
            let roots = walk.roots(id, tag);
            let size = roots.count(v);
            if (1..=16_384).contains(&size) {
                let (chunk, rest) = tail.split_at_mut(size);
                jobs.push((roots, chunk));
                tail = rest;
            } else if size != 0 {
                walk.expand(v, roots.dirs(), cancel)?;
            }
        }
    }
    // Disjoint lexical intervals can be generated without shared mutable keys.
    jobs.into_par_iter()
        .try_for_each_init(Walk::default, |walk, (roots, out)| {
            walk.groups.clear();
            check(cancel)?;
            walk.expand(v, roots.dirs(), cancel)?;
            let mut row = 0;
            let mut remaining = 2048;
            while let Some((id, tag)) = walk.pending.pop() {
                remaining -= 1;
                if remaining == 0 {
                    check(cancel)?;
                    remaining = 2048;
                }
                if tag == 0 {
                    out[row] = id;
                    row += 1;
                } else {
                    let roots = walk.roots(id, tag);
                    walk.expand(v, roots.dirs(), cancel)?;
                }
            }
            Ok(())
        })
}
