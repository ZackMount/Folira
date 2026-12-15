#![forbid(unsafe_code)]
//! Seeded differential tests comparing `VolumeIndex` incremental mutations, hardlink
//! ownership transfer, directory rollups, extension stats, snapshots, and cached sorts
//! against a slow, independent reference tree model.

use fs_index::{
    EntryFlags as F, EntryId as Id, Metadata, Totals, Volume, VolumeId, VolumeIndex,
    sort::{SortColumn, SortOrder},
};
use std::collections::{BTreeMap, HashMap};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    fn usize(&mut self, bound: usize) -> usize {
        ((self.next() >> 32) as usize) % bound
    }
}

#[derive(Clone, Debug)]
struct RefNode {
    parent: Option<u64>,
    name: Vec<u8>,
    inode: u64,
    logical: u64,
    raw_allocated: u64,
    modified: i64,
    created: i64,
    flags: F,
}

/// Independent reference model: stores raw nodes by opaque handle without sharing
/// `VolumeIndex`'s rollup, hardlink-dup, extension-stat, or sort-cache code.
struct RefTree {
    mount: Vec<u8>,
    next_key: u64,
    nodes: BTreeMap<u64, RefNode>,
    /// Maps reference node key -> live `VolumeIndex` `EntryId`.
    prod_id: HashMap<u64, Id>,
    ops_log: Vec<String>,
}

