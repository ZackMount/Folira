use super::{Error, Job, Jobs, Location, Outcome, ResultId, Snapshot, jobs::CHUNK};
use crate::{
    browser::chain,
    disk::{Metric, Object, Request},
    engine::Catalog,
    map::LodBlock,
};
use fs_index::{EntryId as Id, GlobalEntryId as Key, VolumeIndex as Index};
use std::collections::HashMap;

pub struct DiskTarget {
    pub key: Key,
    pub ancestors: Vec<Id>,
    pub request: Request,
    pub navigate: bool,
}
impl Location {
    /// # Errors
    /// Returns the identity or coverage failure if the target is no longer accessible.
    pub fn disk_target(&self, c: &Catalog, current: Option<&Request>) -> Outcome<DiskTarget> {
        let key = self.resolve(c)?;
        let v = c.volumes[&key.volume].index();
        let mut ancestors = chain(v, key.entry);
        ancestors.pop();
        let mut request = current
            .filter(|r| r.volume == key.volume && r.instance == v.revision().0 && r.root.current(v))
            .cloned()
            .unwrap_or_else(|| {
                let mut r = Request::new(v);
                if let Some(old) = current {
                    r.metric = old.metric;
                    r.size = old.size;
                }
                r
            });
        if request.root.id != key.entry && !ancestors.contains(&request.root.id) {
            request.root = Object::new(v, Id::ROOT);
            request.expanded.clear();
        }
        let start = ancestors
            .iter()
            .position(|&id| id == request.root.id)
            .map_or(ancestors.len(), |i| i + 1);
        request
            .expanded
            .extend(ancestors[start..].iter().map(|&id| Object::new(v, id)));
        Ok(DiskTarget {
            key,
            ancestors,
            navigate: current != Some(&request),
            request,
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub result: ResultId,
    pub row: Option<usize>,
    pub key: Key,
}
impl Jobs {
    /// # Errors
    /// Rejects an unavailable target, stale result or suspended worker.
    pub fn locate(&self, result: ResultId, target: &Location) -> Outcome<Job<Position>> {
        let c = self.catalog()?;
        let key = target.resolve(&c)?;
        let snapshot = self.capture(
            &c,
            c.resolution
                .bindings
                .iter()
                .map(|b| b.volume)
                .chain([key.volume]),
            Some(result),
        )?;
        let n = c.rows.len();
        self.start(snapshot, n, move |w| {
            let mut row = None;
            for start in (0..n).step_by(CHUNK) {
                let c = w.read()?;
                let end = (start + CHUNK).min(n);
                row = c.page(start..end).position(|k| k == key).map(|i| i + start);
                w.advance(end - start);
                if row.is_some() {
                    break;
                }
            }
            w.complete(Position { result, row, key })
        })
    }

    /// # Errors
    /// Requires a current disk root and completed query. Only this volume contributes hits.
    pub fn highlights(&self, result: ResultId, disk: &Request) -> Outcome<Job<Highlights>> {
        let c = self.catalog()?;
        let volume = disk.volume;
        let snapshot = self.capture(
            &c,
            c.resolution
                .bindings
                .iter()
                .map(|b| b.volume)
                .chain([volume]),
            Some(result),
        )?;
        let v = c.volumes[&volume].index();
        if v.revision().0 != disk.instance || !disk.root.current(v) || !v.is_dir(disk.root.id) {
            return Err(Error::Stale);
        }
        let (root, metric) = (disk.root.id, disk.metric);
        let key = Key {
            volume,
            entry: root,
        };
        let slots = v.slots();
        let ids = c.rows.source(volume);
        let n = ids.as_ref().map_or(0, |s| s.len());
        self.start(snapshot, n, move |w| {
            let mut hits = Highlights {
                snapshot: w.snapshot.clone(),
                root: key,
                metric,
                direct: Bits::new(slots),
                below: Bits::new(slots),
                weight: HashMap::new(),
            };
            if let Some(ids) = ids {
                for chunk in ids.chunks(CHUNK) {
                    let c = w.read()?;
                    let v = c.volumes[&volume].index();
                    for &id in chunk {
                        if root == Id::ROOT || inside(v, id, root) {
                            hits.direct.set(id);
                        }
                    }
                    w.advance(chunk.len());
                }
                for chunk in ids.chunks(CHUNK) {
                    let c = w.read()?;
                    let v = c.volumes[&volume].index();
                    for &id in chunk {
                        if id != root && hits.direct.get(id) {
                            hits.mark(v, id);
                        }
                    }
                }
            }
            w.complete(hits)
        })
    }
}

fn inside(v: &Index, mut id: Id, root: Id) -> bool {
    while id != Id::NONE && id != root {
        id = v.parent(id);
    }
    id == root
}
struct Bits(Vec<u64>);
impl Bits {
    fn new(slots: usize) -> Self {
        Self(vec![0; slots.div_ceil(64)])
    }
    fn get(&self, id: Id) -> bool {
        self.0[id.0 as usize / 64] & (1 << (id.0 % 64)) != 0
    }
    fn set(&mut self, id: Id) {
        self.0[id.0 as usize / 64] |= 1 << (id.0 % 64);
    }
}
pub struct Highlights {
    pub snapshot: Snapshot,
    pub root: Key,
    pub metric: Metric,
    direct: Bits,
    below: Bits,
    weight: HashMap<Id, u64>,
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub direct: bool,
    pub descendants: bool,
    pub covered_bytes: u64,
    pub partial: bool,
}
impl Highlights {
    fn mark(&mut self, v: &Index, id: Id) {
        let bytes = self.metric.bytes(v, id);
        let mut parent = v.parent(id);
        loop {
            self.below.set(parent);
            *self.weight.entry(parent).or_default() += bytes;
            // A matching ancestor propagates its entire rollup in its own turn.
            if parent == self.root.entry || self.direct.get(parent) {
                break;
            }
            parent = v.parent(parent);
        }
    }
    fn covered(&self, v: &Index, id: Id) -> u64 {
        if self.direct.get(id) {
            self.metric.bytes(v, id)
        } else {
            self.weight.get(&id).copied().unwrap_or(0)
        }
    }
    /// Pass the complete current layout, including expanded parents. Output follows block order.
    /// # Errors
    /// Returns Stale for a different revision, root, result, metric or inconsistent layout.
    pub fn project(&self, c: &Catalog, disk: &Request, blocks: &[LodBlock]) -> Outcome<Vec<Hit>> {
        if c.result_id() != self.snapshot.result
            || disk.volume != self.root.volume
            || disk.root.id != self.root.entry
            || disk.metric != self.metric
        {
            return Err(Error::Stale);
        }
        let v = c.index(disk.volume).ok_or(Error::Stale)?;
        if disk.instance != v.revision().0
            || !self
                .snapshot
                .revisions
                .iter()
                .any(|r| r.volume == disk.volume && r.index == v.revision())
        {
            return Err(Error::Stale);
        }
        // Each successive LOD aggregate excludes its base siblings and every earlier
        // expansion of this parent. The group records where a child was first emitted.
        let mut explicit = HashMap::<Id, [u64; crate::map::lod::MAX_AGG_NEST as usize + 2]>::new();
        for tile in blocks {
            let b = tile.block;
            if b.aggregate || b.id == self.root.entry {
                continue;
            }
            let level = stage(tile);
            explicit.entry(v.parent(b.id)).or_default()[level] += self.covered(v, b.id);
        }
        blocks
            .iter()
            .map(|tile| {
                let b = tile.block;
                let direct = !b.aggregate && self.direct.get(b.id);
                let covered_bytes = if b.aggregate {
                    let shown = explicit
                        .get(&b.id)
                        .map_or(0, |levels| levels[..=stage(tile)].iter().sum());
                    self.weight
                        .get(&b.id)
                        .copied()
                        .unwrap_or(0)
                        .checked_sub(shown)
                        .ok_or(Error::Stale)?
                } else {
                    self.covered(v, b.id)
                };
                if covered_bytes > b.weight {
                    return Err(Error::Stale);
                }
                Ok(Hit {
                    direct,
                    descendants: if b.aggregate {
                        covered_bytes > 0
                    } else {
                        self.below.get(b.id)
                    },
                    covered_bytes,
                    partial: covered_bytes > 0 && covered_bytes < b.weight,
                })
            })
            .collect()
    }
}
fn stage(tile: &LodBlock) -> usize {
    match tile.lod_group {
        Some((_, true, nest)) => usize::from(nest) + 1,
        _ => 0,
    }
}
