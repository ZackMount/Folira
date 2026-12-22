use super::*;
use crate::unified::{Depth, Extension, Location, Origin, Root, Scope};
use fs_index::{EntryId, Metadata, Volume, VolumeId, VolumeIndex};
use fs_query::SearchSort;

fn query(text: &str) -> SearchState {
    SearchState {
        text: text.to_owned(),
        ..Default::default()
    }
}

fn add(name: &str, state: SearchState) -> Edit {
    Edit::CreateBookmark {
        name: name.into(),
        state,
    }
}

fn filter(name: &str, expression: &str) -> Edit {
    Edit::CreateFilter {
        name: name.into(),
        expression: expression.into(),
    }
}

#[test]
fn repeated_saves_are_idempotent_and_collisions_preserve_everything() {
    let home = tempfile::tempdir().unwrap();
    let mut store = Store::open(home.path());
    store.apply(add("  Café ", query("Report Draft"))).unwrap();
    let path = store.path.clone();
    let saved = fs::read(&path).unwrap();
    let initial = store.data().bookmarks()[0].clone();
    assert_eq!(initial.name, "Café");
    for name in ["Café", "Other label"] {
        store.apply(add(name, query("  REPORT   draft "))).unwrap();
    }
    assert_eq!(store.data().revision(), 1);
    assert_eq!(fs::read(&path).unwrap(), saved);
    assert!(matches!(
        store.apply(add("CAFE\u{301}", query("archive"))),
        Err(EditError::DuplicateName)
    ));
    store.apply(add("Archive", query("archive"))).unwrap();
    let second = store.data().bookmarks()[1].id;
    assert_eq!(second, initial.id + 1);
    let rev = store.data().revision();
    let saved = fs::read(&path).unwrap();
    assert!(matches!(
        store.apply(Edit::RenameBookmark(second, "  café ".into())),
        Err(EditError::DuplicateName)
    ));
    assert!(matches!(
        store.apply(Edit::ReplaceBookmark {
            id: second,
            name: "New".into(),
            state: query("report Draft")
        }),
        Err(EditError::DuplicateBookmark)
    ));
    assert!(
        store
            .apply(Edit::UpdateBookmark(second, query("ext:")))
            .is_err()
    );
    assert_eq!(store.data().revision(), rev);
    assert_eq!(fs::read(&path).unwrap(), saved);
    store
        .apply(Edit::ReplaceBookmark {
            id: second,
            name: "Notes".into(),
            state: query("notes"),
        })
        .unwrap();
    let reopened = Store::open(home.path());
    assert_eq!(
        reopened.data().bookmarks(),
        [
            initial,
            Bookmark {
                id: second,
                name: "Notes".into(),
                state: query("notes")
            }
        ]
    );
}

#[test]
fn extension_sets_builtins_and_bad_filters_do_not_leak_edits() {
    let mut data = Library::default();
    assert!(data.edit(filter("  reading ", " ext:PDF,epub ")).unwrap());
    let first = data.filters.last().unwrap().clone();
    assert!(matches!(
        data.edit(filter("Books", "type:.epub;pdf;PDF")),
        Err(EditError::DuplicateFilter)
    ));
    assert!(matches!(
        data.edit(filter("READING", "ext:png")),
        Err(EditError::DuplicateName)
    ));
    assert!(matches!(
        data.edit(filter("Dirs", "folder:")),
        Err(EditError::DuplicateFilter)
    ));
    assert!(data.edit(filter("Empty", "  ")).is_err());
    assert!(data.edit(filter("", "size:>4gb")).is_err());
    assert!(
        data.edit(Edit::UpdateFilter(Definition {
            expression: "folder:".into(),
            ..first.clone()
        }))
        .is_err()
    );
    assert!(matches!(
        data.edit(Edit::UpdateFilter(FilterId::All.builtin())),
        Err(EditError::Reserved)
    ));
    assert_eq!(data.filters.last(), Some(&first));
    assert_eq!(data.next, Library::default().next + 1);
    assert!(data.edit(filter("Dates", "dm:today")).unwrap());
    assert!(data.edit(filter("Case", "case:REPORT")).unwrap());
    assert!(data.edit(filter("Other case", "case:report")).unwrap());
}

