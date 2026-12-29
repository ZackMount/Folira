use super::{
    Depth, Error, Extension, Job, Jobs, Location, Origin, Outcome, ResultId, Root, Scope,
    SearchState, Snapshot,
    jobs::{Rows, Work},
};
use crate::{
    browser::Selection,
    disk::{ExtSort, Metric},
};
use fs_index::{
    EntryId as Id, VolumeId, VolumeIndex as Index,
    sort::{SortColumn, SortOrder},
};
use fs_query::SearchSort;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

pub(super) type Cache = Arc<Mutex<Option<Arc<Stats>>>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Volume(VolumeId),
    Folder(Location),
    Results(ResultId),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub metric: Metric,
    pub sort: ExtSort,
    pub direction: SortOrder,
}
impl From<&crate::disk::Request> for Order {
    fn from(request: &crate::disk::Request) -> Self {
        Self {
            metric: request.metric,
            sort: request.ext_sort,
            direction: request.ext_order,
        }
    }
}
impl Order {
    // The volume projection can replace the report between two frames. Both
    // must break numeric ties by the same name, including in descending order.
    pub(crate) fn compare(
        self,
        a: Amount,
        b: Amount,
        names: impl FnOnce() -> std::cmp::Ordering,
    ) -> std::cmp::Ordering {
        let directed = |by: std::cmp::Ordering| match self.direction {
            SortOrder::Asc => by,
            SortOrder::Desc => by.reverse(),
        };
        let by = match self.sort {
            ExtSort::Name => return directed(names()),
            ExtSort::Size => a.bytes(self.metric).cmp(&b.bytes(self.metric)),
            ExtSort::Files => a.files.cmp(&b.files),
        };
        directed(by).then_with(names)
    }
}
impl Default for Order {
    fn default() -> Self {
        Self {
            metric: Metric::Allocated,
            sort: ExtSort::Size,
            direction: SortOrder::Desc,
        }
    }
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Amount {
    pub files: u64,
    pub logical: u64,
    pub allocated: u64,
}
impl From<fs_index::Totals> for Amount {
    fn from(total: fs_index::Totals) -> Self {
        Self {
            files: total.files.into(),
            logical: total.logical,
            allocated: total.allocated,
        }
    }
}
impl Amount {
    #[must_use]
    pub fn bytes(self, metric: Metric) -> u64 {
        match metric {
            Metric::Logical => self.logical,
            Metric::Allocated => self.allocated,
        }
    }
    pub(crate) fn add(&mut self, amount: Self) {
        self.files += amount.files;
        self.logical += amount.logical;
        self.allocated += amount.allocated;
    }
    pub(crate) fn at(v: &Index, id: Id) -> Self {
        Self {
            files: if v.is_dir(id) {
                u64::from(v.totals(id).files)
            } else {
                1
            },
            logical: v.logical(id),
            allocated: v.allocated(id),
        }
    }
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub direct: Amount,
    pub directories: u64,
    pub covered: Amount,
}
impl Summary {
    #[must_use]
    pub fn entries(self) -> u64 {
        self.direct.files + self.directories
    }
}
#[derive(Debug)]
pub struct ExtensionRow {
    pub value: Vec<u8>,
    pub amount: Amount,
}
impl ExtensionRow {
    #[must_use]
    pub fn label(&self, no_extension: &str) -> String {
        if self.value.is_empty() {
            no_extension.into()
        } else {
            format!(".{}", String::from_utf8_lossy(&self.value))
        }
    }
}

#[derive(Debug)]
pub struct Stats {
    pub snapshot: Snapshot,
    pub source: Source,
    pub order: Order,
    pub summary: Summary,
    pub rows: Vec<ExtensionRow>,
    pub base: SearchState,
}
impl Stats {
    /// # Errors
    /// Rejects an index outside this published extension list.
    pub fn find(&self, row: usize) -> Outcome<SearchState> {
        let value = self.rows.get(row).ok_or(Error::Invalid)?.value.clone();
        let mut state = self.base.clone();
        let origin = match self.source {
            Source::Volume(_) => Origin::Volume,
            Source::Folder(_) => Origin::Folder,
            Source::Results(_) => Origin::Results,
        };
        state.extension = Some(Extension { origin, value });
        Ok(state)
    }
}
impl Jobs {
    /// # Errors
    /// Requires an available folder/volume or a current published result and a free worker.
    pub fn stats(&self, source: Source, order: Order) -> Outcome<Job<Arc<Stats>>> {
        let c = self.catalog()?;
        let (snapshot, rows, base, total) = match &source {
            Source::Results(id) => {
                let stamp = self.results(&c, *id)?;
                (
                    stamp,
                    Some(Rows::Results),
                    c.published.state.clone(),
                    c.rows.len(),
                )
            }
            Source::Folder(folder) => {
                let (stamp, rows) = self.folder(&c, folder, Depth::Recursive)?;
                let n = rows.len(&c);
                let Rows::Folder(root, depth) = rows else {
                    unreachable!()
                };
                let location = Location::at(c.volumes[&root.volume].index(), root.entry);
                (
                    stamp,
                    Some(rows),
                    disk_search(Scope::Folder(location, depth), order.metric),
                    n,
                )
            }
            Source::Volume(id) => {
                let stamp = self.capture(&c, [*id], None)?;
                let v = c.volumes[id].index();
                (
                    stamp,
                    None,
                    disk_search(Scope::Volumes(vec![Root::capture(v)]), order.metric),
                    v.count(),
                )
            }
        };
        drop(c);
        let cache = self.cache.clone();
        self.start(snapshot, total, move |w| {
            let hit = cache
                .lock()
                .map_err(|_| Error::Worker)?
                .as_ref()
                .filter(|s| s.snapshot == w.snapshot && s.order == order && s.source == source)
                .cloned();
            if let Some(stats) = hit {
                w.advance(total);
                return w.complete(stats);
            }
            let (summary, extensions) = if let Some(rows) = rows {
                aggregate(w, &rows)?
            } else {
                let c = w.read()?;
                let v = c.volumes[&w.snapshot.revisions[0].volume].index();
                let local = VolumeTotals::whole(v);
                let direct = Amount::at(v, Id::ROOT);
                w.advance(total);
                (
                    Summary {
                        direct,
                        directories: u64::from(v.totals(Id::ROOT).dirs) + 1,
                        covered: direct,
                    },
                    BTreeMap::from([(v.volume.id, local)]),
                )
            };
            let rows = merge_extensions(w, extensions, order)?;
            let stats = Arc::new(Stats {
                snapshot: w.snapshot.clone(),
                order,
                source,
                summary,
                rows,
                base,
            });
            let stats = w.complete(stats)?;
            let mut slot = cache.lock().map_err(|_| Error::Worker)?;
            *slot = Some(stats.clone());
            Ok(stats)
        })
    }