impl RefTree {
    fn new(mount: &[u8], root: Metadata) -> Self {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            0,
            RefNode {
                parent: None,
                name: mount
                    .rsplit(|&b| b == b'/')
                    .find(|p| !p.is_empty())
                    .unwrap_or(b"/")
                    .to_vec(),
                inode: root.inode,
                logical: 0,
                raw_allocated: 0,
                modified: root.modified,
                created: root.created,
                flags: root.flags | F::IS_DIR,
            },
        );
        let mut prod_id = HashMap::new();
        prod_id.insert(0, Id::ROOT);
        Self {
            mount: mount.to_vec(),
            next_key: 1,
            nodes,
            prod_id,
            ops_log: Vec::new(),
        }
    }

    fn full_path(&self, key: u64) -> Vec<u8> {
        let mut parts = Vec::new();
        let mut cur = key;
        while let Some(parent) = self.nodes[&cur].parent {
            parts.push(self.nodes[&cur].name.clone());
            cur = parent;
        }
        parts.reverse();
        let mut out = self.mount.clone();
        for part in parts {
            if !out.ends_with(b"/") {
                out.push(b'/');
            }
            out.extend_from_slice(&part);
        }
        out
    }

    fn child_by_name(&self, parent: u64, name: &[u8]) -> Option<u64> {
        self.nodes
            .iter()
            .find_map(|(&k, n)| (n.parent == Some(parent) && n.name == name).then_some(k))
    }

    fn is_ancestor(&self, anc: u64, mut node: u64) -> bool {
        loop {
            if node == anc {
                return true;
            }
            let Some(p) = self.nodes[&node].parent else {
                return false;
            };
            node = p;
        }
    }

    fn dirs(&self) -> Vec<u64> {
        self.nodes
            .iter()
            .filter_map(|(&k, n)| n.flags.contains(F::IS_DIR).then_some(k))
            .collect()
    }

    fn non_root(&self) -> Vec<u64> {
        self.nodes.keys().copied().filter(|&k| k != 0).collect()
    }

    fn files(&self) -> Vec<u64> {
        self.nodes
            .iter()
            .filter_map(|(&k, n)| (!n.flags.contains(F::IS_DIR)).then_some(k))
            .collect()
    }

    fn insert(
        &mut self,
        index: &mut VolumeIndex,
        parent: u64,
        name: &[u8],
        meta: Metadata,
    ) -> Result<u64> {
        let key = self.next_key;
        self.next_key += 1;
        let parent_id = self.prod_id[&parent];
        let id = index.insert(parent_id, name, meta)?;
        self.nodes.insert(
            key,
            RefNode {
                parent: Some(parent),
                name: name.to_vec(),
                inode: meta.inode,
                logical: if meta.flags.contains(F::IS_DIR) {
                    0
                } else {
                    meta.logical
                },
                raw_allocated: if meta.flags.contains(F::IS_DIR) {
                    0
                } else {
                    meta.allocated
                },
                modified: meta.modified,
                created: meta.created,
                flags: meta.flags - F::TOMBSTONE - F::IS_HARDLINK_DUP,
            },
        );
        self.prod_id.insert(key, id);
        self.ops_log.push(format!(
            "insert parent={parent} name={:?} inode={} dir={} -> key={key}",
            String::from_utf8_lossy(name),
            meta.inode,
            meta.flags.contains(F::IS_DIR)
        ));
        Ok(key)
    }

    fn update(&mut self, index: &mut VolumeIndex, key: u64, meta: Metadata) {
        let id = self.prod_id[&key];
        index.update(id, meta);
        let target_inode = self.nodes[&key].inode;
        let target_dev = self.nodes[&key].flags & F::DATA_DEVICE;
        let is_dir = self.nodes[&key].flags.contains(F::IS_DIR);
        let affected: Vec<u64> = if is_dir {
            vec![key]
        } else {
            self.nodes
                .iter()
                .filter_map(|(&k, n)| {
                    (!n.flags.contains(F::IS_DIR)
                        && n.inode == target_inode
                        && (n.flags & F::DATA_DEVICE) == target_dev)
                        .then_some(k)
                })
                .collect()
        };
        let linked = affected.len() > 1
            || (!is_dir && (self.nodes[&key].flags | meta.flags).contains(F::MULTILINK));
        for k in affected {
            let node = self.nodes.get_mut(&k).expect("live node");
            if !is_dir {
                node.logical = meta.logical;
                node.raw_allocated = meta.allocated;
            }
            node.modified = meta.modified;
            node.created = meta.created;
            let trashed = node.flags & F::TRASHED;
            let mut flags = (meta.flags - F::IS_HARDLINK_DUP) | trashed;
            if linked {
                flags |= F::MULTILINK;
            }
            node.flags = flags;
        }
        self.ops_log.push(format!(
            "update key={key} logical={} alloc={} mod={} cr={}",
            meta.logical, meta.allocated, meta.modified, meta.created
        ));
    }

    fn move_entry(
        &mut self,
        index: &mut VolumeIndex,
        key: u64,
        new_parent: u64,
        new_name: &[u8],
    ) -> Result<()> {
        let id = self.prod_id[&key];
        let parent_id = self.prod_id[&new_parent];
        index.move_entry(id, parent_id, new_name)?;
        let node = self.nodes.get_mut(&key).expect("live node");
        node.parent = Some(new_parent);
        node.name = new_name.to_vec();
        self.ops_log.push(format!(
            "move key={key} -> parent={new_parent} name={:?}",
            String::from_utf8_lossy(new_name)
        ));
        Ok(())
    }

    fn remove(&mut self, index: &mut VolumeIndex, key: u64) {
        let id = self.prod_id[&key];
        index.remove(id);
        let doomed: Vec<u64> = self
            .nodes
            .keys()
            .copied()
            .filter(|&k| self.is_ancestor(key, k))
            .collect();
        for k in doomed {
            self.nodes.remove(&k);
            self.prod_id.remove(&k);
        }
        self.ops_log.push(format!("remove key={key}"));
    }

    fn assert_sorts(index: &VolumeIndex, ctx: &dyn Fn() -> String) {
        for col in [
            SortColumn::Name,
            SortColumn::Path,
            SortColumn::LogicalSize,
            SortColumn::AllocSize,
            SortColumn::Modified,
            SortColumn::Created,
            SortColumn::Extension,
        ] {
            let mut cold: Vec<Id> = index.ids().collect();
            index.sort_ids(&mut cold, col);
            let cached_asc = index.sorted(col, SortOrder::Asc);
            assert_eq!(
                cached_asc.shared().as_slice(),
                cold.as_slice(),
                "sorted Asc {col:?} {}",
                ctx()
            );
            let cached_desc = index.sorted(col, SortOrder::Desc);
            assert_eq!(cached_desc.len(), cold.len());
            if !cold.is_empty() {
                assert_eq!(cached_desc.at(0), cold[cold.len() - 1]);
                assert_eq!(cached_desc.at(cold.len() - 1), cold[0]);
            }
        }
    }

    fn assert_hardlinks_and_rollups(
        &self,
        index: &VolumeIndex,
        link_groups: &HashMap<(u64, bool), Vec<(u64, Id)>>,
        expected_totals: &HashMap<u64, Totals>,
        expected_exts: &HashMap<Vec<u8>, Totals>,
        ctx: &dyn Fn() -> String,
    ) {
        for ((inode, _), members) in link_groups {
            let first = &self.nodes[&members[0].0];
            let expected_group_alloc = if first.flags.contains(F::IS_DATALESS) {
                0
            } else {
                first.raw_allocated
            };
            let actual_sum: u64 = members.iter().map(|&(_, id)| index.allocated(id)).sum();
            assert_eq!(
                actual_sum,
                expected_group_alloc,
                "hardlink group inode={inode} members={} {}",
                members.len(),
                ctx()
            );
            if members.len() > 1 {
                let owners = members
                    .iter()
                    .filter(|&&(_, id)| !index.flags(id).contains(F::IS_HARDLINK_DUP))
                    .count();
                assert_eq!(owners, 1, "hardlink owner count {}", ctx());
            }
        }
        for (&key, node) in &self.nodes {
            if node.flags.contains(F::IS_DIR) {
                let id = self.prod_id[&key];
                let expected = expected_totals.get(&key).copied().unwrap_or_default();
                assert_eq!(index.totals(id), expected, "dir totals key={key} {}", ctx());
                for allocated in [false, true] {
                    let size = |entry| {
                        if allocated {
                            index.allocated(entry)
                        } else {
                            index.logical(entry)
                        }
                    };
                    let minimum = index.child_bounds(id)[usize::from(allocated)] / 2 + 1;
                    if let Some(winner) = index.sole_large_child(id, allocated, minimum) {
                        let actual: Vec<_> = index
                            .children(id)
                            .filter(|&child| size(child) >= minimum)
                            .collect();
                        assert_eq!(actual, [winner], "pruning key={key} {}", ctx());
                    }
                }
            }
        }
        for (ext_id, stats) in index.extension_stats().iter().enumerate() {
            let key = index.extension(ext_id as u16).to_vec();
            let expected = expected_exts.get(&key).copied().unwrap_or_default();
            assert_eq!(*stats, expected, "ext stats {:?} {}", key, ctx());
        }
    }

    fn assert_consistent(&self, seed: u64, step: usize, index: &VolumeIndex) {
        let ctx = || {
            format!(
                "seed={seed} step={step} recent_ops={:?}",
                &self.ops_log[self.ops_log.len().saturating_sub(12)..]
            )
        };
        assert_eq!(index.count(), self.nodes.len(), "count {}", ctx());

        let mut link_groups: HashMap<(u64, bool), Vec<(u64, Id)>> = HashMap::new();
        let mut expected_totals: HashMap<u64, Totals> = HashMap::new();
        let mut expected_exts: HashMap<Vec<u8>, Totals> = HashMap::new();

        for (&key, node) in &self.nodes {
            let id = self.prod_id[&key];
            assert!(index.live(id), "node {key} not live {}", ctx());
            assert_eq!(index.name(id), node.name.as_slice(), "name {}", ctx());
            let mut got_path = Vec::new();
            index.write_path(id, false, &mut got_path);
            assert_eq!(got_path, self.full_path(key), "path {}", ctx());
            if let Some(p) = node.parent {
                assert_eq!(index.parent(id), self.prod_id[&p], "parent {}", ctx());
                assert_eq!(
                    index.child(self.prod_id[&p], &node.name),
                    Some(id),
                    "child lookup {}",
                    ctx()
                );
            } else {
                assert_eq!(index.parent(id), Id::NONE);
            }
            let meta = index.metadata(id);
            assert_eq!(meta.inode, node.inode, "inode {}", ctx());
            assert_eq!(meta.modified, node.modified, "modified {}", ctx());
            assert_eq!(meta.created, node.created, "created {}", ctx());
            assert_eq!(
                meta.flags.contains(F::IS_DIR),
                node.flags.contains(F::IS_DIR),
                "is_dir {}",
                ctx()
            );
            assert_eq!(
                meta.flags.contains(F::IS_DATALESS),
                node.flags.contains(F::IS_DATALESS),
                "dataless {}",
                ctx()
            );
            assert_eq!(
                meta.flags.contains(F::IS_SYMLINK),
                node.flags.contains(F::IS_SYMLINK),
                "symlink {}",
                ctx()
            );

            let is_dir = node.flags.contains(F::IS_DIR);
            if !is_dir {
                assert_eq!(meta.logical, node.logical, "logical {}", ctx());
                link_groups
                    .entry((node.inode, node.flags.contains(F::DATA_DEVICE)))
                    .or_default()
                    .push((key, id));
                let ext = fs_index::fold(&node.name);
                let ext_key = ext
                    .iter()
                    .rposition(|&b| b == b'.')
                    .filter(|&p| p > 0)
                    .map_or_else(Vec::new, |p| ext[p + 1..].to_vec());
                let es = expected_exts.entry(ext_key).or_default();
                es.files += 1;
                es.logical += meta.logical;
                es.allocated += meta.allocated;
            }

            let mut anc = node.parent;
            while let Some(p) = anc {
                let t = expected_totals.entry(p).or_default();
                if is_dir {
                    t.dirs += 1;
                } else {
                    t.files += 1;
                    t.logical += meta.logical;
                    t.allocated += meta.allocated;
                }
                anc = self.nodes[&p].parent;
            }
        }

        self.assert_hardlinks_and_rollups(
            index,
            &link_groups,
            &expected_totals,
            &expected_exts,
            &ctx,
        );
        Self::assert_sorts(index, &ctx);
    }
}

