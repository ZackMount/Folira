//! In-place Trash state and macOS Trash path classification for [`VolumeIndex`].

use super::{EntryId, F, VolumeIndex};

impl VolumeIndex {
    /// Monotonic counter incremented when in-place `TRASHED` flags change without altering
    /// tree structure, entry sizes, or Treemap block layout.
    #[must_use]
    pub fn trash_epoch(&self) -> u64 {
        self.trash_epoch
    }
    #[must_use]
    pub fn is_trashed(&self, id: EntryId) -> bool {
        self.flags(id).contains(F::TRASHED)
    }
    /// Toggle `EntryFlags::TRASHED` across `root` and all live descendants in place without
    /// modifying entry sizes, ancestor rollups, sort views, or `generation`.
    pub fn set_trashed_subtree(&mut self, root: EntryId, trashed: bool) -> usize {
        if (root.0 as usize) >= self.slots() || !self.live(root) {
            return 0;
        }
        let bit = F::TRASHED.bits();
        let mut stack = vec![root];
        let mut changed = 0usize;
        let mut recording = self.has_readers();
        let mut pending = Vec::new();
        while let Some(id) = stack.pop() {
            let had = self.c.flags[id.i()] & bit != 0;
            if had != trashed {
                if recording {
                    pending.push(id);
                    // Bound temporary space and take the history lock once per chunk.
                    if pending.len() == 1024 {
                        self.history.record_trash(&pending);
                        pending.clear();
                        recording = self.has_readers();
                    }
                }
                self.c.flags[id.i()] ^= bit;
                changed += 1;
            }
            if self.is_dir(id) {
                for child in self.children(id) {
                    if self.live(child) {
                        stack.push(child);
                    }
                }
            }
        }
        if !pending.is_empty() {
            self.history.record_trash(&pending);
        }
        if changed > 0 {
            self.trash_epoch = self.trash_epoch.wrapping_add(1);
        }
        changed
    }
    /// Clear `EntryFlags::TRASHED` on a single entry (e.g. when restoring a child inside a
    /// trashed directory recreates live ancestor directories).
    pub fn set_trashed_single(&mut self, id: EntryId, trashed: bool) -> bool {
        if (id.0 as usize) >= self.slots() || !self.live(id) {
            return false;
        }
        let bit = F::TRASHED.bits();
        let had = self.c.flags[id.i()] & bit != 0;
        if had == trashed {
            return false;
        }
        if self.has_readers() {
            self.history.record_trash(&[id]);
        }
        self.c.flags[id.i()] ^= bit;
        self.trash_epoch = self.trash_epoch.wrapping_add(1);
        true
    }
    /// Return all top-level live entries currently marked `TRASHED` (whose parent is not marked).
    #[must_use]
    pub fn trashed_roots(&self) -> Vec<EntryId> {
        let bit = F::TRASHED.bits();
        let tomb = F::TOMBSTONE.bits();
        let mut out = Vec::new();
        for (i, &flags) in self.c.flags.iter().enumerate() {
            if flags & bit == 0 || flags & tomb != 0 {
                continue;
            }
            let id = EntryId(i as u32);
            let parent = self.parent(id);
            if parent == EntryId::NONE || self.c.flags[parent.i()] & bit == 0 {
                out.push(id);
            }
        }
        out
    }
    /// Zero-allocation `O(depth)` check for whether `id` is a trashed item: either marked
    /// in-place with `EntryFlags::TRASHED` or residing strictly inside a macOS Trash folder
    /// (`~/.Trash/<item>`, `/.Trashes/<uid>/<item>`, or `/Volumes/<vol>/.Trashes/<uid>/<item>`).
    #[must_use]
    pub fn is_trashed_item(&self, id: EntryId) -> bool {
        if self.is_trashed(id) {
            return true;
        }
        if id == EntryId::ROOT {
            return false;
        }
        let norm_mount = normalized_mount(&self.volume.mount);
        if mount_is_trash_dir_or_inside(norm_mount) {
            return true;
        }
        let mount_is_root = norm_mount.is_empty();
        let mount_is_users = norm_mount.eq_ignore_ascii_case(b"/Users");
        let mount_is_home = strip_prefix_ci(norm_mount, b"/Users/")
            .is_some_and(|rest| !rest.is_empty() && !rest.contains(&b'/'));

        // Walk strictly above `id` so the Trash root container itself is not treated as a trashed item.
        let mut cur = self.parent(id);
        let mut steps_below_cur = 1usize;
        while cur != EntryId::NONE && cur != EntryId::ROOT {
            let parent = self.parent(cur);
            let entry_name = self.name(cur);
            // `<mount>/.Trashes/<uid>/<item>` requires at least 2 levels below `.Trashes`.
            if entry_name.eq_ignore_ascii_case(b".Trashes")
                && parent == EntryId::ROOT
                && steps_below_cur >= 2
            {
                return true;
            }
            if entry_name.eq_ignore_ascii_case(b".Trash") {
                if mount_is_home && parent == EntryId::ROOT {
                    return true;
                }
                if mount_is_users
                    && parent != EntryId::ROOT
                    && parent != EntryId::NONE
                    && self.parent(parent) == EntryId::ROOT
                {
                    return true;
                }
                if mount_is_root && parent != EntryId::ROOT && parent != EntryId::NONE {
                    let gp = self.parent(parent);
                    if gp != EntryId::ROOT
                        && gp != EntryId::NONE
                        && self.name(gp).eq_ignore_ascii_case(b"Users")
                        && self.parent(gp) == EntryId::ROOT
                    {
                        return true;
                    }
                }
            }
            cur = parent;
            steps_below_cur += 1;
        }
        false
    }

