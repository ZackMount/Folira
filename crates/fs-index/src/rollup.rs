use super::{Dir, EntryId as Id, F, Metadata, Totals, VolumeIndex, directories::Bounds};
use std::io;
fn adjust<T: std::ops::AddAssign + std::ops::SubAssign>(dst: &mut T, x: T, add: bool) {
    if add { *dst += x } else { *dst -= x }
}
fn accumulate(sum: &mut Totals, upper: &mut Bounds, id: Id, value: Totals) {
    sum.logical += value.logical;
    sum.allocated += value.allocated;
    sum.files += value.files;
    sum.dirs += value.dirs;
    upper.include(id, [value.logical, value.allocated]);
}
#[derive(Default)]
pub(super) struct Batch {
    pub changed: bool,
    parent: Option<(Id, Totals)>,
}
impl VolumeIndex {
    // Adjacent sibling edits update their direct parent immediately. Higher ancestors
    // receive one net delta when the parent changes or the slice is published.
    fn flush_parent(&mut self) {
        let Some((child, old)) = self.batch.as_mut().and_then(|b| b.parent.take()) else {
            return;
        };
        let new = self.totals(child);
        let mut parent = self.parent(child);
        let mut bounds = [new.logical, new.allocated];
        let mut source = child;
        while parent != Id::NONE {
            self.remember(parent);
            let logical = self.logical(parent) - old.logical + new.logical;
            let allocated = self.allocated(parent) - old.allocated + new.allocated;
            let dir = self.dirs.get_mut(parent).expect("ancestor");
            dir.files = dir.files - old.files + new.files;
            dir.dirs = dir.dirs - old.dirs + new.dirs;
            dir.revision = self.generation + 1;
            dir.bounds.include(source, bounds);
            source = parent;
            self.c.logical.set(parent, logical);
            self.c.allocated.set(parent, allocated);
            self.mark_dirty(parent);
            bounds = [logical, allocated];
            parent = self.parent(parent);
        }
    }
    /// Apply one bounded sibling slice. Read aggregate values only after the slice returns.
    pub fn edit_batch<T>(&mut self, edit: impl FnOnce(&mut Self) -> T) -> T {
        self.begin_batch();
        let result = edit(self);
        self.finish_batch();
        result
    }
    /// For owners that also mutate journal state. Pair with `finish_batch` on
    /// both success and error before exposing the index to readers.
    pub fn begin_batch(&mut self) {
        self.batch = Some(Batch::default());
    }
    pub fn finish_batch(&mut self) {
        self.flush_parent();
        if self.batch.take().is_some_and(|b| b.changed) {
            self.publish_changes();
        }
        self.compact_if_needed();
    }
    /// A directory event can observe sibling changes earlier in the same batch.
    pub fn observed_logical(&mut self, id: Id) -> u64 {
        if self.is_dir(id) {
            self.flush_parent();
        }
        self.logical(id)
    }
    /// Append a directory from the cold scanner. Finish with `finish_build`.
    /// # Errors
    /// Propagates invalid names and capacity limits.
    pub fn append_scanned(&mut self, parent: Id, name: &[u8], meta: Metadata) -> io::Result<Id> {
        self.insert_inner(parent, name, meta, false)
    }
    pub fn finish_build(&mut self) {
        self.rebuild_rollups();
        self.trim();
    }

