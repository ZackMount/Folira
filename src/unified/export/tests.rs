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

    fn pinned(&self) -> (crate::unified::Snapshot, Rows, Pinned) {
        let c = self.catalog.read().unwrap();
        let stamp = self.jobs.results(&c, c.result_id().unwrap()).unwrap();
        let frozen = Pinned::capture(&c, &stamp);
        (stamp, Rows::Pinned(c.rows.clone()), frozen)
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
            // Both an already-written row and a later row change while the buffer is flushed.
            let v = &mut co.index;
            v.remove(EntryId(1));
            let last = EntryId(FILES as u32);
            let mut meta = v.metadata(last);
            meta.logical += 4096;
            v.update(last, meta);
            v.move_entry(last, EntryId::ROOT, b"renamed.rs")?;
            let slot = EntryId(CHUNK as u32 + 5);
            v.remove(slot);
            assert_eq!(
                v.insert(EntryId::ROOT, b"replacement.rs", Metadata::default())?,
                slot
            );
            v.compact_names();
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
    let (stamp, rows, frozen) = fx.pinned();
    let mut out = DuringExport {
        file: tempfile::NamedTempFile::new_in(&fx.root)?,
        catalog: fx.catalog.clone(),
        changed: false,
    };
    let job = fx
        .jobs
        .spawn(stamp, FILES, Some(frozen), move |w| {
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
    for (i, line) in content.lines().skip(1).enumerate() {
        assert_eq!(line, format!("\"module_{i:05}.rs\",{i}"));
    }
    Ok(())
}

impl Fixture {
    fn after_change(&self, pinned: bool, edit: impl FnOnce(&mut Catalog)) -> Outcome<Receipt> {
        let (stamp, mut rows, frozen) = self.pinned();
        if !pinned {
            rows = Rows::Results;
        }
        edit(&mut self.catalog.write().unwrap());
        let target = self.root.join("export.csv");
        let job = self
            .jobs
            .spawn(stamp, FILES, pinned.then_some(frozen), move |w| {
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
fn pinned_keeps_source_metadata_rename_and_reused_slot() -> anyhow::Result<()> {
    let fx = Fixture::new()?;
    let key = fx.catalog.read().unwrap().at(CHUNK + 1).entry;
    let receipt = fx
        .after_change(true, |c| {
            let v = index(c);
            let mut meta = v.metadata(key);
            meta.logical += 1;
            v.update(key, meta);
            v.move_entry(key, EntryId::ROOT, b"renamed.rs").unwrap();
            v.remove(key);
            assert_eq!(
                v.insert(EntryId::ROOT, b"replacement.rs", Metadata::default())
                    .unwrap(),
                key
            );
            v.compact_names();
        })
        .unwrap();
    let actual = fs::read_to_string(receipt.destination)?;
    assert!(actual.contains("module_02049.rs"));
    assert!(!actual.contains("renamed") && !actual.contains("replacement"));
    Ok(())
}

#[test]
fn pinned_survives_journal_rollover_but_rejects_changed_coverage() -> anyhow::Result<()> {
    use fs_macos::{coordinator::State, denials::DenialSource};
    let fx = Fixture::new()?;
    let receipt = fx
        .after_change(true, |c| {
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
            v.set_trashed_single(EntryId(1), true);
        })
        .unwrap();
    assert_eq!(receipt.rows, FILES);
    fs::remove_file(receipt.destination)?;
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

    let (stamp, _, frozen) = fx.pinned();
    let (ready, wait) = std::sync::mpsc::channel();
    let job = fx
        .jobs
        .spawn(stamp, FILES, Some(frozen), move |w| {
            wait.recv().expect("test gate");
            w.read().map(drop)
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
fn pinned_allows_an_already_written_source_to_change_after_the_last_chunk() -> anyhow::Result<()> {
    let fx = Fixture::new()?;
    let (stamp, rows, frozen) = fx.pinned();
    let catalog = fx.catalog.clone();
    let job = fx
        .jobs
        .spawn(stamp, FILES, Some(frozen), move |work| {
            // The final check still has to validate access after earlier edits.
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
            work.read().map(drop)
        })
        .unwrap();
    assert_eq!(job.finished.recv()?, Ok(()));
    assert_eq!(job.progress(), FILES);
    Ok(())
}

#[test]
fn a_directory_total_in_the_export_stays_at_its_initial_value() -> anyhow::Result<()> {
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
    let (stamp, rows, frozen) = fx.pinned();
    let root_size = fx
        .catalog
        .read()
        .unwrap()
        .index(VOLUME)
        .unwrap()
        .logical(EntryId::ROOT);
    index(&mut fx.catalog.write().unwrap()).insert(
        EntryId::ROOT,
        b"new.log",
        Metadata {
            logical: 4096,
            ..Metadata::default()
        },
    )?;
    let job = fx
        .jobs
        .spawn(stamp, FILES + 1, Some(frozen), move |w| {
            let mut bytes = Vec::new();
            write_entries(
                w,
                &rows,
                &Format::Csv(vec![Field::Type, Field::Logical]),
                &mut bytes,
            )?;
            Ok(bytes)
        })
        .unwrap();
    let actual = String::from_utf8(job.finished.recv()?.unwrap())?;
    assert!(actual.lines().any(|s| s == format!("folder,{root_size}")));
    assert_eq!(actual.lines().count(), FILES + 2);
    Ok(())
}

fn run_plan(fx: &Fixture, plan: PreparedExport, filename: &str) -> anyhow::Result<Vec<u8>> {
    let expected = plan.total;
    let path = fx.root.join(filename);
    let job = fx.jobs.run_export(plan, path.clone()).unwrap();
    let receipt = job.finished.recv()?.expect("export should finish");
    assert_eq!(receipt.rows, expected);
    assert_eq!(job.progress(), expected);
    assert_eq!(receipt.bytes, path.metadata()?.len());
    Ok(fs::read(path)?)
}

#[test]
fn save_dialog_freezes_results_selection_and_extensions_together() -> anyhow::Result<()> {
    use crate::unified::{Order, Source};
    let fx = Fixture::new()?;
    let ticket = fx.catalog.read().unwrap().result_id().unwrap();
    let stats = fx
        .jobs
        .stats(Source::Results(ticket), Order::default())
        .unwrap()
        .finished
        .recv()?
        .unwrap();
    let mut selected = Selection::default();
    selected.select_all_search(&fx.catalog.read().unwrap());
    let capture = || {
        let c = fx.catalog.read().unwrap();
        [
            fx.jobs
                .prepare_export(
                    &c,
                    ExportFrom::Snapshot(ticket),
                    Format::Csv(Field::ALL.to_vec()),
                )
                .unwrap(),
            fx.jobs
                .prepare_export(&c, ExportFrom::Selection(&selected), Format::Txt)
                .unwrap(),
            fx.jobs
                .prepare_export(
                    &c,
                    ExportFrom::Extensions(stats.clone()),
                    Format::Csv(Vec::new()),
                )
                .unwrap(),
        ]
    };
    let mut reference = Vec::new();
    for (i, p) in capture().into_iter().enumerate() {
        reference.push(run_plan(&fx, p, &format!("expected-{i}"))?);
    }
    let plans = capture();
    selected.clear();
    {
        let mut c = fx.catalog.write().unwrap();
        let v = index(&mut c);
        v.edit_batch(|v| -> io::Result<()> {
            for i in 1..=5000 {
                v.remove(EntryId(i));
                v.insert(
                    EntryId::ROOT,
                    format!("new-{i}.log").as_bytes(),
                    Metadata::default(),
                )?;
            }
            Ok(())
        })?;
        v.compact_names();
        c.rows = fs_query::volumes::MergedRows::default();
        c.ticket += 1;
        c.publication += 1;
    }
    // An already captured report is stable, but a second export cannot
    // present a save panel based on a report that has since gone stale.
    assert!(matches!(
        fx.jobs.prepare_export(
            &fx.catalog.read().unwrap(),
            ExportFrom::Extensions(stats),
            Format::Csv(Vec::new())
        ),
        Err(Error::Stale)
    ));
    for (i, p) in plans.into_iter().enumerate() {
        let bytes = run_plan(&fx, p, &format!("actual-{i}"))?;
        assert!(bytes == reference[i], "changed rows in export {i}");
    }
    Ok(())
}

#[test]
fn folder_membership_and_paths_survive_moves_deletion_and_slot_reuse() -> anyhow::Result<()> {
    let fx = Fixture::new()?;
    for (count, depth) in [
        (8, Depth::Children),
        (12, Depth::Recursive),
        (66_000, Depth::Recursive),
    ] {
        let mut c = fx.catalog.write().unwrap();
        let v = index(&mut c);
        let dir = Metadata {
            flags: EntryFlags::IS_DIR,
            inode: 8_000_000 + count,
            ..Metadata::default()
        };
        let root = v.insert(EntryId::ROOT, b"Original", dir)?;
        let sub = v.insert(
            root,
            b"Parts",
            Metadata {
                inode: dir.inode + 1,
                ..dir
            },
        )?;
        v.edit_batch(|v| -> io::Result<()> {
            for i in 0..count {
                v.insert(
                    if i % 2 == 0 { root } else { sub },
                    format!("item-{i}").as_bytes(),
                    Metadata {
                        inode: i + 20_000,
                        logical: i,
                        ..Metadata::default()
                    },
                )?;
            }
            Ok(())
        })?;
        let location = Location::at(v, root);
        let capture = || {
            fx.jobs
                .prepare_export(
                    &c,
                    ExportFrom::Folder(location.clone(), depth),
                    Format::Csv(Field::ALL.to_vec()),
                )
                .unwrap()
        };
        let expected = capture();
        let frozen = capture();
        drop(c);
        let reference = run_plan(&fx, expected, &format!("before-{count}"))?;
        {
            let mut c = fx.catalog.write().unwrap();
            let v = index(&mut c);
            v.move_entry(sub, EntryId::ROOT, b"Elsewhere")?;
            v.move_entry(root, EntryId::ROOT, b"Renamed")?;
            v.remove(root);
            v.remove(sub);
            v.insert(EntryId::ROOT, b"Replacement", dir)?;
            v.compact_names();
        }
        let actual = run_plan(&fx, frozen, &format!("after-{count}"))?;
        assert!(reference == actual, "folder with {count} files");
    }
    Ok(())
}

#[test]
fn deletion_before_capture_never_reports_an_inflated_selection() -> anyhow::Result<()> {
    for all in [false, true] {
        let fx = Fixture::new()?;
        let mut c = fx.catalog.write().unwrap();
        if all {
            let generation = Generation::default();
            c.rows = VolumeSearch::default().prepare(
                [c.index(VOLUME).unwrap()],
                &parser::parse("").unwrap(),
                SortColumn::Name,
                SortOrder::Asc,
                &generation,
                generation.next(),
            )?;
        }
        let mut selected = Selection::default();
        selected.select_all_search(&c);
        let count = selected.len();
        let before = fx
            .jobs
            .prepare_export(&c, ExportFrom::Selection(&selected), Format::Txt)
            .unwrap();
        index(&mut c).remove(EntryId(1));
        assert!(matches!(
            fx.jobs
                .prepare_export(&c, ExportFrom::Selection(&selected), Format::Txt),
            Err(Error::Stale)
        ));
        selected.retain(&c);
        let after = fx
            .jobs
            .prepare_export(&c, ExportFrom::Selection(&selected), Format::Txt)
            .unwrap();
        drop(c);
        let old = String::from_utf8(run_plan(&fx, before, "before.txt")?)?;
        let new = String::from_utf8(run_plan(&fx, after, "after.txt")?)?;
        assert_eq!(old.lines().count(), count);
        assert_eq!(new.lines().count(), count - 1);
        assert!(old.contains("module_00000.rs"));
        assert!(!new.contains("module_00000.rs"));
    }
    Ok(())
}

#[test]
fn compact_and_streamed_selections_match_at_the_cutover() -> anyhow::Result<()> {
    let fx = Fixture::new()?;
    let mut c = fx.catalog.write().unwrap();
    let mut selected = Selection::default();
    let capture = |n| {
        let mut s = Selection::default();
        for i in (0..n).rev() {
            s.select(&c, c.at(i), Some(i), egui::Modifiers::COMMAND);
        }
        fx.jobs
            .prepare_export(
                &c,
                ExportFrom::Selection(&s),
                Format::Csv(Field::ALL.to_vec()),
            )
            .unwrap()
    };
    let short = capture(128);
    let long = capture(129);
    assert!(matches!(short.content, Content::Encoded(_)));
    assert!(matches!(long.content, Content::Entries(_)));
    selected.select(&c, c.at(5), Some(5), egui::Modifiers::NONE);
    let text = fx
        .jobs
        .prepare_export(&c, ExportFrom::Selection(&selected), Format::Txt)
        .unwrap();
    let invalidated = capture(1);
    let v = index(&mut c);
    v.remove(EntryId(6));
    v.insert(EntryId::ROOT, b"replaced.log", Metadata::default())?;
    drop(c);
    let a = run_plan(&fx, short, "short.csv")?;
    let b = run_plan(&fx, long, "long.csv")?;
    assert!(b.starts_with(&a));
    assert_eq!(String::from_utf8(a)?.lines().count(), 129);
    assert!(
        String::from_utf8(run_plan(&fx, text, "original.txt")?)?.ends_with("/module_00005.rs\n")
    );
    fx.jobs.invalidate();
    let path = fx.root.join("cancelled.csv");
    let job = fx.jobs.run_export(invalidated, path.clone()).unwrap();
    assert_eq!(job.finished.recv()?.unwrap_err(), Error::Stale);
    assert!(!path.exists());
    Ok(())
}
