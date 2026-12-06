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
}
struct Ranked {
    revision: u64,
    minimum: u64,
    ids: Vec<Id>,
}
impl Ordering {
    pub fn children(&mut self, v: &Index, parent: Id, metric: Metric, minimum: u64) -> &[Id] {
        let revision = v.directory_revision(parent);
        let list = self
            .lists
            .entry((parent, metric))
            .or_insert_with(|| Ranked {
                revision: u64::MAX,
                minimum: 0,
                ids: vec![],
            });
        // A list prepared at a lower threshold is already ordered for every
        // smaller viewport. A tree expansion requests the entire list with zero.
        if list.revision != revision || list.minimum > minimum {
            list.ids.clear();
            list.ids.extend(
                v.children(parent)
                    .filter(|&id| metric.bytes(v, id) >= minimum),
            );
            v.sort_ids(&mut list.ids, metric.column());
            list.ids.reverse();
            list.revision = revision;
            list.minimum = minimum;
        }
        &list.ids
    }
}
#[derive(Default, Clone)]
pub struct Projection {
    pub tree: Arc<Vec<(Object, u32)>>,
    pub extensions: Arc<Vec<u16>>,
    pub blocks: Arc<Vec<Block>>,
    block_objects: Arc<Vec<Object>>,
    pub revision: Option<(u64, u64)>,
    pub request: Option<Request>,
}
impl Projection {
    pub fn matches(&self, index: &Index, d: &Request) -> bool {
        self.request.as_ref().is_some_and(|r| {
            r.volume == d.volume
                && r.instance == d.instance
                && r.root == d.root
                && r.metric == d.metric
        }) && index.revision().0 == d.instance
            && d.root.current(index)
    }
    pub fn visible_blocks(&self, index: &Index, size: Vec2) -> Arc<Vec<Block>> {
        let source = self.request.as_ref().expect("published projection").size;
        if self.blocks.is_empty() || self.revision == Some(index.revision()) && source == size {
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

    pub fn build(&mut self, v: &Index, request: &Request, order: &mut Ordering) {
        let revision = v.revision();
        let root = request.root.id;
        let metric = request.metric;
        let changed = self.revision != Some(revision)
            || self
                .request
                .as_ref()
                .is_none_or(|r| r.root != request.root || r.metric != metric);
        let tree_sort_changed = self.request.as_ref().is_none_or(|r| {
            r.expanded != request.expanded
                || r.tree_sort != request.tree_sort
                || r.tree_order != request.tree_order
        });
        if changed || tree_sort_changed {
            let mut tree = vec![];
            let mut stack = vec![(root, 0)];
            while let Some((id, depth)) = stack.pop() {
                tree.push((Object::new(v, id), depth));
                if v.is_dir(id) && (id == root || request.expanded.contains(&Object::new(v, id))) {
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
        }
        if changed || self.request.as_ref().is_none_or(|r| r.size != request.size) {
            self.blocks = map::layout(
                v,
                root,
                metric,
                Rect::from_min_size(egui::Pos2::ZERO, request.size),
                order,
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
                .map(|(i, _)| i as u16)
                .collect();
            extensions.sort_unstable_by(|&a, &b| {
                let ta = stats[a as usize];
                let tb = stats[b as usize];
                let ord = match request.ext_sort {
                    ExtSort::Name => v.extension(a).cmp(v.extension(b)),
                    ExtSort::Files => ta.files.cmp(&tb.files),
                    ExtSort::Size => {
                        let sa = if metric == Metric::Allocated {
                            ta.allocated
                        } else {
                            ta.logical
                        };
                        let sb = if metric == Metric::Allocated {
                            tb.allocated
                        } else {
                            tb.logical
                        };
                        sa.cmp(&sb)
                    }
                };
                if request.ext_order == SortOrder::Desc {
                    ord.reverse()
                } else {
                    ord
                }
            });
            self.extensions = Arc::new(extensions);
        }
        self.revision = Some(revision);
        self.request = Some(request.clone());
    }
}

fn sort_tree_children(v: &Index, kids: &mut [Id], col: TreeSort, order: SortOrder) {
    kids.sort_unstable_by(|&a, &b| {
        let ord = match col {
            TreeSort::Name => v.lower(a).cmp(v.lower(b)),
            TreeSort::Logical => v.logical(a).cmp(&v.logical(b)),
            TreeSort::Allocated => v.allocated(a).cmp(&v.allocated(b)),
            TreeSort::Items => {
                let ta = v.totals(a);
                let tb = v.totals(b);
                (ta.files + ta.dirs).cmp(&(tb.files + tb.dirs))
            }
            TreeSort::Files => v.totals(a).files.cmp(&v.totals(b).files),
            TreeSort::Folders => v.totals(a).dirs.cmp(&v.totals(b).dirs),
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