    /// # Errors
    /// Rejects obsolete manual selections and requests made while suspended or busy.
    pub fn selection(&self, selection: &Selection) -> Outcome<Job<Summary>> {
        let c = self.catalog()?;
        let (snapshot, rows) = self.selected(&c, selection)?;
        self.start(snapshot, selection.len(), move |w| {
            w.complete(aggregate(w, &rows)?.0)
        })
    }
}

pub(super) fn disk_search(scope: Scope, metric: Metric) -> SearchState {
    let col = if metric == Metric::Allocated {
        SortColumn::AllocSize
    } else {
        SortColumn::LogicalSize
    };
    SearchState {
        scope,
        sort: SearchSort::Column(col, SortOrder::Desc),
        ..SearchState::default()
    }
}

pub(crate) struct VolumeTotals {
    groups: Vec<Amount>,
    dirs: Vec<u64>,
}
impl VolumeTotals {
    pub(crate) fn whole(v: &Index) -> Self {
        let groups = v
            .extension_stats()
            .iter()
            .copied()
            .map(Amount::from)
            .collect();
        Self {
            groups,
            dirs: Vec::new(),
        }
    }
    pub(crate) fn new(v: &Index) -> Self {
        Self {
            groups: vec![Amount::default(); v.extension_stats().len()],
            dirs: Vec::new(),
        }
    }

