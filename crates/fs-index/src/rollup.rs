use super::{Dir, EntryId as Id, F, Metadata, Totals, VolumeIndex};
use std::io;
fn adjust<T: std::ops::AddAssign + std::ops::SubAssign>(dst: &mut T, x: T, add: bool) {
    if add { *dst += x } else { *dst -= x }
}
fn accumulate(sum: &mut Totals, upper: &mut [u64; 2], value: Totals) {
    sum.logical += value.logical;
    sum.allocated += value.allocated;
    sum.files += value.files;
    sum.dirs += value.dirs;
    upper[0] = upper[0].max(value.logical);
    upper[1] = upper[1].max(value.allocated);
}
impl VolumeIndex {
    pub(super) fn attach(&mut self, n: Id, p: Id) {
        self.c.parent[n.i()] = p;

        if p == Id::NONE {
            return;
        }
        let d = self.dirs.get_mut(&p).expect("parent directory");
        let first = std::mem::replace(&mut d.first, n);
        self.c.next[n.i()] = first;
        self.register_name(n);
    }
    fn contribution(&self, n: Id) -> Totals {
        let mut t = self.totals(n);
        if self.is_dir(n) {
            t.dirs += 1;
        } else {
            t.files += 1;
        }
        t
    }
    fn propagate(&mut self, n: Id, add: bool) {
        let t = self.contribution(n);
        if !self.is_dir(n) {
            let e = self.ext(n) as usize;
            let s = &mut self.names.stats[e];
            adjust(&mut s.logical, t.logical, add);
            adjust(&mut s.allocated, t.allocated, add);
            adjust(&mut s.files, 1, add);
        }
        let mut child = [t.logical, t.allocated];
        let mut p = self.parent(n);
        while p != Id::NONE {
            let d = self.dirs.get_mut(&p).expect("parent directory");
            d.revision = self.generation + 1;
            if add {
                d.upper[0] = d.upper[0].max(child[0]);
                d.upper[1] = d.upper[1].max(child[1]);
            }
            adjust(&mut d.files, t.files, add);
            adjust(&mut d.dirs, t.dirs, add);
            adjust(&mut self.c.logical[p.i()], t.logical, add);
            let mut allocated = self.c.allocated.get(p);
            adjust(&mut allocated, t.allocated, add);
            self.c.allocated.set(p, allocated);
            child = [self.c.logical[p.i()], allocated];
            p = self.parent(p);
        }
    }
    fn allocate(&mut self) -> io::Result<Id> {
        if let Some(n) = self.free.pop() {
            return Ok(n);
        }
        let n = Id(u32::try_from(self.slots()).map_err(io::Error::other)?);
        if n == Id::NONE {
            return Err(io::Error::other("entry limit"));
        }
        let c = &mut self.c;
        c.parent.push(Id::NONE);
        c.next.push(Id::NONE);

        c.span.push(super::Span {
            offset: 0,
            len: 0,
            ext: 0,
        });
        c.flags.push(F::TOMBSTONE.bits());
        c.logical.push(0);
        c.allocated.compact.push(0);
        c.modified.compact.push(0);
        c.created.compact.push(0);
        c.inode.push(0);
        Ok(n)
    }
    pub(super) fn insert_inner(
        &mut self,
        p: Id,
        name: &[u8],
        meta: Metadata,
        incremental: bool,
    ) -> io::Result<Id> {
        let n = self.allocate()?;
        let i = n.i();
        let dir = meta.flags.contains(F::IS_DIR);
        self.c.span[i] = match self.names.add(n, name, dir) {
            Ok(s) => s,
            Err(e) => {
                self.free.push(n);
                return Err(e);
            }
        };
        self.c.flags[i] = (meta.flags - F::TOMBSTONE - F::IS_HARDLINK_DUP).bits();
        self.c.inode[i] = meta.inode;
        self.c.modified.set(n, meta.modified.cast_unsigned());
        self.c.created.set(n, meta.created.cast_unsigned());
        self.set_name_flags(n, meta.flags.contains(F::IS_HIDDEN));
        if dir {
            self.dirs.insert(
                n,
                Dir {
                    revision: self.generation,
                    upper: [0; 2],
                    first: Id::NONE,
                    direct: 0,
                    lookup: None,
                    files: 0,
                    dirs: 0,
                },
            );
        }
        let owner = if meta.flags.contains(F::MULTILINK) {
            self.links(n)
                .find(|&x| !self.flags(x).intersects(F::IS_DIR | F::IS_HARDLINK_DUP))
        } else {
            None
        };
        let dup = owner.is_some();
        if let Some(first) = owner {
            self.c.flags[first.i()] |= F::MULTILINK.bits();
            self.c.flags[i] |= F::IS_HARDLINK_DUP.bits();
        }
        self.c.logical[i] = if dir { 0 } else { meta.logical };
        let allocated = if dir || dup || meta.flags.contains(F::IS_DATALESS) {
            0
        } else {
            meta.allocated
        };
        self.c.allocated.set(n, allocated);
        self.attach(n, p);
        self.register(n);

        if incremental {
            self.propagate(n, true);
        }
        self.changed();
        Ok(n)
    }
    /// Parent must be a live directory and the component unique.
    /// # Errors
    /// Invalid name or exhausted compact identifiers.
    pub fn insert(&mut self, p: Id, name: &[u8], m: Metadata) -> io::Result<Id> {
        self.insert_inner(p, name, m, true)
    }
    /// Reserve the known scan batch sizes before merging worker arenas.
    pub fn reserve(&mut self, entries: usize, name_bytes: usize) {
        let c = &mut self.c;
        c.parent.reserve_exact(entries);
        c.next.reserve_exact(entries);

        c.span.reserve_exact(entries);
        c.flags.reserve_exact(entries);
        c.logical.reserve_exact(entries);
        c.allocated.compact.reserve_exact(entries);
        c.modified.compact.reserve_exact(entries);
        c.created.compact.reserve_exact(entries);
        c.inode.reserve_exact(entries);
        self.names.lower.reserve_exact(name_bytes);
        self.inodes.reserve(entries, |id| {
            super::hash_inode(c.inode[id.i()], c.flags[id.i()])
        });
    }
    /// Parent IDs refer to preceding rows, with the root at zero.
    /// # Errors
    /// Propagates encoding and capacity errors.
    pub fn build<'a>(
        volume: super::Volume,
        root: Metadata,
        capacity: (usize, usize),
        rows: impl IntoIterator<Item = (Id, &'a [u8], Metadata)>,
    ) -> io::Result<Self> {
        let mut v = Self::new(volume, root)?;
        v.reserve(capacity.0, capacity.1);
        for (p, name, m) in rows {
            v.insert_inner(p, name, m, false)?;
        }
        v.rebuild_rollups();
        Ok(v)
    }
    fn subtree(&self, n: Id) -> Vec<Id> {
        let mut nodes = vec![n];
        let mut i = 0;
        while i < nodes.len() {
            if self.is_dir(nodes[i]) {
                nodes.extend(self.children(nodes[i]));
            }
            i += 1;
        }
        nodes
    }
    pub fn rebuild_rollups(&mut self) {
        self.rollup_count();
    }
    pub(super) fn rollup_count(&mut self) -> usize {
        self.names.stats.fill(Totals::default());
        // Accumulate each directory in registers and pack its totals once.
        // The stack contains only unfinished ancestors, even for a wide root.
        let mut stack = vec![(
            Id::ROOT,
            self.dirs[&Id::ROOT].first,
            Totals::default(),
            [0; 2],
        )];
        let mut visited = 0;
        while let Some((parent, next, totals, upper)) = stack.last_mut() {
            if *next == Id::NONE {
                let dir = self.dirs.get_mut(parent).expect("directory frame");
                dir.files = totals.files;
                dir.dirs = totals.dirs;
                dir.upper = *upper;
                dir.revision = self.generation + 1;
                self.c.logical[parent.i()] = totals.logical;
                self.c.allocated.set(*parent, totals.allocated);
                stack.pop();
                visited += 1;
                if let Some((_, next, sum, bounds)) = stack.last_mut() {
                    let id = *next;
                    *next = self.c.next[id.i()];
                    accumulate(sum, bounds, self.contribution(id));
                }
                continue;
            }
            let child = *next;
            if self.is_dir(child) {
                stack.push((child, self.dirs[&child].first, Totals::default(), [0; 2]));
                continue;
            }
            *next = self.c.next[child.i()];
            let value = Totals {
                logical: self.logical(child),
                allocated: self.allocated(child),
                files: 1,
                dirs: 0,
            };
            accumulate(totals, upper, value);
            let ext = self.ext(child) as usize;
            let stats = &mut self.names.stats[ext];
            stats.logical += value.logical;
            stats.allocated += value.allocated;
            stats.files += 1;
            visited += 1;
        }
        self.changed();
        visited
    }
    /// # Errors
    /// Rejects cycles, moving the root, invalid components and arena exhaustion.
    pub fn move_entry(&mut self, n: Id, p: Id, name: &[u8]) -> io::Result<()> {
        let mut a = p;
        while a != Id::NONE {
            if a == n {
                return Err(io::Error::other("directory cycle"));
            }
            a = self.parent(a);
        }
        if self.child(p, name).is_some_and(|id| id != n) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let old_hash = self.name_hash(n);
        let span = self.names.add(n, name, self.is_dir(n))?;

        self.propagate(n, false);
        self.detach(n, old_hash);
        self.c.span[n.i()] = span;
        self.set_name_flags(n, false);
        self.attach(n, p);

        self.propagate(n, true);
        self.changed();
        Ok(())
    }
    /// Refresh an existing inode. Replacement and type changes use remove/insert.
    pub fn update(&mut self, n: Id, m: Metadata) {
        let links: Vec<_> = self.links(n).collect();
        let multi = links.len() > 1 || m.flags.contains(F::MULTILINK);
        let mut logical = false;
        let mut allocated = false;
        let mut modified = false;
        for x in links {
            let i = x.i();
            let dup = self.flags(x) & F::IS_HARDLINK_DUP;
            let bytes = if dup.is_empty() && !m.flags.contains(F::IS_DATALESS) {
                m.allocated
            } else {
                0
            };
            let sizes =
                !self.is_dir(x) && (self.logical(x) != m.logical || self.allocated(x) != bytes);
            if sizes {
                logical |= self.logical(x) != m.logical;
                allocated |= self.allocated(x) != bytes;
                self.propagate(x, false);
                self.c.logical[i] = m.logical;
                self.c.allocated.set(x, bytes);
                self.propagate(x, true);
            }
            modified |= self.modified(x) != m.modified;
            self.c.modified.set(x, m.modified.cast_unsigned());
            self.c.created.set(x, m.created.cast_unsigned());
            self.c.flags[i] = ((m.flags - F::IS_HARDLINK_DUP) | dup).bits();
            if multi {
                self.c.flags[i] |= F::MULTILINK.bits();
            }
            self.set_name_flags(x, m.flags.contains(F::IS_HIDDEN));
        }
        self.metadata_changed(logical, allocated, modified);
    }
    /// Remove a non-root subtree. Transfer physical ownership before subtracting
    /// the subtree so links on either side of its boundary remain balanced.
    /// # Panics
    /// The entry must be live, registered and non-root.
    pub fn remove(&mut self, n: Id) {
        let nodes = self.subtree(n);
        for &x in &nodes {
            let hash = self.inode_hash(x);
            self.inodes
                .find_entry(hash, |&y| x == y)
                .expect("registered inode")
                .remove();
            if self.flags(x).contains(F::MULTILINK) && !self.flags(x).contains(F::IS_HARDLINK_DUP) {
                let next = self.links(x).next();
                if let Some(y) = next {
                    self.propagate(y, false);
                    self.c.flags[y.i()] &= !F::IS_HARDLINK_DUP.bits();
                    self.c.allocated.set(y, self.allocated(x));
                    self.propagate(y, true);
                }
            }
        }
        self.propagate(n, false);
        self.detach(n, self.name_hash(n));
        for x in nodes {
            if x != n && !self.is_dir(x) {
                let e = self.ext(x) as usize;
                let t = self.totals(x);
                let s = &mut self.names.stats[e];
                s.files -= 1;
                s.logical -= t.logical;
                s.allocated -= t.allocated;
            }

            self.dirs.remove(&x);
            self.names.exceptions.remove(&x);
            self.c.flags[x.i()] = F::TOMBSTONE.bits();
            self.free.push(x);
        }
        self.changed();
    }
}