fn random_name(rng: &mut Rng, seq: u64, dir: bool) -> Vec<u8> {
    let prefixes = [
        "Report",
        "draft",
        "项目",
        "Café",
        "Cafe\u{0301}",
        ".hidden",
        "Visual Studio",
        "Mix_123",
    ];
    let exts = ["txt", "PDF", "rs", "json", "app", "log"];
    let p = prefixes[rng.usize(prefixes.len())];
    if dir {
        format!("{p}-{seq}").into_bytes()
    } else {
        let e = exts[rng.usize(exts.len())];
        format!("{p}-{seq}.{e}").into_bytes()
    }
}

fn random_insert(
    rng: &mut Rng,
    step: usize,
    next_inode: &mut u64,
    reference: &mut RefTree,
    index: &mut VolumeIndex,
) -> Result<()> {
    let dirs = reference.dirs();
    let parent = dirs[rng.usize(dirs.len())];
    let is_dir = rng.usize(5) == 0;
    let name = random_name(rng, step as u64, is_dir);
    if reference.child_by_name(parent, &name).is_some() {
        return Ok(());
    }
    let existing_files = reference.files();
    let make_hardlink = !is_dir && !existing_files.is_empty() && rng.usize(6) == 0;
    let meta = if make_hardlink {
        let peer_key = existing_files[rng.usize(existing_files.len())];
        let peer = &reference.nodes[&peer_key];
        Metadata {
            inode: peer.inode,
            logical: peer.logical,
            allocated: peer.raw_allocated,
            modified: peer.modified,
            created: peer.created,
            flags: (peer.flags - F::TRASHED) | F::MULTILINK,
        }
    } else {
        *next_inode += 1;
        let mut flags = if is_dir { F::IS_DIR } else { F::empty() };
        if !is_dir && rng.usize(9) == 0 {
            flags |= F::IS_DATALESS;
        }
        if !is_dir && rng.usize(11) == 0 {
            flags |= F::IS_SYMLINK;
        }
        if rng.usize(7) == 0 {
            flags |= F::DATA_DEVICE;
        }
        let logical = if is_dir { 0 } else { rng.next() % 1_000_000 };
        let allocated = if is_dir {
            0
        } else {
            logical.next_multiple_of(4096)
        };
        let created = if rng.usize(10) == 0 {
            fs_index::CREATED_UNKNOWN
        } else {
            1_690_000_000 + (rng.next() % 5_000_000).cast_signed()
        };
        Metadata {
            inode: *next_inode,
            logical,
            allocated,
            modified: 1_700_000_000 + (rng.next() % 10_000_000).cast_signed(),
            created,
            flags,
        }
    };
    reference.insert(index, parent, &name, meta)?;
    Ok(())
}