    pub(crate) fn observe(
        &mut self,
        v: &Index,
        id: Id,
        summary: &mut Summary,
        track_folders: bool,
    ) {
        if v.is_dir(id) {
            summary.directories += 1;
            if track_folders {
                if self.dirs.is_empty() {
                    self.dirs.resize(v.slots().div_ceil(64), 0);
                }
                self.dirs[id.0 as usize / 64] |= 1 << (id.0 % 64);
            }
        } else {
            let amount = Amount::at(v, id);
            summary.direct.add(amount);
            self.groups[v.ext(id) as usize].add(amount);
        }
    }
    pub(crate) fn cover(&self, v: &Index, id: Id, summary: &mut Summary) {
        let dirs = &self.dirs;
        let mut parent = v.parent(id);
        while !dirs.is_empty()
            && parent != Id::NONE
            && dirs[parent.0 as usize / 64] & (1 << (parent.0 % 64)) == 0
        {
            parent = v.parent(parent);
        }
        if dirs.is_empty() || parent == Id::NONE {
            summary.covered.add(Amount::at(v, id));
        }
    }
}
fn aggregate(w: &Work, rows: &Rows) -> Outcome<(Summary, BTreeMap<VolumeId, VolumeTotals>)> {
    let mut summary = Summary::default();
    let mut local = BTreeMap::new();
    let folder = matches!(rows, Rows::Folder(..));
    let all_paths = |volume| matches!(rows,Rows::Selected(s) if s.all_paths(volume));
    rows.walk(
        w,
        |c, keys| {
            for &key in keys {
                let v = c.volumes[&key.volume].index();
                let id = key.entry;
                let bins = local
                    .entry(key.volume)
                    .or_insert_with(|| VolumeTotals::new(v));
                bins.observe(v, id, &mut summary, !folder && !all_paths(key.volume));
            }
            Ok(())
        },
        |()| Ok(()),
    )?;
    if folder
        || summary.directories == 0
        || w.snapshot.revisions.iter().all(|r| all_paths(r.volume))
    {
        summary.covered = summary.direct;
    } else {
        // A matched directory contributes its rollup exactly once, regardless of row order.
        rows.walk_untracked(w, |c, keys| {
            for &key in keys {
                let v = c.volumes[&key.volume].index();
                if all_paths(key.volume) && v.is_dir(key.entry) {
                    continue;
                }
                local[&key.volume].cover(v, key.entry, &mut summary);
            }
            Ok(())
        })?;
    }
    Ok((summary, local))
}

fn merge_extensions(
    w: &Work,
    extensions: BTreeMap<VolumeId, VolumeTotals>,
    order: Order,
) -> Outcome<Vec<ExtensionRow>> {
    let mut merged = BTreeMap::<Vec<u8>, Amount>::new();
    {
        let c = w.read()?;
        merge_volumes(&c, extensions, &mut merged);
    }
    Ok(ordered_extensions(merged, order))
}

pub(crate) fn merge_volumes(
    c: &crate::engine::Catalog,
    extensions: BTreeMap<VolumeId, VolumeTotals>,
    merged: &mut BTreeMap<Vec<u8>, Amount>,
) {
    for (volume, local) in extensions {
        let v = c.volumes[&volume].index();
        for (i, amount) in local
            .groups
            .into_iter()
            .enumerate()
            .filter(|(_, a)| a.files > 0)
        {
            merged
                .entry(v.extension(i as u32).to_vec())
                .or_default()
                .add(amount);
        }
    }
}

pub(crate) fn ordered_extensions(
    merged: BTreeMap<Vec<u8>, Amount>,
    order: Order,
) -> Vec<ExtensionRow> {
    let mut rows: Vec<_> = merged
        .into_iter()
        .map(|(value, amount)| ExtensionRow { value, amount })
        .collect();
    rows.sort_unstable_by(|a, b| order.compare(a.amount, b.amount, || a.value.cmp(&b.value)));
    rows
}
