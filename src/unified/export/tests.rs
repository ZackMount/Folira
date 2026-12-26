use super::*;
use crate::engine::{Catalog, Filter, Loaded};
use fs_events::RawFsEvent;
use fs_index::{
    Metadata, VolumeId,
    sort::{SortColumn, SortOrder},
};
use fs_macos::{apfs, coordinator::IndexCoordinator, scanner::ScanProgress};
use fs_query::{executor::Generation, parser, volumes::VolumeSearch};
use std::{
    fs,
    sync::{RwLock, atomic::AtomicBool},
};

const VOLUME: VolumeId = VolumeId(6);
const FILES: usize = CHUNK * 5 + 23;

struct Fixture {
    root: PathBuf,
    jobs: Jobs,
    catalog: Arc<RwLock<Catalog>>,
    _tmp: tempfile::TempDir,
}

impl Fixture {
    fn new() -> anyhow::Result<Self> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
        let mut co = IndexCoordinator::rescan_volume(
            apfs::volume(VOLUME, &root)?,
            &ScanProgress::default(),
        )?;
        drop(co.detach_watch());
        drop(registration);
        co.index.edit_batch(|v| -> io::Result<()> {
            for i in 0..FILES {
                v.insert(
                    EntryId::ROOT,
                    format!("module_{i:05}.rs").as_bytes(),
                    Metadata {
                        inode: (i + 1) as u64,
                        logical: i as u64,
                        ..Metadata::default()
                    },
                )?;
            }
            Ok(())
        })?;
        let generation = Arc::new(Generation::default());
        let mut c = Catalog::default();
        c.volumes
            .insert(VOLUME, Loaded::for_test(co, root.join("cache")));
        let mut f = Filter {
            enabled: [VOLUME].into(),
            ..Filter::default()
        };
        c.resolution = f.resolve(&c);
        c.ticket = generation.next();
        c.publication = 1;
        c.rows = VolumeSearch::default().prepare(
            [c.index(VOLUME).unwrap()],
            &parser::parse("file: ext:rs").unwrap(),
            SortColumn::Name,
            SortOrder::Asc,
            &generation,
            c.ticket,
        )?;
        assert_eq!(c.rows.len(), FILES);
        let catalog = Arc::new(RwLock::new(c));
        let jobs = Jobs::new(
            catalog.clone(),
            Arc::new(AtomicBool::new(true)),
            generation,
            Arc::new(|| {}),
        );
        Ok(Self {
            root,
            jobs,
            catalog,
            _tmp: tmp,
        })
    }

    fn pinned(&self) -> (crate::unified::Snapshot, Rows) {
        let c = self.catalog.read().unwrap();
        let mut stamp = self.jobs.results(&c, c.result_id().unwrap()).unwrap();
        stamp.pinned = true;
        let rows = Rows::pinned(c.rows.clone());
        (stamp, rows)
    }
}

