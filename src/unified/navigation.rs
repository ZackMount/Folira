use super::{
    Extension, Job, Jobs, Location, Origin, Outcome, ResultId, Root, Scope, SearchState,
    jobs::CHUNK, stats::disk_search,
};
use crate::{
    browser::chain,
    disk::{Object, Request},
    engine::Catalog,
};
use fs_index::{EntryId as Id, GlobalEntryId as Key};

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
        Ok(DiskTarget::for_current(c, key, current))
    }
}

impl DiskTarget {
    pub(crate) fn for_current(c: &Catalog, key: Key, current: Option<&Request>) -> Self {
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
        Self {
            key,
            ancestors,
            navigate: current != Some(&request),
            request,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub result: ResultId,
    pub row: Option<usize>,
    pub key: Key,
}
impl Jobs {
    /// The displayed volume projection can precede the statistics report. Capture
    /// the same volume policy and ordering without queuing a second report.
    pub(crate) fn volume_extension(
        &self,
        c: &Catalog,
        request: &Request,
        value: Vec<u8>,
    ) -> Outcome<SearchState> {
        self.capture(c, [request.volume], None)?;
        let index = c.volumes[&request.volume].index();
        let mut search = disk_search(Scope::Volumes(vec![Root::capture(index)]), request.metric);
        search.extension = Some(Extension {
            origin: Origin::Volume,
            value,
        });
        Ok(search)
    }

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
}
