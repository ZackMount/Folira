use super::{App, ExportKind, Page, Window};
use crate::{
    browser::{Model, Selection},
    commands::Panel,
    disk::Object,
    engine::{Catalog, Engine},
    unified::{
        Error, Job, Jobs, Location, Order, Origin, Outcome, Position, Receipt, ResultId, Snapshot,
        Source, Stats, Summary,
    },
};
use crossbeam_channel::TryRecvError;
use egui::Context;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(crate) struct Demand(u8);
impl Demand {
    const RESULTS: u8 = 1;
    const EXTENSIONS: u8 = 2;
    const SELECTION: u8 = 4;
    const LOCATE: u8 = 8;
    const DISK: u8 = 16;
    fn has(self, bits: u8) -> bool {
        self.0 & bits != 0
    }
    pub(in crate::app) fn new(
        model: &Model,
        window: &Window,
        shown: &impl Fn(Panel) -> bool,
        hidden: bool,
    ) -> Self {
        if hidden {
            return Self(0);
        }
        let exporting = window.open && window.page == Page::Export;
        let extensions =
            shown(Panel::Extensions) || exporting && window.kind == ExportKind::Extensions;
        let results = shown(Panel::Search)
            || extensions && model.insights.origin == Origin::Results
            || exporting && window.kind == ExportKind::Results;
        let mut mask = 0;
        for (flag, needed) in [
            (Self::RESULTS, results),
            (Self::EXTENSIONS, extensions),
            (
                Self::DISK,
                shown(Panel::Extensions) || shown(Panel::Tree) || shown(Panel::Map),
            ),
            (
                Self::SELECTION,
                shown(Panel::Inspector) && model.selected.len() > 1,
            ),
            (Self::LOCATE, model.insights.target.is_some()),
        ] {
            if needed {
                mask |= flag;
            }
        }
        Self(mask)
    }
    pub(in crate::app) fn disk(self) -> bool {
        self.has(Self::DISK)
    }
    pub(in crate::app) fn search(self) -> bool {
        self.has(Self::RESULTS | Self::LOCATE)
    }
}
struct Slot<K, T> {
    key: Option<K>,
    pending: Option<Job<T>>,
    shown: Option<(Snapshot, T)>,
}
impl<K, T> Default for Slot<K, T> {
    fn default() -> Self {
        Self {
            key: None,
            pending: None,
            shown: None,
        }
    }
}
impl<K: PartialEq, T> Slot<K, T> {
    fn get(&self) -> Option<&T> {
        self.shown.as_ref().map(|(_, value)| value)
    }

    fn sync(
        &mut self,
        key: Option<K>,
        jobs: &Jobs,
        selection: Option<&Selection>,
        start: impl FnOnce(&K) -> Outcome<Option<Job<T>>>,
    ) -> Outcome<()> {
        if self.key != key {
            *self = Self {
                key,
                ..Self::default()
            };
        }
        let Some(key) = &self.key else {
            return Ok(());
        };
        if let Some((stamp, _)) = &self.shown {
            match jobs.validate(stamp, selection) {
                Ok(()) => return Ok(()),
                Err(Error::Stale) => {
                    if !jobs.same_view(stamp)? {
                        self.shown = None;
                    }
                }
                Err(e) => return Err(e),
            }
        }
        // A completed report remains on screen while its replacement is in flight.
        // Waiting for a coalesced publication has no timer: the engine wakes us on publish.
        if self.pending.is_none() {
            self.pending = start(key)?;
        }
        if let Some(job) = &self.pending {
            let result = match job.finished.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => Err(Error::Worker),
                Err(TryRecvError::Empty) => return Ok(()),
            };
            let job = self.pending.take().expect("completed job");
            let value = result?;
            jobs.validate(&job.snapshot, selection)?;
            self.shown = Some((job.snapshot.clone(), value));
        }
        Ok(())
    }
}
#[derive(Default)]
pub(crate) struct Insights {
    pub origin: Origin,
    pub previous_extension: Option<crate::unified::Extension>,
    pub picked: Option<Vec<u8>>,
    pub frame_target: Option<(u64, Object)>,
    pub export: Option<Job<Receipt>>,
    pub target: Option<Location>,
    pub outside: Option<Location>,
    results: Slot<(u64, Order), Arc<Stats>>,
    disk: Slot<(Source, Order), Arc<Stats>>,
    selection: Slot<u64, Summary>,
    locate: Slot<(ResultId, Location), Position>,
    pub error: Option<Error>,
}
impl Insights {
    pub fn results(&self) -> Option<&Stats> {
        self.results.get().map(Arc::as_ref)
    }
    pub fn extensions(&self) -> Option<&Arc<Stats>> {
        if self.origin == Origin::Results {
            self.results.get()
        } else {
            self.disk.get()
        }
    }
    pub fn coverage(&self) -> Option<&Summary> {
        self.selection.get()
    }
    pub fn pick(&mut self, value: Option<Vec<u8>>) {
        self.picked = value;
    }
    /// Slot numbers are local to a volume and can be recycled after the last file disappears.
    pub fn picked_extension(&self, index: &fs_index::VolumeIndex) -> Option<u32> {
        index
            .extension_id(self.picked.as_deref()?)
            .filter(|&id| index.extension_stats()[id as usize].files != 0)
    }
    pub fn reconcile_pick(&mut self, index: &fs_index::VolumeIndex) {
        // A search result can include extensions that exist only on another volume.
        if self.origin != Origin::Results
            && self.picked.is_some()
            && self.picked_extension(index).is_none()
        {
            self.reset_pick();
        }
    }
    pub fn reset_pick(&mut self) {
        self.picked = None;
    }
    pub fn locate(&mut self, location: Location) {
        self.target = Some(location);
        self.outside = None;
        self.locate = Slot::default();
    }
}
pub(crate) fn disk_location(model: &Model, c: &Catalog) -> Option<Location> {
    let d = model.disk.as_ref()?;
    let v = c.index(d.volume)?;
    (v.revision().0 == d.instance && d.root.current(v)).then(|| Location::at(v, d.root.id))
}
impl App {
    pub(in crate::app) fn poll_search(&mut self, ctx: &Context, demand: Demand) {
        self.poll_export(ctx);
        if poll_insights(ctx, &self.files.engine, &mut self.files.model, demand) {
            self.nav.search = crate::app::navigation::SearchFocus::Results;
        }
    }
}

