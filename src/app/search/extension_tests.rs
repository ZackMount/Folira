use super::{Error, Metric, Origin, SearchState, Unavailable, volume_extension_search};
use crate::{
    browser::Model,
    disk::{Ordering, Projection, Request},
    engine::{Catalog, Loaded},
    panels::extensions::distribution,
    unified::{Extension, Jobs, Order, Outcome, Source},
};
use fs_index::{EntryId, Metadata, VolumeId};
use fs_macos::{
    apfs,
    coordinator::{IndexCoordinator, State},
    scanner::ScanProgress,
};
use std::{
    sync::{Arc, RwLock, atomic::AtomicBool},
    time::Duration,
};

const VOL: VolumeId = VolumeId(5);

struct Fixture {
    jobs: Jobs,
    catalog: Arc<RwLock<Catalog>>,
    model: Model,
    _home: tempfile::TempDir,
}

impl Fixture {
    fn new(metric: Metric, wide: bool) -> anyhow::Result<Self> {
        let home = tempfile::tempdir()?;
        let root = home.path().canonicalize()?;
        let registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
        let mut coordinator =
            IndexCoordinator::rescan_volume(apfs::volume(VOL, &root)?, &ScanProgress::default())?;
        drop(coordinator.detach_watch());
        drop(registration);
        let v = &mut coordinator.index;
        if wide {
            crate::disk::seed_wide_extensions(v)?;
        } else {
            v.insert(EntryId::ROOT, b"main.swift", Metadata::default())?;
            v.insert(EntryId::ROOT, b"README", Metadata::default())?;
        }
        let mut request = Request::new(v);
        request.metric = metric;
        let mut disk = Projection::default();
        disk.build(v, &request, &mut Ordering::default());
        let mut model = Model {
            disk: Some(request),
            ..Model::default()
        };
        model.filter.enabled.insert(VOL);
        let mut c = Catalog {
            disk: Arc::new(disk),
            ..Catalog::default()
        };
        c.volumes
            .insert(VOL, Loaded::for_test(coordinator, root.join("cache")));
        let catalog = Arc::new(RwLock::new(c));
        let jobs = Jobs::new(
            catalog.clone(),
            Arc::new(AtomicBool::new(true)),
            Arc::default(),
            Arc::new(|| {}),
        );
        Ok(Self {
            jobs,
            catalog,
            model,
            _home: home,
        })
    }

    fn open(&self, value: &[u8]) -> Outcome<SearchState> {
        volume_extension_search(
            &self.jobs,
            &self.model,
            &self.catalog.read().unwrap(),
            value.to_vec(),
        )
    }
}

#[test]
fn projected_volume_extensions_open_before_report_with_identical_scope_and_sort()
-> anyhow::Result<()> {
    for metric in [Metric::Logical, Metric::Allocated] {
        let fx = Fixture::new(metric, false)?;
        assert!(fx.model.insights.extensions().is_none());
        let shown = {
            let c = fx.catalog.read().unwrap();
            let (rows, _) = distribution(&fx.model, &c).unwrap();
            (0..rows.len())
                .map(|i| rows.value(i).to_vec())
                .collect::<Vec<_>>()
        };
        assert!(shown.iter().any(Vec::is_empty));
        assert!(shown.iter().any(|name| name == b"swift"));
        let searches: Vec<_> = shown.iter().map(|name| fx.open(name).unwrap()).collect();
        let report = fx
            .jobs
            .stats(
                Source::Volume(VOL),
                Order {
                    metric,
                    ..Order::default()
                },
            )
            .unwrap()
            .finished
            .recv_timeout(Duration::from_secs(10))?
            .unwrap();
        for (name, search) in shown.iter().zip(searches) {
            let row = report.rows.iter().position(|r| r.value == *name).unwrap();
            assert_eq!(search, report.find(row).unwrap());
        }
    }
    Ok(())
}

#[test]
fn projected_volume_extension_follows_recycled_slot_by_spelling() -> anyhow::Result<()> {
    let fx = Fixture::new(Metric::Allocated, true)?;
    let mut catalog = fx.catalog.write().unwrap();
    let v = &mut catalog.volumes.get_mut(&VOL).unwrap().coordinator.index;
    let entry = v.child(EntryId::ROOT, b"Kernel.SWIFT").unwrap();
    let slot = v.ext(entry);
    v.move_entry(entry, EntryId::ROOT, b"shader.metal")?;
    assert_eq!(v.ext(entry), slot);
    let (rows, _) = distribution(&fx.model, &catalog).unwrap();
    assert!((0..rows.len()).any(|i| rows.value(i) == b"metal"));
    drop(catalog);
    assert_eq!(fx.open(b"swift"), Err(Error::Stale));
    assert_eq!(
        fx.open(b"metal").unwrap().extension,
        Some(Extension {
            origin: Origin::Volume,
            value: b"metal".to_vec()
        })
    );
    fx.catalog
        .write()
        .unwrap()
        .volumes
        .get_mut(&VOL)
        .unwrap()
        .coordinator
        .index
        .remove(entry);
    assert_eq!(fx.open(b"metal"), Err(Error::Stale));
    Ok(())
}

#[test]
fn projected_volume_extension_rejects_changed_instance_coverage_and_policy() -> anyhow::Result<()> {
    let mut fx = Fixture::new(Metric::Logical, false)?;
    let instance = fx.model.disk.as_ref().unwrap().instance;
    fx.model.disk.as_mut().unwrap().instance = instance.wrapping_add(1);
    assert_eq!(fx.open(b"swift"), Err(Error::Stale));
    fx.model.disk.as_mut().unwrap().instance = instance;
    fx.catalog
        .write()
        .unwrap()
        .volumes
        .get_mut(&VOL)
        .unwrap()
        .coordinator
        .state = State::NeedsRescan;
    assert_eq!(
        fx.open(b"swift"),
        Err(Error::Unavailable(Unavailable::NeedsRescan))
    );
    fx.catalog
        .write()
        .unwrap()
        .volumes
        .get_mut(&VOL)
        .unwrap()
        .coordinator
        .state = State::Live;
    fx.jobs.invalidate();
    assert_eq!(fx.open(b"swift"), Err(Error::Stale));
    Ok(())
}