fn index(id: u16) -> VolumeIndex {
    VolumeIndex::new(
        Volume {
            id: VolumeId(id),
            mount: format!("/Volumes/V{id}").into(),
            uuid: id.to_string(),
            name: "Projects".into(),
        },
        Metadata {
            inode: 42,
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn identity_keeps_different_scopes_modes_sort_order_and_literal_spaces() {
    let a = index(1);
    let b = index(2);
    let (one, two) = (Root::capture(&a), Root::capture(&b));
    let mut state = query("a");
    state.scope = Scope::Volumes(vec![one.clone(), two.clone()]);
    let mut reversed = state.clone();
    reversed.scope = Scope::Volumes(vec![two, one.clone(), one]);
    assert_eq!(state.library_key(), reversed.library_key());
    let mut data = Library::default();
    for s in [state, reversed] {
        data.edit(Edit::Record(s)).unwrap();
    }
    assert_eq!(data.history().len(), 1);
    let mut states = vec![query("a"), query("\"x  y\""), query("\"x y\"")];
    for depth in [Depth::Recursive, Depth::Children] {
        states.push(SearchState {
            scope: Scope::Folder(Location::at(&a, EntryId::ROOT), depth),
            ..query("a")
        });
    }
    for options in [
        Options {
            case: true,
            ..Default::default()
        },
        Options {
            regex: true,
            ..Default::default()
        },
    ] {
        for term in ["a", "A", " a "] {
            states.push(SearchState {
                options,
                ..query(term)
            });
        }
    }
    states.push(SearchState {
        sort: SearchSort::Relevance,
        ..query("a")
    });
    states.push(SearchState {
        extension: Some(Extension {
            origin: Origin::Results,
            value: b"pdf".to_vec(),
        }),
        ..query("a")
    });
    for (i, s) in states.iter().enumerate() {
        data.edit(Edit::Record(s.clone())).unwrap();
        data.edit(add(&format!("Item {i}"), s.clone())).unwrap();
    }
    assert_eq!(data.bookmarks.len(), states.len());
    assert_eq!(data.history.len(), states.len() + 1);
    assert!(!data.edit(Edit::Record(query("ext:"))).unwrap());
    assert!(!data.edit(Edit::Record(query("   "))).unwrap());
}

#[test]
fn legacy_copies_coalesce_without_rewriting_on_open_or_losing_labels() {
    let home = tempfile::tempdir().unwrap();
    let mut store = Store::open(home.path());
    store.apply(filter("PDF", "ext:pdf")).unwrap();
    let mut legacy = store.library;
    let mut state = query("Aurora");
    let original = legacy.filters.last().unwrap().clone();
    let copy = Definition {
        id: FilterId::Custom(legacy.allocate().unwrap()),
        ..original.clone()
    };
    legacy.filters.push(copy.clone());
    state.filter = Some(copy);
    legacy.history = vec![state.clone(), state.clone(), query("anything")];
    for label in ["Reports", "Reports", "Client reports"] {
        let id = legacy.allocate().unwrap();
        legacy.bookmarks.push(Bookmark {
            id,
            name: label.into(),
            state: state.clone(),
        });
    }
    let path = store.path;
    let bytes = serde_json::to_vec(&legacy).unwrap();
    fs::write(&path, &bytes).unwrap();
    let mut clean = Store::open(home.path());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(clean.data().bookmarks.len(), 2);
    assert_eq!(clean.data().history.len(), 2);
    assert_eq!(clean.data().filters.len(), FilterId::defaults().len() + 1);
    assert_eq!(clean.data().history[0].filter.as_ref(), Some(&original));
    clean.apply(Edit::DeleteHistory(1)).unwrap();
    assert_eq!(Store::open(home.path()).data().history.len(), 1);
}

#[test]
fn rejected_persistence_never_publishes_an_edit() {
    let home = tempfile::tempdir().unwrap();
    let mut store = Store::open(home.path());
    store.apply(add("a", query("a"))).unwrap();
    let id = store.data().bookmarks[0].id;
    let file = store.path.clone();
    fs::rename(&file, file.with_extension("saved")).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(matches!(
        store.apply(Edit::DeleteBookmark(id)),
        Err(EditError::Write(_))
    ));
    assert_eq!(store.data().bookmarks.len(), 1);
    assert_eq!(store.data().revision(), 1);
}

#[test]
fn migrating_an_edited_v1_library_keeps_ids_order_and_snapshots() {
    let home = tempfile::tempdir().unwrap();
    let path = Store::open(home.path()).path;
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let legacy = serde_json::json!({
        "version": 1, "next": 5,
        "filters": [
            {"id":{"Custom":1}, "name":"Books", "expression":"ext:epub;mobi"},
            {"id":"All", "name":"All", "expression":""},
            {"id":"Documents", "name":"Docs", "expression":"ext:pdf"},
            {"id":{"Custom":2}, "name":"Code", "expression":"ext:rs"},
            {"id":{"Custom":3}, "name":"Big", "expression":"file: size:>100mb"}
        ],
        "bookmarks": [{"id":4, "name":"My books","state":{
            "filter":{"id":{"Custom":1},"name":"Books","expression":"ext:epub;mobi"}
        }}],
        "history":[{"filter":{"id":"Documents","name":"Docs","expression":"ext:pdf"}}]
    });
    let raw = serde_json::to_vec(&legacy).unwrap();
    fs::write(&path, &raw).unwrap();
    let mut store = Store::open(home.path());
    let l = store.data();
    assert!(store.recovery.is_none());
    assert_eq!(fs::read(&path).unwrap(), raw);
    assert_eq!(
        l.filters().iter().map(|f| f.id).collect::<Vec<_>>(),
        [
            FilterId::Custom(1),
            FilterId::All,
            FilterId::Documents,
            FilterId::Custom(5),
            FilterId::Custom(6),
            FilterId::Custom(7),
            FilterId::Custom(2),
            FilterId::Custom(3)
        ]
    );
    assert_eq!(l.status(l.bookmark(4).unwrap()), FilterStatus::Current);
    assert_eq!(l.status(&l.history()[0]), FilterStatus::Current);
    let docs = l.definition(FilterId::Documents).unwrap();
    assert_eq!(docs.expression, "ext:pdf");
    assert!(
        docs.original_expression()
            .unwrap()
            .starts_with("ext:pdf;md;")
    );
    assert_eq!(l.filters()[3].preset, Some(Cleanup::Huge));
    assert_eq!(l.filters()[6].original_expression(), None);
    store
        .apply(Edit::DeleteFilter(FilterId::Custom(6)))
        .unwrap();
    let mut again = Store::open(home.path());
    assert_eq!(again.data().filters(), store.data().filters());
    assert!(
        again
            .data()
            .filters()
            .iter()
            .all(|f| f.preset != Some(Cleanup::Hogs))
    );
    again.apply(Edit::ResetBuiltins).unwrap();
    let reset = again.data();
    assert!(
        reset
            .filters()
            .iter()
            .any(|f| f.id == FilterId::Custom(8) && f.preset == Some(Cleanup::Hogs))
    );
    assert_eq!(reset.definition(FilterId::Custom(1)).unwrap().name, "Books");
    assert_eq!(reset.status(&reset.history()[0]), FilterStatus::Changed);
    assert_eq!(
        reset.status(reset.bookmark(4).unwrap()),
        FilterStatus::Current
    );
    assert_eq!(reset.filters().iter().filter(|f| f.is_custom()).count(), 3);
    assert_eq!(
        reset
            .filters()
            .iter()
            .filter(|f| f.preset.is_some())
            .count(),
        3
    );
    assert!(reset.valid());
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["cleanup_installed"], true);
    for f in saved["filters"].as_array().unwrap().iter().skip(8) {
        assert!(f["id"]["Custom"].is_u64());
    }
}

#[test]
fn matching_and_replacing_whole_filters_preserves_independent_input() {
    let mut library = Library::default();
    library.edit(filter("Reading", "ext:pdf;epub")).unwrap();
    let id = library.filters().last().unwrap().id;
    let selected = |state: &SearchState| library.selected(state).map(|f| f.id);
    let mut state = query("ext:EPUB,.pdf;pdf");
    state.options.fuzzy = true;
    assert_eq!(selected(&state), Some(id));
    state.options.regex = true;
    assert_eq!(selected(&state), Some(FilterId::All));
    state.options.regex = false;
    state.options.case = true;
    assert_eq!(selected(&state), Some(FilterId::All));
    state.options.case = false;
    library.activate(&mut state, FilterId::All).unwrap();
    assert_eq!(state.text, "");
    let v = index(2);
    let scope = Scope::Folder(Location::at(&v, EntryId::ROOT), Depth::Children);
    state.set_scope(scope.clone());
    state.text = "annual report".into();
    state.advanced = "ext:pdf;EPUB".into();
    state.sort = SearchSort::Relevance;
    assert_eq!(selected(&state), Some(id));
    library.activate(&mut state, FilterId::Images).unwrap();
    assert_eq!(state.advanced, "");
    state.advanced = "size:>0".into();
    library.activate(&mut state, id).unwrap();
    assert_eq!(state.text, "annual report");
    assert_eq!(state.scope, scope);
    assert_eq!(state.sort, SearchSort::Relevance);
    assert_eq!(state.advanced, "size:>0");
    assert_eq!(selected(&state), Some(id));
    library.activate(&mut state, FilterId::All).unwrap();
    assert_eq!(state.expression(), "size:>0");
    state.text = "ext:pdf;epub other".into();
    state.advanced.clear();
    assert_eq!(selected(&state), Some(FilterId::All));
    library.activate(&mut state, id).unwrap();
    assert_eq!(state.text, "ext:pdf;epub other");
    library.edit(Edit::MoveFilter(id, 0)).unwrap();
    assert_eq!(library.filter_with_expression("ext:pdf;epub"), Some(0));
    library.edit(Edit::DeleteFilter(id)).unwrap();
    assert_eq!(library.selected(&state), None);
    assert_eq!(library.filter_with_expression("ext:epub;pdf"), None);
}

#[test]
fn only_committed_edits_follow_the_live_filter_and_history_does_not_animate_the_sidebar() {
    let home = tempfile::tempdir().unwrap();
    let mut store = Store::open(home.path());
    let mut live = query("Aurora");
    live.options.directories = Some(false);
    let f = store
        .data()
        .filters()
        .iter()
        .find(|f| f.preset == Some(Cleanup::Hogs))
        .unwrap()
        .clone();
    let id = f.id;
    store.data().activate(&mut live, id).unwrap();
    assert_eq!(live.effective_options().directories, None);
    let original = live.clone();
    store.apply(add("Saved", live.clone())).unwrap();
    store.apply(Edit::Record(live.clone())).unwrap();
    assert_eq!(store.data().filter_revision(), 0);
    let mut edit = f;
    edit.expression = "folder:".into();
    assert!(matches!(
        store.apply_linked(Edit::UpdateFilter(edit.clone()), &mut live),
        Err(EditError::DuplicateFilter)
    ));
    assert_eq!(original, live);
    edit.expression = "folder: Aurora".into();
    edit.name = "Projects".into();
    edit.preset = None;
    live.options.directories = Some(false);
    assert!(
        store
            .apply_linked(Edit::UpdateFilter(edit.clone()), &mut live)
            .unwrap()
    );
    assert_eq!(store.data().filter_revision(), 1);
    assert_eq!(live.expression(), "folder: Aurora");
    assert_eq!(live.filter.as_ref().unwrap().preset, Some(Cleanup::Hogs));
    assert_eq!(
        live.filter.as_ref().unwrap().original_expression(),
        Some(original.expression().as_ref())
    );
    assert_eq!(live.effective_options().directories, None);
    assert_eq!(store.data().selected(&live), live.filter.as_ref());
    assert_eq!(store.data().selected(&original), None);
    let mut stale = original.clone();
    edit.expression = "file: size:>2mb".into();
    assert!(
        !store
            .apply_linked(Edit::UpdateFilter(edit), &mut stale)
            .unwrap()
    );
    assert_eq!(stale, original);
    store.data().activate(&mut live, id).unwrap();
    assert_eq!(live.effective_options().directories, Some(false));
    assert!(
        store
            .apply_linked(Edit::DeleteFilter(id), &mut live)
            .unwrap()
    );
    assert!(live.filter.is_none());
    assert_eq!(live.text, "Aurora");
    let reopened = Store::open(home.path());
    assert_eq!(reopened.data().bookmarks()[0].state, original);
    assert_eq!(reopened.data().history(), std::slice::from_ref(&original));
    assert_eq!(reopened.data().status(&original), FilterStatus::Deleted);
    assert_eq!(reopened.data().selected(&original), None);
}

#[test]
fn old_readers_get_the_effective_kind_and_new_readers_restore_the_toolbar_mode() {
    let mut lib = Library::default();
    for (expression, initial) in [("folder: *.bundle", false), ("file: ext:psd", true)] {
        lib.edit(filter(expression, expression)).unwrap();
        let mut state = query("Project");
        state.options.directories = Some(initial);
        lib.activate(&mut state, lib.filters().last().unwrap().id)
            .unwrap();
        for extra in ["", "dm:last7d"] {
            state.advanced = extra.into();
            let saved = serde_json::to_value(&state).unwrap();
            assert!(saved["options"]["directories"].is_null());
            assert_eq!(saved["suspended_mode"], initial);
            assert_eq!(saved["filter"]["expression"], state.expression().as_ref());
            let mut restored: SearchState = serde_json::from_value(saved).unwrap();
            assert_eq!(restored, state);
            assert_eq!(restored.effective_options().directories, None);
            lib.activate(&mut restored, FilterId::All).unwrap();
            assert_eq!(restored.effective_options().directories, Some(initial));
        }
    }
}

#[test]
fn sidebar_raw_and_visual_searches_share_bookmarks_without_merging_modes() {
    let mut lib = Library::default();
    let expression = "ext:mp4;mov size:>4mb";
    lib.edit(filter("Films", expression)).unwrap();
    let mut named = query("");
    let id = lib.filters().last().unwrap().id;
    lib.activate(&mut named, id).unwrap();
    let visual = SearchState {
        advanced: expression.into(),
        ..SearchState::default()
    };
    let raw = query(expression);
    assert_eq!(named.library_key(), visual.library_key());
    assert_eq!(raw.library_key(), visual.library_key());
    for s in [named.clone(), visual.clone(), raw.clone()] {
        lib.edit(add("Movie", s.clone())).unwrap();
        lib.edit(Edit::Record(s)).unwrap();
    }
    assert_eq!(lib.history(), std::slice::from_ref(&raw));
    assert_eq!(lib.bookmarks().len(), 1);
    assert_eq!(lib.bookmarks()[0].state, named);
    let mut exact = raw;
    exact.options.regex = true;
    assert_ne!(exact.library_key(), named.library_key());
    let mut folders = query("");
    folders.options.directories = Some(false);
    lib.activate(&mut folders, FilterId::Folders).unwrap();
    let mut mixed = folders.clone();
    mixed.filter = None;
    mixed.advanced = "folder:".into();
    assert_ne!(folders.library_key(), mixed.library_key());
}

#[test]
fn reapplying_does_not_consume_another_expression_or_a_branch_of_an_alternative() {
    let mut lib = Library::default();
    let filter_text = r#"(ext:pdf | ext:txt) !hidden: size:>500mb path:"work file""#;
    lib.edit(filter("Reports", filter_text)).unwrap();
    let last = lib.filters().last().unwrap();
    for keep in [
        "hidden:",
        "ext:pdf",
        "size:>500mb !hidden:",
        "size:>5mb",
        r#"path:"work  file""#,
        "ext:raw | !hidden:",
    ] {
        let mut state = SearchState {
            advanced: keep.into(),
            ..query("report")
        };
        lib.activate(&mut state, last.id).unwrap();
        assert_eq!(state.advanced, keep);
        assert_eq!(state.text, "report");
    }
    for residual in ["!hidden: size:>500mb", r#"path:"work file""#, "!hidden:"] {
        let mut state = SearchState {
            advanced: residual.into(),
            ..query("report")
        };
        lib.activate(&mut state, last.id).unwrap();
        assert_eq!(state.expression(), filter_text);
        assert_eq!(state.text, "report");
    }
}
