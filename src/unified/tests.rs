use super::*;
use fs_query::SearchSort;
use std::fs;
#[test]
fn history_filter_and_bookmark_round_trip() {
    let home = tempfile::tempdir().unwrap();
    let mut store = Store::open(home.path());
    assert_eq!(store.data().filters().len(), 13);
    let mut state = SearchState {
        text: "a | b".into(),
        sort: SearchSort::Relevance,
        ..SearchState::default()
    };
    for f in store.data().filters() {
        store.data().activate(&mut state, f.id).unwrap();
    }
    assert!(
        store
            .apply(Edit::CreateFilter {
                name: "bad".into(),
                expression: "ext:".into()
            })
            .is_err()
    );
    store
        .apply(Edit::CreateFilter {
            name: "books".into(),
            expression: "ext:pdf;docx".into(),
        })
        .unwrap();
    let f = store.data().filters().last().unwrap().clone();
    let id = f.id;
    store.apply(Edit::MoveFilter(id, 0)).unwrap();
    store.data().activate(&mut state, id).unwrap();
    store
        .apply(Edit::History {
            enabled: true,
            limit: 2,
        })
        .unwrap();
    for q in ["first", "second", "a | b", "second", "a | b"] {
        state.text = q.into();
        store.apply(Edit::Record(state.clone())).unwrap();
    }
    assert_eq!(
        store.data().history(),
        [
            state.clone(),
            SearchState {
                text: "second".into(),
                ..state.clone()
            }
        ]
    );
    for (name, query) in [("same", "a | b"), ("another", "another")] {
        store
            .apply(Edit::CreateBookmark {
                name: name.into(),
                state: SearchState {
                    text: query.into(),
                    ..state.clone()
                },
            })
            .unwrap();
    }
    let first = store.data().bookmarks()[0].id;
    let second = store.data().bookmarks()[1].id;
    assert_ne!(first, second);
    store
        .apply(Edit::RenameBookmark(first, "renamed".into()))
        .unwrap();
    store.apply(Edit::MoveBookmark(first, 1)).unwrap();
    store
        .apply(Edit::UpdateFilter(Definition {
            name: "new".into(),
            expression: "ext:txt".into(),
            ..f
        }))
        .unwrap();
    assert_eq!(store.data().status(&state), FilterStatus::Changed);
    store.apply(Edit::ResetBuiltins).unwrap();
    assert_eq!(store.data().filters().last().unwrap().id, id);
    store.apply(Edit::DeleteFilter(id)).unwrap();
    store
        .apply(Edit::History {
            enabled: false,
            limit: 1,
        })
        .unwrap();
    store.apply(Edit::Record(SearchState::default())).unwrap();
    let mut reopened = Store::open(home.path());
    assert_eq!(reopened.data().history().len(), 2);
    assert_eq!(reopened.data().bookmarks()[1].name, "renamed");
    let restored = reopened.data().bookmark(first).unwrap().clone();
    assert_eq!(restored, state);
    assert_eq!(reopened.data().status(&restored), FilterStatus::Deleted);
    assert_eq!(restored.expression(), "ext:pdf;docx");
    reopened
        .apply(Edit::UpdateBookmark(first, SearchState::default()))
        .unwrap();
    reopened.apply(Edit::DeleteBookmark(second)).unwrap();
    reopened.apply(Edit::DeleteHistory(0)).unwrap();
    reopened.apply(Edit::ClearHistory).unwrap();
    assert_eq!(Store::open(home.path()).data().history(), []);
}
#[test]
fn recovery_protects_unknown_versions_and_old_preferences() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("Library/Application Support/Folira");
    fs::create_dir_all(&dir).unwrap();
    let prefs = dir.join("preferences.json");
    let path = dir.join("search.json");
    fs::write(&prefs, "{}").unwrap();
    fs::write(&path, r#"{"history":[{}]}"#).unwrap();
    assert_eq!(
        Store::open(home.path()).data().history(),
        [SearchState::default()]
    );
    fs::write(&path, r#"{"version":99}"#).unwrap();
    let mut future = Store::open(home.path());
    assert!(matches!(future.recovery, Some(Recovery::Unsupported(99))));
    assert!(future.apply(Edit::ClearHistory).is_err());
    fs::write(&path, "truncated").unwrap();
    let mut recovered = Store::open(home.path());
    assert!(matches!(recovered.recovery, Some(Recovery::Corrupt(_))));
    recovered.apply(Edit::ResetBuiltins).unwrap();
    assert_eq!(
        fs::read_to_string(path.with_extension("json.damaged")).unwrap(),
        "truncated"
    );
    assert_eq!(fs::read_to_string(prefs).unwrap(), "{}");
}

#[test]
fn explicit_folder_filters_override_default_file_visibility_temporarily() {
    let mut state = SearchState::default();
    state.options.directories = Some(false);
    let lib = Library::default();
    for id in [FilterId::Folders, FilterId::Applications] {
        lib.activate(&mut state, id).unwrap();
        assert_eq!(state.effective_options().directories, None);
    }
    lib.activate(&mut state, FilterId::All).unwrap();
    assert_eq!(state.effective_options().directories, Some(false));
    assert_eq!(state.filter, None);
}
