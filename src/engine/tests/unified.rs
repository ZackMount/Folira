use super::{Duration, Engine, Filter, Id, Request, Result, Selection, VolumeId, fs, until};
use crate::{disk::Metric, unified::*};
use fs_index::GlobalEntryId as Key;
use fs_query::SearchSort;
use std::{path::PathBuf, sync::Arc};

mod inspection;

const A: VolumeId = VolumeId(3);
const B: VolumeId = VolumeId(7);

struct Fixture {
    _registration: std::sync::MutexGuard<'static, ()>,
    engine: Engine,
    root: PathBuf,
    home: PathBuf,
    _tmp: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Result<Self> {
        let registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
        let tmp = tempfile::tempdir()?;
        let home = tmp.path().canonicalize()?;
        let root = home.join("a");
        let other = home.join("b");
        fs::create_dir_all(root.join("box/nested"))?;
        fs::create_dir_all(root.join("box2"))?;
        fs::create_dir_all(other.join("sub"))?;
        fs::write(root.join("box/a.PDF"), b"123")?;
        fs::hard_link(root.join("box/a.PDF"), root.join("box/nested/b.pdf"))?;
        fs::write(root.join("box/.hidden"), [])?;
        fs::write(root.join("box/nested/+中,\"\n\\.txt"), b"hello")?;
        fs::write(other.join("z.zzz"), b"other")?;
        fs::write(other.join("sub/c.pdf"), b"test")?;
        let mut engine = Engine::new(
            &egui::Context::default(),
            &home,
            vec![root.clone(), other.clone()],
        )?;
        for (id, path) in [(A, &root), (B, &other)] {
            engine.load(id, fs_macos::volumes::inspect(path)?, true)?;
            until(&engine, |c| {
                c.volumes
                    .get(&id)
                    .is_some_and(|l| l.coordinator.state == fs_macos::coordinator::State::Live)
            })?;
        }
        Ok(Self {
            _registration: registration,
            engine,
            root,
            home,
            _tmp: tmp,
        })
    }
    fn query(&self, state: SearchState) -> Result<ResultId> {
        let ticket = self.engine.query(Filter {
            state,
            enabled: [A, B].into(),
        })?;
        until(&self.engine, |c| {
            c.ticket == ticket && c.result_id().is_some()
        })?;
        Ok(self.engine.catalog.read().unwrap().result_id().unwrap())
    }
    fn location(&self, vol: VolumeId, names: &[&str]) -> Location {
        let c = self.engine.catalog.read().unwrap();
        let v = c.index(vol).unwrap();
        let id = names
            .iter()
            .fold(Id::ROOT, |id, name| v.child(id, name.as_bytes()).unwrap());
        Location::at(v, id)
    }
    fn stats(&self, source: Source) -> Arc<Stats> {
        finish(self.engine.jobs.stats(source, Order::default()).unwrap())
    }
}
fn finish<T>(job: Job<T>) -> T {
    let data = job
        .finished
        .recv_timeout(Duration::from_secs(20))
        .unwrap()
        .unwrap();
    drop(job);
    data
}