    /// Return `(whole_volume_is_trash, trash_container_and_subdir_ids)` for fast O(1) per-entry
    /// `trashed:` filtering across millions of entries without per-entry ancestor walks.
    #[must_use]
    pub fn trash_parent_dirs(&self) -> (bool, Vec<EntryId>) {
        let norm_mount = normalized_mount(&self.volume.mount);
        if mount_is_trash_dir_or_inside(norm_mount) {
            return (true, Vec::new());
        }
        let mut roots = Vec::new();
        for child in self.children(EntryId::ROOT) {
            if self.is_dir(child) && self.name(child).eq_ignore_ascii_case(b".Trashes") {
                for uid_dir in self.children(child) {
                    if self.is_dir(uid_dir) {
                        roots.push(uid_dir);
                    }
                }
            }
        }
        let mount_is_root = norm_mount.is_empty();
        let mount_is_users = norm_mount.eq_ignore_ascii_case(b"/Users");
        let mount_is_home = strip_prefix_ci(norm_mount, b"/Users/")
            .is_some_and(|rest| !rest.is_empty() && !rest.contains(&b'/'));
        if mount_is_home {
            self.collect_trash_child(EntryId::ROOT, &mut roots);
        } else if mount_is_users {
            for user_dir in self.children(EntryId::ROOT) {
                if self.is_dir(user_dir) {
                    self.collect_trash_child(user_dir, &mut roots);
                }
            }
        } else if mount_is_root {
            for top in self.children(EntryId::ROOT) {
                if self.is_dir(top) && self.name(top).eq_ignore_ascii_case(b"Users") {
                    for user_dir in self.children(top) {
                        if self.is_dir(user_dir) {
                            self.collect_trash_child(user_dir, &mut roots);
                        }
                    }
                }
            }
        }
        let mut all_dirs = Vec::new();
        while let Some(dir) = roots.pop() {
            all_dirs.push(dir);
            for child in self.children(dir) {
                if self.is_dir(child) {
                    roots.push(child);
                }
            }
        }
        (false, all_dirs)
    }

    fn collect_trash_child(&self, dir: EntryId, out: &mut Vec<EntryId>) {
        for child in self.children(dir) {
            if self.is_dir(child) && self.name(child).eq_ignore_ascii_case(b".Trash") {
                out.push(child);
            }
        }
    }
}

fn normalized_mount(path: &std::path::Path) -> &[u8] {
    let mount = path.as_os_str().as_encoded_bytes();
    let trimmed = mount.strip_suffix(b"/").unwrap_or(mount);
    strip_prefix_ci(trimmed, b"/System/Volumes/Data")
        .filter(|rest| rest.is_empty() || rest.starts_with(b"/"))
        .unwrap_or(trimmed)
}

fn strip_prefix_ci<'a>(bytes: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    let head = bytes.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &bytes[prefix.len()..])
}

fn mount_is_trash_dir_or_inside(norm: &[u8]) -> bool {
    if let Some(rest) = strip_prefix_ci(norm, b"/.Trashes")
        && (rest.is_empty() || rest.starts_with(b"/"))
    {
        return true;
    }
    if let Some(after_users) = strip_prefix_ci(norm, b"/Users/")
        && let Some(slash) = after_users.iter().position(|&b| b == b'/')
        && slash > 0
        && let Some(after_trash) = strip_prefix_ci(&after_users[slash..], b"/.Trash")
        && (after_trash.is_empty() || after_trash.starts_with(b"/"))
    {
        return true;
    }
    if let Some(after_vols) = strip_prefix_ci(norm, b"/Volumes/")
        && let Some(slash) = after_vols.iter().position(|&b| b == b'/')
        && slash > 0
        && let Some(after_trashes) = strip_prefix_ci(&after_vols[slash..], b"/.Trashes")
        && (after_trashes.is_empty() || after_trashes.starts_with(b"/"))
    {
        return true;
    }
    false
}