fn apply_random_step(
    rng: &mut Rng,
    step: usize,
    next_inode: &mut u64,
    reference: &mut RefTree,
    index: &mut VolumeIndex,
) -> Result<()> {
    match rng.usize(10) {
        0..=3 => random_insert(rng, step, next_inode, reference, index)?,
        4..=5 => {
            let entries = reference.non_root();
            if entries.is_empty() {
                return Ok(());
            }
            let key = entries[rng.usize(entries.len())];
            let old = reference.nodes[&key].clone();
            let is_dir = old.flags.contains(F::IS_DIR);
            let logical = if is_dir { 0 } else { rng.next() % 2_000_000 };
            let allocated = if is_dir {
                0
            } else {
                logical.next_multiple_of(4096)
            };
            let mut flags = old.flags;
            if !is_dir && rng.usize(6) == 0 {
                flags.toggle(F::IS_DATALESS);
            }
            reference.update(
                index,
                key,
                Metadata {
                    inode: old.inode,
                    logical,
                    allocated,
                    modified: old.modified + (rng.next() % 5000).cast_signed(),
                    created: old.created,
                    flags,
                },
            );
        }
        6..=7 => {
            let entries = reference.non_root();
            let dirs = reference.dirs();
            if entries.is_empty() {
                return Ok(());
            }
            let key = entries[rng.usize(entries.len())];
            let target_parent = dirs[rng.usize(dirs.len())];
            if reference.is_ancestor(key, target_parent) {
                return Ok(());
            }
            let is_dir = reference.nodes[&key].flags.contains(F::IS_DIR);
            let name = random_name(rng, 1000 + step as u64, is_dir);
            if reference.child_by_name(target_parent, &name).is_some() {
                return Ok(());
            }
            reference.move_entry(index, key, target_parent, &name)?;
        }
        _ => {
            let entries = reference.non_root();
            if entries.len() < 4 {
                return Ok(());
            }
            let key = entries[rng.usize(entries.len())];
            reference.remove(index, key);
        }
    }
    Ok(())
}

