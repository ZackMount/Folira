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
    assert_eq!(data.next, 2);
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
    assert_eq!(clean.data().filters.len(), 9);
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
