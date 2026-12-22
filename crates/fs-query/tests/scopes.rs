#![forbid(unsafe_code)]
use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone};
use fs_index::{
    EntryFlags as F, EntryId as Id, Metadata, Volume, VolumeId, VolumeIndex,
    sort::{SortColumn, SortOrder},
};
use fs_query::{
    SearchSort,
    executor::{Domain, Generation, Matches, Search},
    parser::{Input, Options, combined_at},
    time::{LocalTimeSource, TimeSource},
};
use std::{cell::Cell, time::Duration};

type Test = Result<(), Box<dyn std::error::Error>>;
fn make() -> VolumeIndex {
    let mut index = VolumeIndex::new(
        Volume {
            id: VolumeId(1),
            mount: "/test".into(),
            uuid: "test".into(),
            name: "test".into(),
        },
        Metadata::default(),
    )
    .unwrap();
    for (parent, name, dir) in [
        (0, "box", true),
        (0, "box2", true),
        (1, "same", true),
        (2, "same", true),
        (1, "a.PDF", false),
        (3, "a.pdf", false),
        (4, "a.pdf", false),
        (3, "b.docx", false),
        (1, "b.txt", false),
        (1, ".hidden", false),
        (1, "unknown.zzz", false),
        (1, "My.APP", true),
        (1, "fake.app.tmp", true),
        (1, "a.app", false),
    ] {
        index
            .insert(
                Id(parent),
                name.as_bytes(),
                Metadata {
                    inode: index.count() as u64 + 1,
                    flags: if dir { F::IS_DIR } else { F::empty() },
                    logical: 2_000_000_000,
                    ..Metadata::default()
                },
            )
            .unwrap();
    }
    index
}
fn hits(
    search: &mut Search,
    v: &VolumeIndex,
    d: Domain,
    text: &str,
    filter: &str,
    options: Options,
    ext: Option<&[u8]>,
) -> Vec<u32> {
    let query = combined_at(text, options, filter, ext, &LocalTimeSource).unwrap();
    let generation = Generation::default();
    let matches = search
        .run_in(
            v,
            &query,
            SearchSort::Relevance,
            &generation,
            generation.next(),
            d,
        )
        .unwrap();
    let mut ids: Vec<_> = match matches {
        Matches::Cached(r) => (0..r.len()).map(|i| r.at(i).0).collect(),
        Matches::Filtered(ids) | Matches::Scored { ids, .. } => ids.iter().map(|id| id.0).collect(),
    };
    ids.sort_unstable();
    ids
}
#[test]
fn adjacent_roots_boolean_filters_options_and_extension_bytes() {
    let mut search = Search::default();
    let v = make();
    let d = Domain::Descendants(Id(1));
    let default = Options::default();
    let run = |search: &mut Search, text: &str, filter: &str| {
        hits(search, &v, d, text, filter, default, None)
    };
    assert_eq!(run(&mut search, "a | b", "ext:pdf;docx"), [5, 6, 8]);
    assert_eq!(
        run(&mut search, "a | !b", "!ext:txt (ext:pdf | ext:zzz)"),
        [5, 6, 11]
    );
    assert_eq!(
        run(&mut search, "", "file: size:>1gb"),
        [5, 6, 8, 9, 10, 11, 14]
    );
    assert_eq!(run(&mut search, "", "folder: *.app"), [12]);
    assert_eq!(run(&mut search, "path:/test/box/same/", "file:"), [6, 8]);
    assert_eq!(run(&mut search, "", "dup:name"), [5, 6]);
    assert_eq!(
        run(
            &mut search,
            "regex:^a | regex:^b",
            "regex:pdf$ | regex:docx$"
        ),
        [5, 6, 8]
    );
    assert_eq!(run(&mut search, r#""a.pdf""#, "!folder:"), [5, 6]);
    assert_eq!(hits(&mut search, &v, d, "", "", default, Some(b"")), [10]);
    assert_eq!(
        hits(
            &mut search,
            &v,
            d,
            "^a[.]",
            "ext:pdf",
            Options {
                regex: true,
                ..default
            },
            None
        ),
        [5, 6]
    );
    assert_eq!(
        hits(
            &mut search,
            &v,
            d,
            "PDF",
            "ext:pdf",
            Options {
                case: true,
                ..default
            },
            None
        ),
        [5]
    );
    assert_eq!(
        combined_at("a", default, "bad:", None, &LocalTimeSource)
            .unwrap_err()
            .input,
        Input::Filter
    );
}
#[test]
fn alternating_scope_and_input_match_parent_chain_oracle_after_mutations() -> Test {
    let mut search = Search::default();
    let mut v = make();
    let generation = Generation::default();
    for step in 0..5 {
        for domain in [
            Domain::Children(Id(1)),
            Domain::Descendants(Id(1)),
            Domain::Descendants(Id::ROOT),
            Domain::Children(Id(12)),
            Domain::Exact(Id(7)),
            Domain::Volume,
        ] {
            for term in ["", "a", "a.", "a.p", "a", "same", ""] {
                let query = combined_at(term, Options::default(), "", None, &LocalTimeSource)?;
                let sort = SearchSort::Column(SortColumn::Name, SortOrder::Asc);
                let matches =
                    search.run_in(&v, &query, sort, &generation, generation.next(), domain)?;
                let got = match matches {
                    Matches::Cached(r) => (0..r.len()).map(|i| r.at(i)).collect(),
                    Matches::Filtered(ids) => ids.to_vec(),
                    Matches::Scored { .. } => unreachable!(),
                };
                let mut reference: Vec<_> = v
                    .ids()
                    .filter(|&id| {
                        let mut parent = v.parent(id);
                        let included = match domain {
                            Domain::Volume => true,
                            Domain::Children(root) => parent == root,
                            Domain::Exact(target) => target == id,
                            Domain::Descendants(root) => {
                                while parent != Id::NONE && parent != root {
                                    parent = v.parent(parent);
                                }
                                parent == root
                            }
                        };
                        included && String::from_utf8_lossy(v.lower(id)).contains(term)
                    })
                    .collect();
                v.sort_ids(&mut reference, SortColumn::Name);
                assert_eq!(got, reference, "{domain:?} {term:?}");
            }
        }
        match step {
            0 => v.move_entry(Id(3), Id(2), b"renamed")?,
            1 => v.remove(Id(5)),
            2 => {
                v.insert(Id(1), b"a.pdf", Metadata::default())?;
            }
            _ => v = make(),
        }
    }
    let query = combined_at("", Options::default(), "", None, &LocalTimeSource)?;
    let stale = generation.next();
    generation.next();
    assert!(
        search
            .run_in(
                &v,
                &query,
                SearchSort::Relevance,
                &generation,
                stale,
                Domain::Children(Id(1))
            )
            .is_err()
    );
    Ok(())
}
struct Clock(Cell<u32>);
impl TimeSource for Clock {
    fn now(&self) -> DateTime<FixedOffset> {
        self.0.set(self.0.get() + 1);
        FixedOffset::east_opt(0)
            .unwrap()
            .timestamp_opt(1_800_000_000, 0)
            .unwrap()
    }
    fn day_start(&self, date: NaiveDate) -> Option<i64> {
        Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp())
    }
}
#[test]
fn combined_terms_use_one_clock_and_earliest_deadline() -> Test {
    let clock = Clock(Cell::new(0));
    let query = combined_at("dm:last1h", Options::default(), "dc:last5min", None, &clock)?;
    assert_eq!(clock.0.get(), 1);
    assert_eq!(query.initial_refresh_delay(), Some(Duration::from_secs(5)));
    Ok(())
}

#[test]
fn empty_toolbar_uses_the_direct_filter_plan_and_keeps_error_offsets() -> Test {
    use fs_query::parser::{TypoMode, parse_with_at};
    for directories in [None, Some(false), Some(true)] {
        let raw_modes = Options {
            case: true,
            regex: true,
            fuzzy: true,
            typo: TypoMode::Edit1,
            directories,
        };
        let neutral = Options {
            directories,
            ..Options::default()
        };
        for source in [
            "ext:mp4;mov;mkv size:>500mb",
            "foo | bar",
            "typo:Report",
            r#"regex:"^IMG_(a|b)" !hidden:"#,
            "  ",
            "!folder:",
        ] {
            let expected = parse_with_at(source, neutral, &LocalTimeSource)?;
            assert_eq!(
                combined_at("", raw_modes, source, None, &LocalTimeSource)?,
                expected,
                "{source}"
            );
        }
        let invalid = "文档 size:1..0";
        let bad = combined_at("", raw_modes, invalid, None, &LocalTimeSource).unwrap_err();
        assert_eq!(bad.input, Input::Filter);
        assert_eq!(
            bad.error,
            parse_with_at(invalid, neutral, &LocalTimeSource).unwrap_err()
        );
    }
    Ok(())
}