#[test]
fn seeded_differential_mutations_and_snapshot_match_reference_model() -> Result<()> {
    for seed in [11_u64, 42, 2026] {
        let mut rng = Rng(seed);
        let volume = Volume {
            id: VolumeId(1),
            mount: "/Volumes/Test".into(),
            uuid: format!("diff-{seed}"),
            name: "Test".into(),
        };
        let root_meta = Metadata {
            inode: 1,
            flags: F::IS_DIR,
            modified: 1_700_000_000,
            created: 1_700_000_000,
            ..Metadata::default()
        };
        let mut index = VolumeIndex::new(volume.clone(), root_meta)?;
        let mut reference = RefTree::new(b"/Volumes/Test", root_meta);
        let mut next_inode = 10u64;

        // Warm caches early so incremental merge_sort is exercised on every mutation.
        for col in [
            SortColumn::Name,
            SortColumn::Path,
            SortColumn::LogicalSize,
            SortColumn::AllocSize,
            SortColumn::Modified,
            SortColumn::Created,
            SortColumn::Extension,
        ] {
            let _ = index.sorted(col, SortOrder::Asc);
        }

        for step in 0..220usize {
            apply_random_step(&mut rng, step, &mut next_inode, &mut reference, &mut index)?;
            if step % 15 == 0 || step == 219 {
                reference.assert_consistent(seed, step, &index);
            }
        }

        // Snapshot save + reload must match the reference model identically.
        let tmp = tempfile::tempdir()?;
        let snap = tmp.path().join(format!("diff-{seed}.idx"));
        index.save(&snap)?;
        let loaded = VolumeIndex::load(volume, &snap)?;
        reference.assert_consistent(seed, 999, &loaded);
    }
    Ok(())
}
