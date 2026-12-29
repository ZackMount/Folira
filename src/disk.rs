use crate::map::{self, Block};
use egui::{Rect, Vec2};
use fs_index::{
    EntryId as Id, VolumeId, VolumeIndex as Index,
    sort::{SortColumn, SortOrder},
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TreeSort {
    Name,
    Logical,
    #[default]
    Allocated,
    Items,
    Files,
    Folders,
    Created,
    Modified,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExtSort {
    Name,
    #[default]
    Size,
    Files,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Metric {
    Logical,
    #[default]
    Allocated,
}
impl Metric {
    pub fn bytes(self, v: &Index, id: Id) -> u64 {
        match self {
            Self::Logical => v.logical(id),
            Self::Allocated => v.allocated(id),
        }
    }
    fn column(self) -> SortColumn {
        match self {
            Self::Logical => SortColumn::LogicalSize,
            Self::Allocated => SortColumn::AllocSize,
        }
    }
    pub fn upper(self, v: &Index, id: Id) -> u64 {
        v.child_bounds(id)[usize::from(self == Self::Allocated)]
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Object {
    pub id: Id,
    pub inode: u64,
    pub created: i64,
    pub data: bool,
}
impl Object {
    pub fn new(v: &Index, id: Id) -> Self {
        let m = v.metadata(id);
        Self {
            id,
            inode: m.inode,
            created: m.created,
            data: m.flags.contains(fs_index::EntryFlags::DATA_DEVICE),
        }
    }
    pub fn current(self, v: &Index) -> bool {
        (self.id.0 as usize) < v.slots() && v.live(self.id) && Self::new(v, self.id) == self
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub volume: VolumeId,
    pub instance: u64,
    pub root: Object,
    pub expanded: HashSet<Object>,
    pub reveal: Option<Object>,
    pub metric: Metric,
    pub tree_sort: TreeSort,
    pub tree_order: SortOrder,
    pub ext_sort: ExtSort,
    pub ext_order: SortOrder,
    pub size: Vec2,
}
impl Request {
    pub fn new(v: &Index) -> Self {
        Self {
            volume: v.volume.id,
            instance: v.revision().0,
            root: Object::new(v, Id::ROOT),
            expanded: HashSet::new(),
            reveal: None,
            metric: Metric::Allocated,
            tree_sort: TreeSort::Allocated,
            tree_order: SortOrder::Desc,
            ext_sort: ExtSort::Size,
            ext_order: SortOrder::Desc,
            size: Vec2::ZERO,
        }
    }
}
#[derive(Default)]
pub struct Ordering {
    lists: HashMap<(Id, Metric), Ranked>,
    instance: Option<u64>,
    prepared: Option<PreparedOrder>,
    used: std::collections::BTreeSet<(u64, u32, bool)>,
    clock: u64,
    cached_ids: usize,
    singleton: Option<Id>,
}
struct Ranked {
    touched: u64,
    revision: u64,
    minimum: u64,
    ids: Arc<Vec<Id>>,
}

#[derive(Clone)]
struct PreparedOrder {
    key: (Id, Metric),
    revision: u64,
    ids: Arc<Vec<Id>>,
}
impl Ordering {
    fn bind(&mut self, instance: u64) {
        if self.instance != Some(instance) {
            *self = Self {
                instance: Some(instance),
                ..Self::default()
            };
        }
    }

    fn prepared_root(&self, v: &Index, parent: Id, metric: Metric) -> Option<PreparedOrder> {
        let key = (parent, metric);
        let sorted = self.lists.get(&key)?;
        (self.instance == Some(v.revision().0)
            && sorted.minimum == 0
            && sorted.revision == v.directory_revision(parent))
        .then(|| PreparedOrder {
            key,
            revision: sorted.revision,
            ids: Arc::clone(&sorted.ids),
        })
    }

    pub fn children(&mut self, v: &Index, parent: Id, metric: Metric, minimum: u64) -> &[Id] {
        self.bind(v.revision().0);
        let revision = v.directory_revision(parent);
        let key = (parent, metric);
        if let Some(sorted) = &self.prepared
            && sorted.key == key
            && sorted.revision == revision
        {
            return &sorted.ids;
        }
        if let Some(id) = v.sole_large_child(parent, metric == Metric::Allocated, minimum) {
            self.singleton = Some(id);
            return self.singleton.as_slice();
        }
        let order_key = |clock, parent: Id, metric| (clock, parent.0, metric == Metric::Allocated);
        let mut list = self.lists.remove(&key).unwrap_or_else(|| Ranked {
            touched: 0,
            revision: u64::MAX,
            minimum: 0,
            ids: Arc::default(),
        });
        self.used.remove(&order_key(list.touched, parent, metric));
        self.cached_ids -= list.ids.capacity();
        if list.revision != revision || list.minimum > minimum {
            // A published order can still be in use by a zooming viewport.
            // Don't copy a potentially million-entry list just to clear it.
            if Arc::strong_count(&list.ids) > 1 {
                list.ids = Arc::default();
            }
            let ids = Arc::make_mut(&mut list.ids);
            ids.clear();
            ids.extend(
                v.children(parent)
                    .filter(|&id| metric.bytes(v, id) >= minimum),
            );
            v.sort_ids(ids, metric.column());
            ids.reverse();
            list.revision = revision;
            list.minimum = minimum;
        }
        while self.lists.len() >= 4096 || self.cached_ids + list.ids.capacity() > 500_000 {
            let Some((_, id, allocated)) = self.used.pop_first() else {
                break;
            };
            let evicted = self
                .lists
                .remove(&(
                    Id(id),
                    if allocated {
                        Metric::Allocated
                    } else {
                        Metric::Logical
                    },
                ))
                .expect("LRU entry");
            self.cached_ids -= evicted.ids.capacity();
        }
        self.clock += 1;
        list.touched = self.clock;
        self.cached_ids += list.ids.capacity();
        self.used.insert(order_key(list.touched, parent, metric));
        self.lists.insert(key, list);
        &self.lists[&key].ids
    }
}
#[derive(Default, Clone)]
pub struct Projection {
    pub tree: Arc<Vec<(Object, u32)>>,
    pub reveal_row: Option<usize>,
    root_order: Option<PreparedOrder>,
    pub extensions: Arc<Vec<u32>>,
    pub blocks: Arc<Vec<Block>>,
    block_objects: Arc<Vec<Object>>,
    pub revision: Option<(u64, u64)>,
    pub request: Option<Request>,
}
impl Projection {
    /// Keep the last geometry and ordering until the worker finishes the new
    /// projection. The tree and extension lists can already close their gaps.
    pub fn retire(
        published: &mut Arc<Self>,
        index: &Index,
        removed: &fs_query::volumes::Removed<'_>,
        rekeyed: &[Id],
    ) -> bool {
        if !published
            .request
            .as_ref()
            .is_some_and(|r| r.volume == index.volume.id && r.instance == index.revision().0)
        {
            return false;
        }
        let empty = |&e: &u32| index.extension_stats()[e as usize].files == 0;
        let rekeyed = fs_query::volumes::Removed::new(rekeyed);
        let first = if removed.is_empty() && rekeyed.is_empty() {
            None
        } else {
            published
                .tree
                .iter()
                .position(|(object, _)| removed.contains(object.id) || rekeyed.contains(object.id))
        };
        let drop_ext = published.extensions.iter().any(empty);
        if first.is_none() && !drop_ext {
            return false;
        }
        let next = Arc::make_mut(published);
        if let Some(start) = first {
            let tree = Arc::make_mut(&mut next.tree);
            let mut dest = start;
            for i in start..tree.len() {
                let (mut object, depth) = tree[i];
                if removed.contains(object.id) {
                    continue;
                }
                // Only the row takes the new stamp. Pending actions and selections
                // still have to match the object the user originally chose.
                if rekeyed.contains(object.id) {
                    object = Object::new(index, object.id);
                }
                tree[dest] = (object, depth);
                dest += 1;
            }
            tree.truncate(dest);
            next.reveal_row = next
                .request
                .as_ref()
                .and_then(|r| r.reveal)
                .and_then(|target| tree.iter().position(|row| row.0 == target));
        }
        if drop_ext {
            Arc::make_mut(&mut next.extensions).retain(|e| !empty(e));
        }
        true
    }

    pub fn prepare_detail_order(&self, order: &mut Ordering) {
        if let Some((instance, _)) = self.revision {
            order.bind(instance);
            order.prepared.clone_from(&self.root_order);
        }
    }

    pub fn matches(&self, index: &Index, d: &Request) -> bool {
        self.request.as_ref().is_some_and(|r| {
            r.volume == d.volume
                && r.instance == d.instance
                && r.root == d.root
                && r.metric == d.metric
        }) && index.revision().0 == d.instance
            && d.root.current(index)
    }
    pub fn identities_current(&self, index: &Index) -> bool {
        self.revision == Some(index.revision())
            || self
                .block_objects
                .iter()
                .all(|object| object.current(index))
    }
    pub fn visible_blocks(&self, index: &Index, size: Vec2) -> Arc<Vec<Block>> {
        let source = self.request.as_ref().expect("published projection").size;
        if self.blocks.is_empty() || source == size && self.identities_current(index) {
            return self.blocks.clone();
        }
        let scale = size / source;
        // Geometry and hit testing must use the same transformed, identity-checked slots.
        Arc::new(
            self.blocks
                .iter()
                .zip(self.block_objects.iter())
                .filter(|(_, object)| object.current(index))
                .map(|(block, _)| {
                    let mut b = *block;
                    b.rect = Rect::from_min_max(
                        (b.rect.min.to_vec2() * scale).to_pos2(),
                        (b.rect.max.to_vec2() * scale).to_pos2(),
                    );
                    b
                })
                .collect(),
        )
    }

    fn build_tree(&mut self, v: &Index, request: &Request, order: &mut Ordering, changed: bool) {
        let root = request.root.id;
        let metric = request.metric;
        let tree_sort_changed = self.request.as_ref().is_none_or(|r| {
            r.expanded != request.expanded
                || r.tree_sort != request.tree_sort
                || r.tree_order != request.tree_order
        });
        if changed || tree_sort_changed {
            let mut tree = vec![];
            self.reveal_row = None;
            let mut stack = vec![(root, 0)];
            while let Some((id, depth)) = stack.pop() {
                let object = Object::new(v, id);
                if request.reveal == Some(object) {
                    self.reveal_row = Some(tree.len());
                }
                tree.push((object, depth));
                if v.is_dir(id) && (id == root || request.expanded.contains(&object)) {
                    let default_size = matches!(
                        (request.tree_sort, metric, request.tree_order),
                        (TreeSort::Allocated, Metric::Allocated, SortOrder::Desc)
                            | (TreeSort::Logical, Metric::Logical, SortOrder::Desc)
                    );
                    if default_size {
                        stack.extend(
                            order
                                .children(v, id, metric, 0)
                                .iter()
                                .rev()
                                .map(|&child| (child, depth + 1)),
                        );
                    } else {
                        let mut kids: Vec<Id> = v.children(id).collect();
                        sort_tree_children(v, &mut kids, request.tree_sort, request.tree_order);
                        stack.extend(kids.into_iter().rev().map(|child| (child, depth + 1)));
                    }
                }
            }
            self.tree = Arc::new(tree);
        } else if self.request.as_ref().and_then(|r| r.reveal) != request.reveal {
            // Resolve once on the projection worker, even when the tree itself is reused.
            self.reveal_row = request
                .reveal
                .and_then(|object| self.tree.iter().position(|row| row.0 == object));
        }
    }

    pub fn build(&mut self, v: &Index, request: &Request, order: &mut Ordering) {
        let revision = v.revision();
        let root = request.root.id;
        let metric = request.metric;
        let changed = self.revision != Some(revision)
            || self
                .request
                .as_ref()
                .is_none_or(|r| r.root != request.root || r.metric != metric);
        self.build_tree(v, request, order, changed);
        let reveal = request.reveal.filter(|obj| {
            obj.id != root
                && obj.current(v)
                && v.parent(obj.id) == root
                && metric.bytes(v, obj.id) > 0
        });
        // With a name/date sort the tree does not already own the size order.
        // Prepare it here, before nested layouts can evict it from the worker cache.
        if reveal.is_some() && order.prepared_root(v, root, metric).is_none() {
            order.children(v, root, metric, 0);
        }
        self.root_order = order.prepared_root(v, root, metric);
        let needs_block = reveal.is_some_and(|target| {
            self.request.as_ref().and_then(|r| r.reveal) != reveal
                && !self
                    .blocks
                    .iter()
                    .any(|b| !b.aggregate && b.id == target.id)
        });
        if changed || needs_block || self.request.as_ref().is_none_or(|r| r.size != request.size) {
            self.blocks = map::layout_for(
                v,
                root,
                metric,
                Rect::from_min_size(egui::Pos2::ZERO, request.size),
                order,
                reveal.map(|object| object.id),
            )
            .into();
            self.block_objects =
                Arc::new(self.blocks.iter().map(|b| Object::new(v, b.id)).collect());
        }
        if self.revision != Some(revision)
            || self.request.as_ref().is_none_or(|r| {
                r.metric != metric
                    || r.ext_sort != request.ext_sort
                    || r.ext_order != request.ext_order
            })
        {
            let stats = v.extension_stats();
            let mut extensions: Vec<_> = stats
                .iter()
                .enumerate()
                .filter(|(_, s)| s.files > 0)
                .map(|(i, _)| i as u32)
                .collect();
            let order = crate::unified::Order::from(request);
            extensions.sort_unstable_by(|&a, &b| {
                order.compare(stats[a as usize].into(), stats[b as usize].into(), || {
                    v.extension(a).cmp(v.extension(b))
                })
            });
            self.extensions = Arc::new(extensions);
        }
        self.revision = Some(revision);
        self.request = Some(request.clone());
    }
}

fn sort_tree_children(v: &Index, kids: &mut [Id], col: TreeSort, order: SortOrder) {
    if matches!(col, TreeSort::Items | TreeSort::Files | TreeSort::Folders) {
        let mut keyed: Vec<_> = kids
            .iter()
            .map(|&id| {
                let counts = v.totals(id);
                let key = match col {
                    TreeSort::Items => counts.files + counts.dirs,
                    TreeSort::Files => counts.files,
                    TreeSort::Folders => counts.dirs,
                    _ => unreachable!(),
                };
                (id, key)
            })
            .collect();
        keyed.sort_unstable_by(|&(a, x), &(b, y)| {
            let rank = if order == SortOrder::Asc {
                x.cmp(&y)
            } else {
                y.cmp(&x)
            };
            rank.then_with(|| v.lower(a).cmp(v.lower(b)))
        });
        for (id, (sorted, _)) in kids.iter_mut().zip(keyed) {
            *id = sorted;
        }
        return;
    }
    kids.sort_unstable_by(|&a, &b| {
        let ord = match col {
            TreeSort::Name => v.lower(a).cmp(v.lower(b)),
            TreeSort::Logical => v.logical(a).cmp(&v.logical(b)),
            TreeSort::Allocated => v.allocated(a).cmp(&v.allocated(b)),
            TreeSort::Items | TreeSort::Files | TreeSort::Folders => unreachable!(),
            TreeSort::Created => v.created_raw(a).cmp(&v.created_raw(b)),
            TreeSort::Modified => v.modified(a).cmp(&v.modified(b)),
        };
        let ord = if order == SortOrder::Desc {
            ord.reverse()
        } else {
            ord
        };
        ord.then_with(|| v.lower(a).cmp(v.lower(b)))
    });
}

#[cfg(test)]
pub(crate) fn seed_wide_extensions(v: &mut Index) -> std::io::Result<Id> {
    use fs_index::Metadata;
    for i in 1..=u16::MAX {
        v.append_scanned(
            Id::ROOT,
            format!("cache.{i}").as_bytes(),
            Metadata::default(),
        )?;
    }
    let file = v.append_scanned(
        Id::ROOT,
        b"Kernel.SWIFT",
        Metadata {
            logical: 128,
            allocated: 4096,
            ..Metadata::default()
        },
    )?;
    v.finish_build();
    assert_eq!(v.ext(file), 65_536);
    Ok(file)
}

#[test]
fn extension_projection_and_report_agree_on_ties_in_both_directions() -> std::io::Result<()> {
    use crate::unified::{Amount, Order, ordered_extensions};
    use fs_index::{Metadata, Volume};
    let mut v = Index::new(
        Volume {
            id: VolumeId(7),
            mount: "/".into(),
            uuid: "ext".into(),
            name: "Test".into(),
        },
        Metadata::default(),
    )?;
    for (n, name) in ["c.zzz", "a.aaa", "b", "d.mid", "e.mid"].iter().enumerate() {
        v.insert(
            Id::ROOT,
            name.as_bytes(),
            Metadata {
                inode: n as u64 + 1,
                logical: 5,
                allocated: 4096,
                ..Metadata::default()
            },
        )?;
    }
    let mut request = Request::new(&v);
    let mut projection = Projection::default();
    let mut ordering = Ordering::default();
    for metric in [Metric::Allocated, Metric::Logical] {
        request.metric = metric;
        for sort in [ExtSort::Files, ExtSort::Size, ExtSort::Name] {
            request.ext_sort = sort;
            for direction in [SortOrder::Desc, SortOrder::Asc] {
                request.ext_order = direction;
                projection.build(&v, &request, &mut ordering);
                let merged = v
                    .extension_stats()
                    .iter()
                    .enumerate()
                    .map(|(id, t)| (v.extension(id as u32).to_vec(), Amount::from(*t)))
                    .collect();
                let rows = ordered_extensions(
                    merged,
                    Order {
                        metric,
                        sort,
                        direction,
                    },
                );
                let expected: Vec<_> = rows.iter().map(|r| r.value.as_slice()).collect();
                let visible: Vec<_> = projection
                    .extensions
                    .iter()
                    .map(|&id| v.extension(id))
                    .collect();
                assert_eq!(visible, expected, "{metric:?} {sort:?} {direction:?}");
            }
        }
    }
    Ok(())
}