#[test]
fn scope_rebind_move_exclude_delete_and_disable() -> Result<()> {
    let mut fx = Fixture::new()?;
    let folder = fx.location(A, &["box"]);
    let mut state = SearchState {
        scope: Scope::Folder(folder.clone(), Depth::Children),
        ..SearchState::default()
    };
    let first = fx.query(state.clone())?;
    assert_eq!(fx.stats(Source::Results(first)).summary.entries(), 3);
    state.scope = Scope::Folder(folder.clone(), Depth::Recursive);
    let next = fx.query(state.clone())?;
    let report = fx.stats(Source::Results(next));
    assert_eq!(report.summary.entries(), 5);
    assert_eq!(report.summary.direct.files, 4);
    let path = fx.root.join("box2/new");
    fs::rename(fx.root.join("box"), &path)?;
    until(&fx.engine, |c| {
        matches!(&c.published.state.scope,Scope::Folder(l,_) if l.display_path()==path)
            && c.rows.len() == 5
    })?;
    assert_eq!(
        fx.engine.jobs.validate(&report.snapshot, None),
        Err(Error::Stale)
    );
    let saved: SearchState = serde_json::from_slice(&serde_json::to_vec(&state)?)?;
    let before = fx
        .engine
        .catalog
        .read()
        .unwrap()
        .index(A)
        .unwrap()
        .revision()
        .0;
    fx.engine
        .load(A, fs_macos::volumes::inspect(&fx.root)?, true)?;
    until(&fx.engine, |c| {
        c.index(A).is_some_and(|v| v.revision().0 != before) && !c.rows_pending
    })?;
    let restored = fx.query(saved)?;
    assert_eq!(fx.stats(Source::Results(restored)).summary.entries(), 5);
    let ticket = fx.engine.query(Filter {
        state: state.clone(),
        enabled: [B].into(),
    })?;
    until(&fx.engine, |c| {
        c.ticket == ticket
            && c.resolution.unavailable == Some(Unavailable::Disabled)
            && c.rows.is_empty()
    })?;
    fx.query(state)?;
    fx.engine.update_exclusions(std::slice::from_ref(&path))?;
    until(&fx.engine, |c| {
        c.resolution.unavailable == Some(Unavailable::Excluded) && c.rows.is_empty()
    })?;
    fx.engine.update_exclusions(&[])?;
    until(&fx.engine, |c| c.result_id().is_some() && c.rows.len() == 5)?;
    fs::remove_dir_all(path)?;
    until(&fx.engine, |c| {
        c.resolution.unavailable == Some(Unavailable::Missing) && c.rows.is_empty()
    })?;
    fx.query(SearchState::default())?;
    fx.engine.shutdown()
}
#[test]
fn multi_root_extensions_replacement_selection_and_navigation() -> Result<()> {
    let fx = Fixture::new()?;
    let dir = fx.location(A, &["box"]);
    let target = fx.location(B, &["z.zzz"]);
    let a = fx.stats(Source::Volume(A));
    let folder = fx.stats(Source::Folder(dir.clone()));
    assert_eq!(a.summary.direct, folder.summary.direct);
    assert_eq!(folder.summary.direct.logical, 11);
    let logical = finish(
        fx.engine
            .jobs
            .stats(
                Source::Folder(dir.clone()),
                Order {
                    metric: Metric::Logical,
                    ..Order::default()
                },
            )
            .unwrap(),
    );
    assert_eq!(logical.summary, folder.summary);
    assert_eq!(logical.rows[0].value, b"pdf");
    let none = folder.rows.iter().position(|r| r.value.is_empty()).unwrap();
    let id = fx.query(folder.find(none).unwrap())?;
    assert_eq!(fx.stats(Source::Results(id)).summary.entries(), 1);
    let state = SearchState {
        scope: Scope::Volumes(vec![dir.root.clone(), target.root.clone()]),
        text: "folder: | ext:pdf".into(),
        sort: SearchSort::Relevance,
        ..SearchState::default()
    };
    let id = fx.query(state.clone())?;
    let result = fx.stats(Source::Results(id));
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.summary.direct.files, 3);
    assert_eq!(result.summary.direct.logical, 10);
    assert_eq!(result.summary.covered.logical, 20);
    assert_eq!(result.summary.directories, 6);
    let mut picked = Selection::default();
    {
        let c = fx.engine.catalog.read().unwrap();
        let v = c.index(A).unwrap();
        let b = c.index(B).unwrap();
        assert_ne!(v.extension_id(b"pdf"), b.extension_id(b"pdf"));
        assert_eq!(
            result.summary.direct.allocated,
            v.extension_stats()[v.extension_id(b"pdf").unwrap() as usize].allocated
                + b.extension_stats()[b.extension_id(b"pdf").unwrap() as usize].allocated
        );
        let nav = target.disk_target(&c, Some(&Request::new(v))).unwrap();
        assert!(nav.navigate);
        assert_eq!(nav.request.volume, B);
        picked.select_all_search(&c);
    }
    let summary = finish(fx.engine.jobs.selection(&picked).unwrap());
    assert_eq!(summary, result.summary);
    assert_eq!(picked.summary().logical, summary.covered.logical);
    assert_eq!(
        finish(fx.engine.jobs.locate(id, &target).unwrap()).row,
        None
    );
    let mut refined = result.find(0).unwrap();
    assert_eq!(
        fx.stats(Source::Results(fx.query(refined.clone())?))
            .summary
            .entries(),
        3
    );
    refined.extension = None;
    assert_eq!(refined, state);
    assert!(matches!(
        fx.engine.jobs.stats(Source::Results(id), Order::default()),
        Err(Error::Stale)
    ));
    let exact = fx.query(SearchState::exact(target.clone()))?;
    assert_eq!(
        finish(fx.engine.jobs.locate(exact, &target).unwrap()).row,
        Some(0)
    );
    picked.clear();
    assert_eq!(
        finish(fx.engine.jobs.selection(&picked).unwrap()),
        Summary::default()
    );
    Ok(())
}
#[test]
fn stream_export_escape_no_replace_and_empty() -> Result<()> {
    let fx = Fixture::new()?;
    let id = fx.query(SearchState::default())?;
    let result = fx.stats(Source::Results(id));
    let export = |from, format, name: &str| {
        fx.engine
            .jobs
            .export(Export {
                from,
                format,
                destination: fx.home.join(name),
            })
            .unwrap()
    };
    let csv = finish(export(
        ExportFrom::Results(id),
        Format::Csv(Field::ALL.to_vec()),
        "files.csv",
    ));
    assert_eq!(csv.rows, 12);
    let contents = fs::read_to_string(&csv.destination)?;
    assert!(contents.contains("\"'+中,\"\"\n\\.txt\""), "{contents}");
    let collision = export(ExportFrom::Results(id), Format::Txt, "files.csv");
    assert_eq!(
        collision.finished.recv()?.unwrap_err(),
        Error::Io(std::io::ErrorKind::AlreadyExists)
    );
    assert_eq!(contents, fs::read_to_string(csv.destination)?);
    let mut picked = Selection::default();
    picked.select_all_search(&fx.engine.catalog.read().unwrap());
    let txt = finish(export(
        ExportFrom::Selection(&picked),
        Format::Txt,
        "selection.txt",
    ));
    let contents = fs::read_to_string(txt.destination)?;
    assert_eq!(contents.lines().count(), 12);
    assert!(contents.contains("+中,\"\\n\\\\.txt"));
    for (depth, n, name) in [
        (Depth::Children, 3, "direct.csv"),
        (Depth::Recursive, 5, "subtree.csv"),
    ] {
        let r = finish(export(
            ExportFrom::Folder(fx.location(A, &["box"]), depth),
            Format::Csv(vec![Field::Path, Field::Logical]),
            name,
        ));
        assert_eq!(r.rows, n);
    }
    let extensions = finish(export(
        ExportFrom::Extensions(result.clone()),
        Format::Csv(vec![]),
        "ext.csv",
    ));
    assert_eq!(extensions.rows, result.rows.len());
    let snapshot = export(ExportFrom::Snapshot(id), Format::Txt, "snapshot.txt");
    let empty = fx.query(SearchState {
        text: "nothing_found".into(),
        ..SearchState::default()
    })?;
    assert_eq!(
        finish(export(
            ExportFrom::Results(empty),
            Format::Csv(vec![Field::Name]),
            "empty.csv"
        ))
        .bytes,
        6
    );
    assert_eq!(finish(snapshot).rows, 12);
    let saved = fs::read_to_string(fx.home.join("snapshot.txt"))?;
    assert_eq!(
        contents.lines().collect::<std::collections::BTreeSet<_>>(),
        saved.lines().collect::<std::collections::BTreeSet<_>>()
    );
    let failure = export(ExportFrom::Results(empty), Format::Txt, "missing/path");
    assert_eq!(
        failure.finished.recv()?.unwrap_err(),
        Error::Io(std::io::ErrorKind::NotFound)
    );
    let stale = export(
        ExportFrom::Extensions(result),
        Format::Csv(vec![]),
        "stale.csv",
    );
    assert_eq!(stale.finished.recv()?.unwrap_err(), Error::Stale);
    assert!(!fx.home.join("stale.csv").exists());
    Ok(())
}
#[test]
fn hidden_jobs_stop() -> Result<()> {
    let fx = Fixture::new()?;
    fx.engine.visibility_notifier()(false);
    assert!(matches!(
        fx.engine.jobs.stats(Source::Volume(A), Order::default()),
        Err(Error::Hidden)
    ));
    Ok(())
}
#[test]
fn selection_does_not_follow_reused_slot() -> Result<()> {
    let fx = Fixture::new()?;
    fx.query(SearchState::default())?;
    let mut selection = Selection::default();
    {
        let c = fx.engine.catalog.read().unwrap();
        selection.select_all_search(&c);
        let key = Key {
            volume: B,
            entry: c.index(B).unwrap().child(Id::ROOT, b"z.zzz").unwrap(),
        };
        selection.select(&c, key, None, egui::Modifiers::COMMAND);
    }
    let summary = finish(fx.engine.jobs.selection(&selection).unwrap());
    assert_eq!(summary.covered.logical, selection.summary().logical);
    assert_eq!(summary.covered.logical, 15);
    let mut c = fx.engine.catalog.write().unwrap();
    selection.select_all_search(&c);
    let v = &mut c.volumes.get_mut(&B).unwrap().coordinator.index;
    let id = v.child(Id::ROOT, b"z.zzz").unwrap();
    v.remove(id);
    let new = v.insert(
        Id::ROOT,
        b"new",
        fs_index::Metadata {
            inode: 999,
            ..Default::default()
        },
    )?;
    assert_eq!(new, id);
    selection.retain(&c);
    assert!(!selection.contains(Key {
        volume: B,
        entry: new
    }));
    Ok(())
}