    pub(super) fn attach(&mut self, n: Id, p: Id) {
        self.c.parent[n.i()] = p;

        if p == Id::NONE {
            return;
        }
        self.remember(p);
        let d = self.dirs.get_mut(p).expect("parent directory");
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
        self.propagate_with_extension(n, add, self.ext(n));
    }
    fn propagate_with_extension(&mut self, n: Id, add: bool, ext: u32) {
        let parent = self.parent(n);
        if self.batch.is_some()
            && parent != Id::NONE
            && self.batch.as_ref().and_then(|b| b.parent).map(|v| v.0) != Some(parent)
        {
            self.flush_parent();
            let old = self.totals(parent);
            self.batch.as_mut().expect("active batch").parent = Some((parent, old));
        }
        let t = self.contribution(n);
        if !self.is_dir(n) {
            let s = &mut self.names.stats[ext as usize];
            adjust(&mut s.logical, t.logical, add);
            adjust(&mut s.allocated, t.allocated, add);
            adjust(&mut s.files, 1, add);
        }
        let mut child = [t.logical, t.allocated];
        let mut source = n;
        let mut p = self.parent(n);
        while p != Id::NONE {
            self.remember(p);
            let d = self.dirs.get_mut(p).expect("parent directory");
            d.revision = self.generation + 1;
            if add {
                d.bounds.include(source, child);
                source = p;
            }
            adjust(&mut d.files, t.files, add);
            adjust(&mut d.dirs, t.dirs, add);
            let mut logical = self.logical(p);
            adjust(&mut logical, t.logical, add);
            self.c.logical.set(p, logical);
            let mut allocated = self.c.allocated.get(p);
            adjust(&mut allocated, t.allocated, add);
            self.c.allocated.set(p, allocated);
            self.mark_dirty(p);
            if self.batch.is_some() {
                break;
            }
            child = [logical, allocated];
            p = self.parent(p);
        }
    }
    fn allocate(&mut self) -> io::Result<Id> {
        if let Some(n) = self.free.pop() {
            self.remember(n);
            self.reuse_epoch += 1;
            if self.reused.len() == 4096 {
                self.reused.pop_front();
            }
            self.reused.push_back(n);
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
        c.logical.compact.push(0);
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
        self.ensure_name_space(name.len())?;
        let n = self.allocate()?;
        let i = n.i();
        let dir = meta.flags.contains(F::IS_DIR);
        self.c.span[i] = match self.names.add(n, name, dir, incremental.then_some(0)) {
            Ok(s) => s,
            Err(e) => {
                self.free.push(n);
                return Err(e);
            }
        };
        let flags = meta.flags - F::TOMBSTONE - F::IS_HARDLINK_DUP;
        self.c.flags[i] = self
            .name_flags(n, flags, flags.contains(F::IS_HIDDEN))
            .bits();
        self.c.inode[i] = meta.inode;
        self.c.modified.set(n, meta.modified.cast_unsigned());
        self.c.created.set(n, meta.created.cast_unsigned());
        if dir {
            self.dirs.insert(
                n,
                Dir {
                    revision: self.generation,
                    bounds: Bounds::EMPTY,
                    first: Id::NONE,
                    direct: 0,
                    files: 0,
                    dirs: 0,
                },
            );
        }
        let multilink = !dir && meta.flags.contains(F::MULTILINK);
        let owner = if multilink {
            self.links(n)
                .find(|&id| !self.flags(id).contains(F::IS_HARDLINK_DUP))
        } else {
            None
        };
        let dup = owner.is_some();
        if dup {
            self.c.flags[i] |= F::IS_HARDLINK_DUP.bits();
        }
        self.c.logical.set(n, if dir { 0 } else { meta.logical });
        let allocated = if dir || dup || meta.flags.contains(F::IS_DATALESS) {
            0
        } else {
            meta.allocated
        };
        self.c.allocated.set(n, allocated);
        self.attach(n, p);
        if multilink {
            self.register(n);
        }

        if incremental {
            self.mark_dirty(n);
            self.propagate(n, true);
            self.changed();
        }
        Ok(n)
    }
    /// Parent must be a live directory and the component unique.
    /// # Errors
    /// Invalid name or exhausted compact identifiers.
    pub fn insert(&mut self, p: Id, name: &[u8], m: Metadata) -> io::Result<Id> {
        let promotion = self.find_untracked_hardlinks(std::iter::once(m));
        self.promote_hardlinks(promotion);
        self.insert_known_links(p, name, m)
    }
    /// Insert after resolving any untracked sibling links against this revision.
    /// # Errors
    /// Propagates encoding and capacity errors.
    pub fn insert_known_links(&mut self, p: Id, name: &[u8], m: Metadata) -> io::Result<Id> {
        self.insert_inner(p, name, m, true)
    }
    /// Reserve the known scan batch sizes before merging worker arenas.
    pub fn reserve(&mut self, entries: usize, name_bytes: usize) {
        let c = &mut self.c;
        c.parent.reserve_exact(entries);
        c.next.reserve_exact(entries);
        c.span.reserve_exact(entries);
        c.flags.reserve_exact(entries);
        c.logical.compact.reserve_exact(entries);
        c.allocated.compact.reserve_exact(entries);
        c.modified.compact.reserve_exact(entries);
        c.created.compact.reserve_exact(entries);
        c.inode.reserve_exact(entries);
        self.names.lower.reserve_exact(name_bytes);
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
        v.finish_build();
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
        if self.has_readers() {
            for i in 0..self.slots() {
                let id = Id(i as u32);
                if self.live(id) && self.is_dir(id) {
                    self.remember(id);
                }
            }
        }
        // The file columns are contiguous, but siblings may be far apart after
        // a merge. Keep only the unfinished totals in a dense directory array.
        let mut sums = vec![Totals::default(); self.dirs.slot_count()];
        self.names.stats.fill(Totals::default());
        self.dirs.begin_rollup();
        let mut ready = Vec::with_capacity(self.dirs.slot_count());
        ready.push(Id::ROOT);
        let mut visited = 0;
        for i in 1..self.slots() {
            let id = Id(i as u32);
            if !self.live(id) {
                continue;
            }
            let parent = self.parent(id);
            // Until this row is finalized, dirs counts unfinished direct subdirs.
            if self.is_dir(id) {
                self.dirs.get_mut(parent).expect("parent").dirs += 1;
                ready.push(id);
                continue;
            }
            let value = Totals {
                logical: self.logical(id),
                allocated: self.allocated(id),
                files: 1,
                dirs: 0,
            };
            let sum = &mut sums[self.dirs.slot(parent)];
            let dir = self.dirs.get_mut(parent).expect("parent");
            accumulate(sum, &mut dir.bounds, id, value);
            let ext = self.ext(id) as usize;
            let stats = &mut self.names.stats[ext];
            stats.logical += value.logical;
            stats.allocated += value.allocated;
            stats.files += 1;
            visited += 1;
        }

        // Slot reuse and moves invalidate ID ordering. Leaves always finish
        // before parents, and cycles fail the snapshot's visited-count check.
        ready.retain(|id| self.dirs[id].dirs == 0);
        while let Some(id) = ready.pop() {
            let mut totals = sums[self.dirs.slot(id)];
            let dir = self.dirs.get_mut(id).expect("ready directory");
            dir.files = totals.files;
            dir.dirs = totals.dirs;
            dir.revision = self.generation + 1;
            self.c.logical.set(id, totals.logical);
            self.c.allocated.set(id, totals.allocated);
            visited += 1;
            if id != Id::ROOT {
                let parent = self.parent(id);
                let sum = &mut sums[self.dirs.slot(parent)];
                let dir = self.dirs.get_mut(parent).expect("parent");
                totals.dirs += 1;
                accumulate(sum, &mut dir.bounds, id, totals);
                dir.dirs -= 1;
                if dir.dirs == 0 {
                    ready.push(parent);
                }
            }
        }
        self.mark_all_dirty();
        self.changed();
        visited
    }
    /// # Errors
    /// Rejects cycles, moving the root, invalid components and arena exhaustion.
    pub fn move_entry(&mut self, n: Id, p: Id, name: &[u8]) -> io::Result<()> {
        self.flush_parent();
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
        self.remember(n);
        let had_os_hidden =
            self.flags(n).contains(F::IS_HIDDEN) && !self.lower(n).starts_with(b".");
        self.ensure_name_space(name.len())?;
        let previous = self.c.span[n.i()];
        // A unique wide suffix can be recycled by this rename, so resolve
        // its ID before replacing its dictionary key.
        let old_ext = self.ext(n);
        let span = self.names.add(n, name, self.is_dir(n), Some(old_ext))?;
        self.names.dead_lower += usize::from(previous.len);

        self.propagate_with_extension(n, false, old_ext);
        self.flush_parent();
        self.detach(n, old_hash);
        self.c.span[n.i()] = span;
        self.c.flags[n.i()] = self.name_flags(n, self.flags(n), had_os_hidden).bits();
        self.attach(n, p);

        if self.is_dir(n) {
            // A directory rename also changes every descendant path.
            let mut pending = vec![n];
            while let Some(id) = pending.pop() {
                self.mark_dirty(id);
                if self.views.floor == self.generation + 1 {
                    break;
                }
                pending.extend(self.children(id).take(4097));
                if pending.len() > 4096 {
                    self.mark_all_dirty();
                    break;
                }
            }
        } else {
            self.mark_dirty(n);
        }
        self.propagate(n, true);
        self.names.release_extension(old_ext);
        self.changed();
        self.compact_if_needed();
        Ok(())
    }
    /// Refresh an existing inode. Replacement and type changes use remove/insert.
    pub fn update(&mut self, n: Id, m: Metadata) {
        let linked = (self.flags(n) | m.flags).contains(F::MULTILINK) && !self.is_dir(n);
        if linked && !self.flags(n).contains(F::MULTILINK) {
            self.promote_link(n);
        }
        let links = if linked {
            self.links(n).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let (mut logical, mut allocated) = (false, false);
        let (mut modified, mut created) = (false, false);
        let (mut dataless, mut flags_changed) = (false, false);
        let mut changed = false;
        for x in links.into_iter().chain((!linked).then_some(n)) {
            let before = self.metadata(x);
            let i = x.i();
            let dup = before.flags & F::IS_HARDLINK_DUP;
            let trashed = before.flags & F::TRASHED;
            let bytes = if dup.is_empty() && !m.flags.contains(F::IS_DATALESS) {
                m.allocated
            } else {
                0
            };
            let sizes =
                !self.is_dir(x) && (before.logical != m.logical || before.allocated != bytes);
            let mut flags = (m.flags - F::IS_HARDLINK_DUP) | dup | trashed;
            flags.set(F::MULTILINK, linked || m.flags.contains(F::MULTILINK));
            let flags = self.name_flags(x, flags, m.flags.contains(F::IS_HIDDEN));
            let dates = (before.modified, before.created) != (m.modified, m.created);
            if !sizes && !dates && before.flags == flags {
                continue;
            }
            self.remember(x);
            if sizes {
                logical |= before.logical != m.logical;
                allocated |= before.allocated != bytes;
                self.propagate(x, false);
                self.c.logical.set(x, m.logical);
                self.c.allocated.set(x, bytes);
                self.propagate(x, true);
            }
            modified |= before.modified != m.modified;
            created |= before.created != m.created;
            self.c.modified.set(x, m.modified.cast_unsigned());
            self.c.created.set(x, m.created.cast_unsigned());
            self.c.flags[i] = flags.bits();
            let diff_flags = before.flags ^ flags;
            dataless |= diff_flags.contains(F::IS_DATALESS);
            flags_changed |= diff_flags.intersects(F::IS_HIDDEN | F::IS_SYMLINK | F::IS_DATALESS);
            self.mark_dirty(x);
            changed = true;
        }
        if changed {
            let next = self.generation + 1;
            if logical {
                self.changes.logical = next;
            }
            if allocated {
                self.changes.allocated = next;
            }
            if modified {
                self.changes.modified = next;
            }
            if created {
                self.changes.created = next;
            }
            if dataless {
                self.changes.dataless = next;
            }
            if flags_changed {
                self.changes.flags = next;
            }
            self.invalidate();
        }
    }
    /// Refresh a live directory's inode/device identity in place (e.g. reconciling
    /// macOS APFS firmlink stub inodes from `getattrlistbulk` with `lstat` targets)
    /// without removing children or disturbing rollups.
    /// # Panics
    /// The target entry must be a live directory.
    pub fn rekey_directory(&mut self, n: Id, m: Metadata) {
        assert!(self.live(n) && self.is_dir(n));
        let before = self.generation;
        let inode_changed = self.c.inode[n.i()] != m.inode;
        if inode_changed {
            self.remember(n);
            self.c.inode[n.i()] = m.inode;
        }
        self.update(n, m);
        if inode_changed && self.generation == before {
            self.mark_dirty(n);
            self.invalidate();
        }
    }
    /// Remove a non-root subtree. Transfer physical ownership before subtracting
    /// the subtree so links on either side of its boundary remain balanced.
    /// # Panics
    /// The entry must be live, registered and non-root.
    pub fn remove(&mut self, n: Id) {
        if self.is_dir(n) {
            self.flush_parent();
        }
        let nodes = self.subtree(n);
        if self.has_readers() {
            for &id in &nodes {
                self.remember(id);
            }
        }
        if let Some(removed) = &mut self.removed {
            removed.extend_from_slice(&nodes);
        }
        for &x in &nodes {
            if !self.flags(x).contains(F::MULTILINK) || self.is_dir(x) {
                continue;
            }
            let hash = self.inode_hash(x);
            self.inodes
                .find_entry(hash, |&y| x == y)
                .expect("registered inode")
                .remove();
            if self.flags(x).contains(F::MULTILINK) && !self.flags(x).contains(F::IS_HARDLINK_DUP) {
                let next = self.links(x).next();
                if let Some(y) = next {
                    self.remember(y);
                    self.mark_dirty(y);
                    self.propagate(y, false);
                    self.c.flags[y.i()] &= !F::IS_HARDLINK_DUP.bits();
                    self.c.allocated.set(y, self.allocated(x));
                    self.propagate(y, true);
                }
            }
        }
        self.propagate(n, false);
        if self.is_dir(n) {
            self.flush_parent();
        }
        self.detach(n, self.name_hash(n));
        for x in nodes {
            self.mark_dirty(x);
            if self.is_dir(x) {
                self.dirs.remove(x);
                self.wide_dirs.remove(&x);
            } else {
                let ext = self.ext(x);
                if x != n {
                    let t = self.totals(x);
                    let s = &mut self.names.stats[ext as usize];
                    s.files -= 1;
                    s.logical -= t.logical;
                    s.allocated -= t.allocated;
                }
                self.names.release_extension(ext);
            }
            self.names.retire(x, self.c.span[x.i()]);
            self.c.flags[x.i()] = F::TOMBSTONE.bits();
            self.free.push(x);
        }
        self.changed();
        self.compact_if_needed();
    }
}