pub(super) fn poll_insights(
    ctx: &Context,
    engine: &Engine,
    model: &mut Model,
    demand: Demand,
) -> bool {
    let (id, folder, disk_pending) = {
        let Some(c) = crate::app::frame_read(ctx, &engine.catalog) else {
            return false;
        };
        let id = c.result_id().filter(|r| r.ticket == model.ticket);
        let folder = (demand.has(Demand::EXTENSIONS) && model.insights.origin == Origin::Folder)
            .then(|| disk_location(model, &c))
            .flatten();
        let disk_pending = model.disk.as_ref().is_some_and(|d| {
            c.index(d.volume)
                .is_some_and(|v| c.disk.matches(v, d) && c.disk.revision != Some(v.revision()))
        });
        (id, folder, disk_pending)
    };
    let api = &engine.jobs;
    let d = model.disk.as_ref();
    let data = &mut model.insights;
    let order = d.map_or_else(Order::default, |d| Order {
        metric: d.metric,
        sort: d.ext_sort,
        direction: d.ext_order,
    });
    let result_key = demand.has(Demand::RESULTS).then_some((model.ticket, order));
    let disk_key = d
        .filter(|_| demand.has(Demand::EXTENSIONS))
        .and_then(|disk| match data.origin {
            Origin::Volume => Some(Source::Volume(disk.volume)),
            Origin::Folder => folder.map(Source::Folder),
            Origin::Results => None,
        })
        .map(|source| (source, order));
    let locate = id
        .zip(data.target.clone())
        .filter(|_| demand.has(Demand::LOCATE));
    let selected = &model.selected;
    data.error = None;
    let position = data
        .locate
        .sync(locate, api, None, |(id, l)| api.locate(*id, l).map(Some));
    if matches!(position, Err(Error::Unavailable(_))) {
        data.target = None;
    }
    let queries = [
        position,
        data.results.sync(result_key, api, None, |(_, order)| {
            id.map(|id| api.stats(Source::Results(id), *order))
                .transpose()
        }),
        data.disk.sync(disk_key, api, None, |(src, order)| {
            (!disk_pending || !demand.disk())
                .then(|| api.stats(src.clone(), *order))
                .transpose()
        }),
        data.selection.sync(
            demand.has(Demand::SELECTION).then(|| selected.revision()),
            api,
            Some(selected),
            |_| api.selection(selected).map(Some),
        ),
    ];
    for result in queries {
        match result {
            Ok(()) | Err(Error::Hidden) => (),
            Err(Error::Busy | Error::Stale | Error::Cancelled) => {
                ctx.request_repaint_after(crate::engine::BACKGROUND_REPAINT);
            }
            Err(e) => data.error = Some(e),
        }
    }
    let Some(c) = crate::app::frame_read(ctx, &engine.catalog) else {
        return false;
    };
    apply_position(ctx, model, api, &c)
}

fn apply_position(ctx: &Context, model: &mut Model, jobs: &Jobs, c: &Catalog) -> bool {
    let data = &mut model.insights;
    let Some((stamp, found)) = data.locate.shown.take() else {
        return false;
    };
    if jobs.check(c, &stamp).is_err() {
        ctx.request_repaint_after(crate::engine::BACKGROUND_REPAINT);
        return false;
    }
    let target = data.target.take();
    ctx.request_repaint();
    if let Some(row) = found.row {
        model
            .selected
            .select(c, found.key, Some(row), egui::Modifiers::NONE);
        model.selected.scroll_search = Some(row);
        model.auto_select_pending = false;
        true
    } else {
        data.outside = target;
        false
    }
}