#[test]
fn visual_conditions_match_text_in_the_same_scoped_index() -> Result<()> {
    use crate::unified::advanced::Draft;
    let mut fx = Fixture::new()?;
    let matching = |state: SearchState| -> Result<Vec<Key>> {
        fx.query(state)?;
        let c = fx.engine.catalog.read().unwrap();
        assert!(c.query_error.is_none());
        Ok(c.page(0..c.rows.len()).collect())
    };
    for (q, amount) in [
        ("ext:pdf size:>=3b", 2),
        ("(ext:txt | ext:pdf) !path:nested", 1),
        ("file: empty: hidden:", 1),
        ("file: !empty: (alloc:>=0b | depth:1)", 3),
        (r#"regex:"(?-i)PDF$""#, 1),
        ("!(ext:txt | hidden:) file:", 2),
        ("file: dm:last7d", 4),
    ] {
        let state = SearchState {
            scope: Scope::Folder(fx.location(A, &["box"]), Depth::Recursive),
            sort: SearchSort::Relevance,
            text: q.into(),
            ..SearchState::default()
        };
        let expected = matching(state.clone())?;
        assert_eq!(expected.len(), amount, "{q}");
        let source = Draft::search(&state, &mut 1);
        let applied = source.applied(&source.validate().unwrap());
        assert_eq!(matching(applied)?, expected, "projected: {q}");
        let visual = SearchState {
            advanced: q.into(),
            text: String::new(),
            ..state
        };
        let draft = Draft::search(&visual, &mut 0);
        assert_eq!(matching(draft.validate().unwrap().state)?, expected, "{q}");
    }
    for (i, q) in [
        "a ext:pdf",
        "x | b size:>3",
        "(a | b) ext:pdf",
        r#""a" (file: | !empty:)"#,
        "typo:b !hidden: file:",
        r#"!name regex:"^.*[.]pdf$" !hidden:"#,
        "a (case:b | file:) dm:last7d",
        "!!file: !folder: !(ext:txt | size:<=1)",
        "!(!hidden: | size:>2b) file:",
        "path:box ext:pdf (file: | empty:)",
    ]
    .iter()
    .enumerate()
    {
        for (fuzzy, typo) in [(true, true), (false, false)] {
            let mut state = SearchState {
                text: (*q).into(),
                sort: SearchSort::Relevance,
                ..Default::default()
            };
            if i % 2 == 0 {
                state.filter = Some(Definition {
                    preset: None,
                    id: FilterId::Custom(33),
                    name: "Sample".into(),
                    expression: "file: | folder:".into(),
                });
            }
            state.options.fuzzy = fuzzy;
            if typo {
                state.options.typo = fs_query::parser::TypoMode::Edit1;
            }
            let original = matching(state.clone())?;
            let source = Draft::search(&state, &mut 1);
            let applied = source.applied(&source.validate().unwrap());
            let decoded: SearchState = serde_json::from_value(serde_json::to_value(&applied)?)?;
            assert_eq!(decoded, applied);
            assert_eq!(matching(decoded)?, original, "{q}, fuzzy: {fuzzy}");
        }
    }
    let mut state = SearchState {
        advanced: "size:>=4b".into(),
        text: r"(?i)\.pdf$".into(),
        ..SearchState::default()
    };
    state.options.regex = true;
    assert_eq!(matching(state)?.len(), 1);
    fx.engine.shutdown()
}
