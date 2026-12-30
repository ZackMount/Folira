use super::{Fixture, call};
use crate::{
    browser::Selection,
    mcp::{Selected, schema},
    unified::{Edit, SearchState, Store},
};
use anyhow::Result;
use fs_events::{EventKind, LiveEvent, Origin};
use fs_query::executor::Generation;
use serde_json::{Value, json};
use std::{fs, os::unix::fs::symlink, sync::Arc};

#[test]
fn events_respect_authority_pagination_and_independent_filters() -> Result<()> {
    let mut f = Fixture::new()?;
    // The live journal may still receive the fixture's creation events. Give
    // the deterministic sequence its own store before cloning the client.
    Arc::get_mut(&mut f.server.client.backend)
        .expect("sole fixture client")
        .events = Arc::default();
    let client = f.restrict(&f.docs)?;
    let modified = |id: u64, path| LiveEvent {
        timestamp_us: id.cast_signed(),
        kind: EventKind::Modified,
        path,
        origin: Origin::Journal {
            volume: 0,
            id,
            flags: 0,
            replay: false,
            ext_id: 0,
            before: Some(2),
            after: Some(7),
        },
    };
    {
        let mut events = client.backend.events.write().expect("events");
        events.clear();
        events.pause(true);
        events.set_filter(fs_events::Filter::new(
            fs_events::Source::Deep,
            0,
            "never",
            false,
            "",
        )?);
        for (i, path) in [
            f.file.clone(),
            f.outside.clone(),
            f.inner.join("a.csv"),
            f.docs.join("../secret.txt"),
            f.file.clone(),
        ]
        .into_iter()
        .enumerate()
        {
            events.push(modified(i as u64, path));
        }
        assert_eq!(events.len(), 0);
    }
    // Reproduce a late notification for the other report.csv before page one.
    let late = f.inner.join("report.csv");
    f.server
        .engine
        .timeline
        .store
        .write()
        .expect("live events")
        .push(modified(5, late.clone()));
    let first = call(
        &client,
        "folira_events",
        json!({"path":".csv","kind":"modified","limit":2}),
    )?;
    let sequence = first["items"][0]["sequence"].as_u64().unwrap();
    assert_eq!(first["items"][0]["path"], json!(f.file));
    assert_eq!(first["items"][1]["path"], json!(f.inner.join("a.csv")));
    assert!(first.get("journal_dropped").is_none());
    let newer = call(&client, "folira_events", json!({"after":sequence}))?;
    assert_eq!(newer["items"], json!([]));
    client
        .backend
        .events
        .write()
        .expect("events")
        .push(modified(6, late.clone()));
    let second = call(
        &client,
        "folira_events",
        json!({"before":first["next_before"]}),
    )?;
    assert_eq!(second["items"].as_array().unwrap().len(), 1);
    assert_eq!(second["items"][0]["path"], json!(f.file));
    assert_eq!(second["next_before"], Value::Null);
    let newer = call(&client, "folira_events", json!({"after":sequence}))?;
    assert_eq!(newer["items"].as_array().unwrap().len(), 1);
    assert_eq!(newer["items"][0]["path"], json!(late));
    assert!(call(&client, "folira_events", json!({"regex":true,"path":"["})).is_err());
    assert!(call(&client, "folira_events", json!({"kind":"oops"})).is_err());
    assert_eq!(client.backend.events.read().expect("events").len(), 0);
    f.server.shutdown()
}