// Inject the actual same-volume temporary file into the index at the first
// batch flush. This tests lock handoff without racing the speed of the SSD.
struct DuringExport {
    file: tempfile::NamedTempFile,
    catalog: Arc<RwLock<Catalog>>,
    changed: bool,
}
impl Write for DuringExport {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.file.write_all(bytes)?;
        if !self.changed && bytes.len() > 100 {
            let mut c = self
                .catalog
                .try_write()
                .expect("no catalog guard during I/O");
            let co = &mut c.volumes.get_mut(&VOLUME).unwrap().coordinator;
            let before = co.index.revision();
            let unrelated = self.file.path().with_file_name("build.log");
            fs::write(&unrelated, b"compiling")?;
            co.apply(
                &[self.file.path().to_owned(), unrelated].map(|path| RawFsEvent {
                    id: co.index.last_fsevent_id,
                    flags: 0x100,
                    path,
                }),
            )?;
            assert_ne!(co.index.revision(), before);
            assert_eq!(co.index.count(), FILES + 3);
            self.changed = true;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[test]
fn pinned_rows_survive_their_own_temporary_file_and_unrelated_writes() -> anyhow::Result<()> {
    let fx = Fixture::new()?;
    let (stamp, rows) = fx.pinned();
    let mut out = DuringExport {
        file: tempfile::NamedTempFile::new_in(&fx.root)?,
        catalog: fx.catalog.clone(),
        changed: false,
    };
    let job = fx
        .jobs
        .start(stamp, FILES, move |w| {
            write_entries(
                w,
                &rows,
                &Format::Csv(vec![Field::Name, Field::Logical]),
                &mut out,
            )?;
            assert!(out.changed);
            Ok(fs::read_to_string(out.file.path())?)
        })
        .unwrap();
    let content = job.finished.recv()?.expect("pinned CSV remains valid");
    assert_eq!(content.lines().count(), FILES + 1);
    assert!(content.starts_with("name,logical_bytes\r\n\"module_00000.rs\",0\r\n"));
    assert!(content.ends_with(&format!("\"module_{:05}.rs\",{}\r\n", FILES - 1, FILES - 1)));
    assert!(!content.contains("build.log"));
    Ok(())
}

impl Fixture {
    fn after_change(&self, pinned: bool, edit: impl FnOnce(&mut Catalog)) -> Outcome<Receipt> {
        let (mut stamp, mut rows) = self.pinned();
        if !pinned {
            stamp.pinned = false;
            rows = Rows::Results;
        }
        edit(&mut self.catalog.write().unwrap());
        let target = self.root.join("export.csv");
        let job = self.jobs.start(stamp, FILES, move |w| {
            write_export(
                w,
                &Content::Entries(rows),
                &Format::Csv(vec![Field::Name]),
                target,
                FILES,
            )
        })?;
        job.finished.recv().expect("worker")
    }

    fn rejects(&self, edit: impl FnOnce(&mut Catalog)) {
        let result = self.after_change(true, edit);
        assert_eq!(result.unwrap_err(), Error::Stale);
        assert!(!self.root.join("export.csv").exists());
    }
}

fn index(c: &mut Catalog) -> &mut VolumeIndex {
    &mut c.volumes.get_mut(&VOLUME).unwrap().coordinator.index
}

#[test]
fn pinned_rejects_source_metadata_rename_and_reused_slot() -> anyhow::Result<()> {
    let fx = Fixture::new()?;
    let key = fx.catalog.read().unwrap().at(CHUNK + 1).entry;
    fx.rejects(|c| {
        let v = index(c);
        let mut meta = v.metadata(key);
        meta.logical += 1;
        v.update(key, meta);
    });
    fx.rejects(|c| {
        index(c)
            .move_entry(key, EntryId::ROOT, b"renamed.rs")
            .unwrap();
    });
    fx.rejects(|c| {
        let v = index(c);
        v.remove(key);
        assert_eq!(
            v.insert(EntryId::ROOT, b"renamed.rs", Metadata::default())
                .unwrap(),
            key
        );
    });
    Ok(())
}

#[test]
fn pinned_rejects_unknown_history_and_changed_coverage() -> anyhow::Result<()> {
    use fs_macos::{coordinator::State, denials::DenialSource};
    let fx = Fixture::new()?;
    fx.rejects(|c| {
        let v = index(c);
        let before = v.revision();
        v.edit_batch(|v| {
            for i in 0..4097 {
                v.insert(
                    EntryId::ROOT,
                    format!("output_{i}.log").as_bytes(),
                    Metadata::default(),
                )
                .unwrap();
            }
        });
        assert!(v.dirty_since(before).is_none());
    });
    fx.rejects(|c| {
        c.volumes
            .get_mut(&VOLUME)
            .unwrap()
            .coordinator
            .denials
            .record(
                fx.root.join("restricted"),
                &io::Error::from(io::ErrorKind::PermissionDenied),
                DenialSource::Journal,
                false,
            );
    });
    fx.rejects(|c| {
        index(c).set_trashed_single(EntryId(1), true);
    });
    fx.rejects(|c| {
        c.volumes.get_mut(&VOLUME).unwrap().coordinator.state = State::NeedsRescan;
    });
    Ok(())
}

#[test]
fn pinned_retains_policy_volume_cancellation_and_noclobber_guards() -> anyhow::Result<()> {
    let fx = Fixture::new()?;
    let path = fx.root.join("export.csv");
    fs::write(&path, b"keep")?;
    let conflict = fx.after_change(true, |_| {});
    assert_eq!(
        conflict.unwrap_err(),
        Error::Io(io::ErrorKind::AlreadyExists)
    );
    assert_eq!(fs::read(&path)?, b"keep");
    fs::remove_file(path)?;

    let (stamp, rows) = fx.pinned();
    let (ready, wait) = std::sync::mpsc::channel();
    let job = fx
        .jobs
        .start(stamp, FILES, move |w| {
            wait.recv().expect("test gate");
            rows.read(w).map(drop)
        })
        .unwrap();
    job.cancel();
    ready.send(())?;
    assert_eq!(job.finished.recv()?, Err(Error::Cancelled));
    fx.rejects(|c| {
        c.volumes.remove(&VOLUME);
    });
    let fresh = Fixture::new()?;
    fresh.rejects(|_c| {
        fresh.jobs.invalidate();
    });
    Ok(())
}

#[test]
fn only_pinned_export_follows_unrelated_writes() -> anyhow::Result<()> {
    let fx = Fixture::new()?;
    let unrelated = |c: &mut Catalog| {
        index(c)
            .insert(EntryId::ROOT, b"compile.log", Metadata::default())
            .unwrap();
    };
    assert_eq!(fx.after_change(false, unrelated).unwrap_err(), Error::Stale);
    let ok = fx
        .after_change(true, |c| {
            let v = index(c);
            let key = v.child(EntryId::ROOT, b"compile.log").unwrap();
            v.remove(key);
        })
        .unwrap();
    assert_eq!(ok.rows, FILES);
    assert_eq!(
        fs::read_to_string(ok.destination)?.lines().count(),
        FILES + 1
    );
    Ok(())
}

#[test]
fn pinned_fails_if_an_already_written_source_changes_after_the_last_chunk() -> anyhow::Result<()> {
    let fx = Fixture::new()?;
    let (stamp, rows) = fx.pinned();
    let catalog = fx.catalog.clone();
    let job = fx
        .jobs
        .start(stamp, FILES, move |work| {
            // Advance the cursor past a provably unrelated write first.
            {
                let mut c = catalog.write().unwrap();
                index(&mut c).insert(EntryId::ROOT, b"trace.log", Metadata::default())?;
            }
            write_entries(
                work,
                &rows,
                &Format::Csv(vec![Field::Name]),
                &mut io::sink(),
            )?;
            {
                let mut c = catalog.write().unwrap();
                let first = c.at(0).entry;
                index(&mut c).remove(first);
            }
            rows.read(work).map(drop)
        })
        .unwrap();
    assert_eq!(job.finished.recv()?, Err(Error::Stale));
    assert_eq!(job.progress(), FILES);
    Ok(())
}

#[test]
fn a_directory_total_in_the_export_is_not_an_unrelated_change() -> anyhow::Result<()> {
    let fx = Fixture::new()?;
    {
        let mut c = fx.catalog.write().unwrap();
        let generation = Generation::default();
        c.rows = VolumeSearch::default().prepare(
            [c.index(VOLUME).unwrap()],
            &parser::parse("").unwrap(),
            SortColumn::Name,
            SortOrder::Asc,
            &generation,
            generation.next(),
        )?;
        assert_eq!(c.rows.len(), FILES + 1);
    }
    fx.rejects(|c| {
        index(c)
            .insert(
                EntryId::ROOT,
                b"new.log",
                Metadata {
                    logical: 4096,
                    ..Metadata::default()
                },
            )
            .unwrap();
    });
    Ok(())
}