#[test]
fn identity_and_permissions_are_checked_at_use_time() -> Result<()> {
    let f = Fixture::new()?;
    let client = f.restrict(&f.docs)?;
    let captured = {
        let index = client.index()?;
        super::super::content::Target::capture(&index, f.file.to_str().unwrap())?
    };
    let moved = f.root.join("other");
    fs::rename(&f.docs, &moved)?;
    symlink(&moved, &f.docs)?;
    let tools = schema::definitions(&client.access);
    let read = tools.iter().find(|t| t.name == "folira_read_file").unwrap();
    let args = read.validate(json!({"path":f.file}))?;
    assert!(
        super::super::content::run(&captured, None, read.tool, &args, &Generation::default())
            .is_err()
    );
    client.backend.view.write().expect("MCP view").roots.clear();
    let status = call(&client, "folira_status", json!({}))?;
    assert_eq!(status["ready"], false);
    assert_eq!(status["roots"][0]["state"], "unavailable");
    assert_eq!(status["roots"][0]["path"], json!(f.docs));
    assert!(call(&client, "folira_search", json!({})).is_err());
    f.server.shutdown()
}

#[test]
fn selection_pages_and_recorded_search_ids_have_stable_identity() -> Result<()> {
    let f = Fixture::new()?;
    let mut client = f.client().clone();
    client.access.desktop.library = true;
    let tools = schema::definitions(&client.access);
    let run = |name: &str, args: Value| -> Result<Value> {
        let tool = tools.iter().find(|t| t.name == name).unwrap();
        client.execute(tool.tool, &tool.validate(args)?, &Arc::default())
    };
    let selection = tools.iter().find(|t| t.name == "folira_selection").unwrap();
    {
        let index = client.index()?;
        let mut selected = Selection::default();
        for path in [&f.file, &f.inner] {
            selected.select(
                &index.catalog,
                index.key(path.to_str().unwrap())?,
                None,
                egui::Modifiers::COMMAND,
            );
        }
        let frozen = Selected::capture(&selected, &index.catalog)?;
        let first = frozen.page(
            &index,
            &selection.validate(json!({"limit":1}))?,
            &Generation::default(),
        )?;
        assert_eq!(first["total"], 2);
        assert_eq!(first["primary"]["path"], json!(f.inner));
        let args = selection.validate(json!({"offset":1,"snapshot":first["snapshot"]}))?;
        let second = frozen.page(&index, &args, &Generation::default())?;
        assert_eq!(second["returned"], 1);
        selected.clear();
        let empty = Selected::capture(&selected, &index.catalog)?;
        assert!(empty.page(&index, &args, &Generation::default()).is_err());
    }
    let home = tempfile::tempdir()?;
    let mut store = Store::open(home.path());
    let query = SearchState {
        text: "ext:csv".into(),
        ..SearchState::default()
    };
    store.apply(Edit::Record(query.clone())).unwrap();
    store
        .apply(Edit::CreateBookmark {
            name: "Reports".into(),
            state: query.clone(),
        })
        .unwrap();
    {
        let mut view = client.backend.view.write().expect("view");
        view.library = Arc::new(store.data().clone());
        view.current = Some(query);
    }
    let id = run("folira_history", json!({}))?["items"][0]["history_id"].clone();
    let bookmark = run("folira_bookmarks", json!({}))?["items"][0]["id"].clone();
    for args in [
        json!({"current":true}),
        json!({"history_id":id}),
        json!({"bookmark_id":bookmark}),
    ] {
        assert_eq!(run("folira_search", args)?["total"], 2);
    }
    {
        let mut view = client.backend.view.write().expect("MCP view");
        let current = view.current.as_mut().expect("current");
        current.advanced = "!ext:csv".into();
    }
    assert_eq!(run("folira_search", json!({"current":true}))?["total"], 0);
    assert!(run("folira_search", json!({"current":true,"history_id":id})).is_err());
    assert!(
        run(
            "folira_search",
            json!({"bookmark_id":bookmark,"folder":f.docs})
        )
        .is_err()
    );
    store
        .apply(Edit::Record(SearchState {
            text: "ext:txt".into(),
            ..SearchState::default()
        }))
        .unwrap();
    client.backend.view.write().expect("MCP view").library = Arc::new(store.data().clone());
    assert!(run("folira_search", json!({"history_id":id})).is_err());
    f.server.shutdown()
}
