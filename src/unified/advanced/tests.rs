use super::{Document, Draft, Field, Join, Media, Op, Part, Rule, Unit, extensions};
use crate::unified::{Definition, Edit, FilterId, Scope, SearchState, Store};
use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone};
use fs_query::parser::{self, Options, TypoMode};
use fs_query::time::TimeSource;

struct Clock;
impl TimeSource for Clock {
    fn now(&self) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339("2026-12-19T23:59:58+08:00").unwrap()
    }
    fn day_start(&self, d: NaiveDate) -> Option<i64> {
        self.now()
            .offset()
            .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
            .single()
            .map(|d| d.timestamp())
    }
}

fn same(before: &str, after: &str) {
    for fuzzy in [true, false] {
        for typo in [TypoMode::Off, TypoMode::Edit1] {
            let opts = Options {
                fuzzy,
                typo,
                ..Options::default()
            };
            assert_eq!(
                parser::parse_with_at(before, opts, &Clock).unwrap(),
                parser::parse_with_at(after, opts, &Clock).unwrap(),
                "{before} -> {after}"
            );
        }
    }
}
#[test]
fn untouched_text_is_byte_identical_and_editing_one_term_keeps_siblings() {
    for text in [
        " (EXT:pdf;Docx | !file:)  \t",
        r"!(ext:mp4;mov | (size:1.03GiB..4tb !dm:last7d))",
        r#""a b" "a\"b" path:"z |  a" "你好" "ext:doc""#,
        r#"regex:"^(a|b)\s+(\d{2})$" ww:Paris case:"(Report).txt""#,
        r"!!hidden: !(!(file: | dir:) | link:) !trashed: dataless:",
        "dup:size | (dup:name !folder: dc:unknown)",
        "depth:0..3 type:mp4,mov disk:>=1.2TiB modified:past7days date:lastweek",
        "mtime:>=2020/04/03 birthtime:thismonth created:2024-02..2024-06",
        "dm:today..today dm:past90min dc:last12h dm:3weeks dc:2mo dm:1y",
        "file: !path:Build parent:src/目录 *.log REPORT* a[0-9]? !typo:aple",
        "a | b c | !d",
        " ",
    ] {
        let mut doc = Document::parse(text, &mut 0).unwrap_or_else(|err| panic!("{text}: {err}"));
        assert_eq!(doc.expression().unwrap(), text);
        if text.trim().is_empty() {
            continue;
        }
        let mut next = 0;
        doc = Document::parse(&format!("({text}) size:>2kb"), &mut next).unwrap();
        let id = doc.root.children()[1].id;
        let Part::Test(test) = &mut doc.root.find_mut(id).unwrap().part else {
            panic!()
        };
        test.value = "3".into();
        same(&format!("({text}) size:>3kb"), &doc.expression().unwrap());
    }
}
#[test]
fn generated_combinations_round_trip_with_operator_precedence() {
    let terms = [
        "ext:png;JPG",
        "dm:past3days",
        "!size:10mb..1gb",
        "!hidden:",
        "a*",
        r#"regex:"^文(档|件).*$""#,
        r#""x | y""#,
        "dc:unknown",
        "folder:",
        "depth:<10",
        "case:File",
        "file:",
        "dup:size",
    ];
    for (i, l) in terms.iter().enumerate() {
        for (j, r) in terms.iter().enumerate() {
            for text in [
                format!("!({l} | {r}) {} ", terms[(i + j) % terms.len()]),
                format!("{l} | {r} size:>10.25mb"),
            ] {
                let mut doc = Document::parse(&text, &mut 0).unwrap();
                // Force emission through the structural writer, including all operators.
                let out = doc.render(&doc.root, true).unwrap();
                same(&text, &out);
                doc.root.negative = !doc.root.negative;
                same(&format!("!({text})"), &doc.expression().unwrap());
            }
        }
    }
}
#[test]
fn structured_size_time_and_multivalue_operators() {
    let (mut doc, mut next) = (Draft::search(&SearchState::default(), &mut 0), 100);
    let group = doc.document.root.id;
    for (field, op, value) in [
        (Field::Ext, Op::Is, ".mp4,mov;MKV,MP4"),
        (Field::Size, Op::Greater, "500"),
        (Field::Modified, Op::Recent, "7"),
    ] {
        let id = doc.add(group, Some(field), &mut next);
        let Part::Test(r) = &mut doc.document.root.find_mut(id).unwrap().part else {
            panic!()
        };
        r.change_op(op);
        value.clone_into(&mut r.value);
    }
    let result = doc.validate().unwrap();
    assert_eq!(result.expression, "ext:mp4;mov;MKV size:>500mb dm:last7d");
    assert!(!result.conflict);
    let restored = Draft::search(&result.state, &mut next);
    assert_eq!(restored.chips().len(), 3);
    assert_eq!(restored.validate().unwrap().state, result.state);
    let mut r = Rule::new(Field::Alloc);
    r.change_op(Op::Between);
    r.value = "0.125".into();
    r.unit = Unit::Gb;
    r.end = "2".into();
    r.end_unit = Unit::Tb;
    assert_eq!(r.encode().unwrap(), "alloc:0.125gb..2tb");
    r.end = "0".into();
    assert!(r.encode().is_err());
    for bad in [
        "1 | folder:",
        "-3",
        "2..1",
        "1024mb",
        "18446744073709551616",
        "NaN",
    ] {
        bad.clone_into(&mut r.value);
        assert!(r.encode().is_err());
    }
    assert_eq!(
        extensions(".PDF;pdf,png，Façade;fac\u{327}ade;.png"),
        ["PDF", "png", "Façade"]
    );
    let mut kind = Rule::new(Field::Category);
    kind.media = vec![Media::Video, Media::Audio];
    let text = kind.encode().unwrap();
    let back = Document::parse(&text, &mut 0).unwrap();
    let Part::Test(restored_rule) = &back.root.children()[0].part else {
        panic!()
    };
    assert_eq!(restored_rule.field, Field::Category);
    assert_eq!(restored_rule.media, kind.media);
}
#[test]
fn raw_group_and_operator_characters_cannot_escape_boundaries() {
    let mut d = Draft::filter("ext:pdf", &mut 10);
    let root = d.document.root.id;
    let id = d.add(root, Some(Field::Raw), &mut 40);
    let Part::Test(r) = &mut d.document.root.find_mut(id).unwrap().part else {
        panic!()
    };
    r.value = "abc | xyz".into();
    same("ext:pdf (abc | xyz)", &d.validate().unwrap().expression);
    for text in [
        r#" !ok"| folder: ("yes"#,
        "x | y",
        r"ends \\",
        "父目录 (test)",
    ] {
        let mut name = Rule::new(Field::Name);
        name.value = text.to_owned();
        let fs_query::parser::Syntax::Term { value, .. } =
            parser::syntax(&name.encode().unwrap()).unwrap()
        else {
            panic!()
        };
        assert_eq!(value, text);
    }
    let mut n = 100;
    let id = d.add(root, None, &mut n);
    assert!(d.validate().is_err());
    d.remove(id);
    assert!(d.validate().is_ok());
    d.reset(&mut n);
    assert!(d.validate().is_err());
}
#[test]
fn raw_toolbar_modes_and_library_filters_stay_separate() {
    for (regex, case, original) in [
        (true, false, "foo|bar"),
        (true, true, "X([ab])"),
        (false, true, "size:>=42"),
    ] {
        let mut state = SearchState {
            text: original.into(),
            advanced: "ext:pdf | ext:md".into(),
            filter: Some(Definition {
                preset: None,
                id: FilterId::Custom(3),
                name: "old".into(),
                expression: "file: !empty:".into(),
            }),
            ..Default::default()
        };
        state.options.regex = regex;
        state.options.case = case;
        let d = Draft::search(&state, &mut 0);
        assert_eq!(d.validate().unwrap().state, state);
        assert_eq!(state.expression(), "(file: !empty:) (ext:pdf | ext:md)");
        assert!(matches!(d.document.root.part, Part::Group(Join::Any, _)));
        let raw = serde_json::to_value(&state).unwrap();
        let mut downgraded = raw.clone();
        downgraded.as_object_mut().unwrap().remove("visual");
        let legacy: SearchState = serde_json::from_value(downgraded).unwrap();
        assert_eq!(legacy.text, state.text);
        assert_eq!(legacy.expression(), state.expression());
        assert_eq!(serde_json::from_value::<SearchState>(raw).unwrap(), state);
    }
}
#[test]
fn legacy_search_library_load_dedup_and_reload() {
    let home = tempfile::tempdir().unwrap();
    let path = home
        .path()
        .join("Library/Application Support/Folira/search.json");
    let old=br#"{"version":1,"next":3,"filters":[{"id":"All","name":"All","expression":""},{"id":{"Custom":1},"name":"old","expression":"Ext:mp3"}],"bookmarks":[{"id":2,"name":"legacy","state":{"text":"dm:last7d ext:mp4"}}],"history":[{"text":"report"}]}"#;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, old).unwrap();
    let mut store = Store::open(home.path());
    assert!(store.recovery.is_none());
    let state = store.data().bookmark(2).unwrap();
    assert_eq!(
        Draft::search(state, &mut 0).validate().unwrap().state,
        *state
    );
    assert_eq!(std::fs::read(&path).unwrap(), old);
    let visual = SearchState {
        advanced: "ext:pdf size:>1mb".into(),
        scope: Scope::Global,
        ..Default::default()
    };
    for name in ["Large", "Again"] {
        store
            .apply(Edit::CreateBookmark {
                name: name.into(),
                state: visual.clone(),
            })
            .unwrap();
        store.record_query(&visual).unwrap();
    }
    let opened = Store::open(home.path());
    assert!(opened.recovery.is_none());
    assert_eq!(opened.data().bookmarks().len(), 2);
    assert_eq!(
        opened.data().history(),
        [
            visual,
            SearchState {
                text: "report".into(),
                ..Default::default()
            }
        ]
    );
}
#[test]
fn conflicts_are_scoped_to_conjunctions() {
    for (text, expected) in [
        ("file: folder:", true),
        ("hidden: !hidden:", true),
        ("size:>1gb size:<32mb", true),
        ("!hidden: | hidden:", false),
        ("ext:pdf !ext:pdf", true),
        ("ext:jpg;pdf ext:HEIC", true),
        ("ext:pdf;png ext:png !ext:jpg", false),
        ("!ext:jpg;png ext:png", true),
        ("ext:png (ext:jpg | file:)", false),
        ("dc:unknown dc:today", true),
        ("dc:>=2020 !dc:unknown", false),
        ("dc:2025 dc:unknown", true),
        ("folder: | file:", false),
        ("size:1kb..3kb alloc:>2gb", false),
    ] {
        assert_eq!(
            Draft::filter(text, &mut 0).validate().unwrap().conflict,
            expected
        );
    }
}

#[test]
fn very_large_or_deep_queries_are_lossless_and_remain_editable() {
    let many = vec!["ext:pdf"; 1_200].join(" ");
    for input in [many, format!("{}file:", "!".repeat(60))] {
        let mut next = 1;
        let mut d = Draft::filter(&input, &mut next);
        assert_eq!(d.document.root.count(), 1);
        let Part::Test(rule) = &d.document.root.children()[0].part else {
            panic!()
        };
        assert_eq!(rule.field, Field::Raw);
        assert_eq!(&rule.value, &input);
        assert_eq!(d.validate().unwrap().expression, input);
        let new = d.add(d.document.root.id, Some(Field::Hidden), &mut next);
        let out = d.validate().unwrap().expression;
        same(&format!("({input}) hidden:"), &out);
        d.remove(new);
        assert_eq!(d.validate().unwrap().expression, input);
    }
    for invalid in [
        "!".repeat(64) + "file:",
        "a(!b)".into(),
        "foo) | (bar".into(),
        "dm:2025-02-29".into(),
        "size:1.2.3kb".into(),
        "empty:0".into(),
        "a |".into(),
        "ext:mp4;;mov".into(),
    ] {
        let mut draft = Draft::filter(&invalid, &mut 1);
        draft.state.filter = Some(Definition {
            preset: None,
            id: FilterId::Custom(3),
            name: "pdf".into(),
            expression: "ext:pdf".into(),
        });
        assert!(draft.validate().is_err(), "{invalid}");
        assert_eq!(draft.document.original(), invalid);
    }
}

#[test]
fn downgrade_and_edit_never_reactivate_stale_conditions() {
    let state = SearchState {
        advanced: "ext:mp4 size:>512mb".into(),
        ..Default::default()
    };
    let mut old = serde_json::to_value(&state).unwrap();
    old.as_object_mut().unwrap().remove("visual");
    assert_eq!(serde_json::from_value::<SearchState>(old).unwrap(), state);
    let mut changed = serde_json::to_value(&state).unwrap();
    changed["filter"]["expression"] = serde_json::json!("ext:png");
    let back = serde_json::from_value::<SearchState>(changed).unwrap();
    assert_eq!(back.expression(), "ext:png");
    assert_eq!(back.advanced, "");

    let mut reset = serde_json::to_value(&state).unwrap();
    reset["filter"] = serde_json::Value::Null;
    assert_eq!(
        serde_json::from_value::<SearchState>(reset).unwrap(),
        SearchState::default()
    );
    let original = SearchState {
        text: "Report".into(),
        ..Default::default()
    };
    let encoded = serde_json::to_value(&original).unwrap();
    assert!(encoded.get("visual").is_none());
    assert!(encoded.get("advanced").is_none());
    assert_eq!(
        serde_json::from_value::<SearchState>(encoded).unwrap(),
        original
    );
}

#[test]
fn hand_typed_and_visual_conditions_share_history_but_preserve_mode_boundaries() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = Store::open(tmp.path());
    for source in [
        "ext:MP4,mov;MKV size:>500mb dm:last7d",
        "clip ext:pdf",
        "!(ext:pdf | hidden:)",
    ] {
        let text = SearchState {
            text: source.into(),
            ..Default::default()
        };
        let draft = Draft::search(&text, &mut 1);
        let projected = draft.applied(&draft.validate().unwrap());
        assert!(!projected.advanced.is_empty(), "{source}");
        assert_eq!(text.library_key(), projected.library_key());
        store.record_query(&text).unwrap();
        store.record_query(&projected).unwrap();
        store
            .apply(Edit::CreateBookmark {
                name: source.into(),
                state: projected,
            })
            .unwrap();
        assert!(store.data().saved_search(&text).is_some());
    }
    let reopened = Store::open(tmp.path());
    assert_eq!(reopened.data().history().len(), 3);
    assert_eq!(reopened.data().bookmarks().len(), 3);

    let mut independent = SearchState {
        text: "a | b".into(),
        advanced: "ext:png".into(),
        ..Default::default()
    };
    let raw = SearchState {
        text: "a | b ext:png".into(),
        ..Default::default()
    };
    assert_ne!(independent.library_key(), raw.library_key());
    independent.text.clear();
    for options in [
        Options {
            regex: true,
            ..Default::default()
        },
        Options {
            case: true,
            ..Default::default()
        },
        Options {
            fuzzy: true,
            ..Default::default()
        },
        Options {
            typo: TypoMode::Edit1,
            ..Default::default()
        },
    ] {
        independent.options = options;
        independent.advanced = "Report".into();
        let text = SearchState {
            text: "Report".into(),
            options,
            ..Default::default()
        };
        assert_ne!(text.library_key(), independent.library_key());
    }
}

#[test]
fn editing_one_clause_preserves_legacy_spellings_and_delimiter_semantics() {
    for word in [
        r#"ext:"a，b""#,
        r#"ext:"x; y""#,
        "size:empty",
        r#"ext:"a；b""#,
    ] {
        let mut next = 1;
        let mut draft = Draft::filter(word, &mut next);
        let Part::Test(rule) = &draft.chips()[0].part else {
            panic!()
        };
        assert_eq!(rule.field, Field::Raw);
        draft.add(draft.document.root.id, Some(Field::Trashed), &mut next);
        assert_eq!(
            draft.validate().unwrap().expression,
            format!("{word} trashed:")
        );
    }
    for input in [
        r#"name|"v2""#,
        r#"prefix"quote \" x"end"#,
        "  EXT:jpg;png   !empty:  ",
    ] {
        assert_eq!(
            Draft::filter(input, &mut 1).validate().unwrap().expression,
            input
        );
    }
}

#[test]
fn literal_wildcards_backslashes_and_paths_round_trip_as_the_same_operator() {
    for (field, op, src) in [
        (Field::Name, Op::Prefix, r#"a"*\[?]\\"#),
        (Field::Name, Op::Suffix, "?*|.png"),
        (Field::Name, Op::Contains, "*"),
        (Field::Name, Op::Contains, "[abc]"),
        (Field::Name, Op::Phrase, "my file [abc]*"),
        (Field::Path, Op::Contains, r"/Users/Test ?/file\a"),
        (Field::Case, Op::Contains, "?"),
        (Field::Parent, Op::Contains, "*"),
        (Field::Name, Op::Glob, "invoice-20[12]?*.pdf"),
        (Field::Name, Op::Glob, "*ab*"),
    ] {
        let mut r = Rule::new(field);
        r.change_op(op);
        r.value = src.into();
        let encoded = r.encode().unwrap();
        let draft = Draft::filter(&encoded, &mut 1);
        let Part::Test(restored) = &draft.chips()[0].part else {
            panic!()
        };
        assert_eq!(restored.field, field, "{encoded}");
        assert_eq!(
            (restored.op, restored.value.as_str()),
            (op, src),
            "{encoded}"
        );
        assert_eq!(restored.encode().unwrap(), encoded);
    }
}

#[test]
fn newly_entered_keywords_follow_toolbar_matching_and_qualified_fields_deduplicate() {
    for (fuzzy, typo) in [
        (true, TypoMode::Off),
        (false, TypoMode::Edit1),
        (true, TypoMode::Edit1),
    ] {
        let empty = SearchState {
            options: Options {
                fuzzy,
                typo,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut next = 1;
        let mut draft = Draft::search(&empty, &mut next);
        for source in [
            "fabufangan ext:pdf",
            "typo:Clip size:>5mb",
            "ext:jpg size:>500mb dm:last7d",
            "a | typo:test",
            "(foo | bar) !hidden:",
        ] {
            draft.document = Document::parse(source, &mut next).unwrap();
            let applied = draft.applied(&draft.validate().unwrap());
            let typed = SearchState {
                text: source.into(),
                ..empty.clone()
            };
            assert_eq!(typed.library_key(), applied.library_key(), "{source}");
            if !source.starts_with("ext:") {
                assert!(!applied.text.is_empty(), "{source}");
            }
            draft.reset(&mut next);
        }
        let visual = SearchState {
            advanced: "typo:Clip".into(),
            ..empty.clone()
        };
        let typed = SearchState {
            text: "typo:Clip".into(),
            ..empty
        };
        assert_ne!(typed.library_key(), visual.library_key());
    }
}

#[test]
fn every_smart_filter_roundtrips_and_removing_conditions_detaches_only_this_search() {
    let home = tempfile::tempdir().unwrap();
    let mut store = Store::open(home.path());
    store
        .apply(Edit::CreateFilter {
            name: "Large videos".into(),
            expression: "ext:mov;mp4 size:>500mb dm:last7d".into(),
        })
        .unwrap();
    let lib = store.data();
    for f in &lib.filters()[1..] {
        for regex in [false, true] {
            let mut state = SearchState {
                text: if regex { "^[ABC]" } else { "Aurora" }.into(),
                options: Options {
                    regex,
                    directories: Some(false),
                    ..Options::default()
                },
                sort: fs_query::SearchSort::Relevance,
                ..SearchState::default()
            };
            lib.activate(&mut state, f.id).unwrap();
            let draft = Draft::search(&state, &mut 1);
            assert_eq!(draft.document.original(), f.expression);
            let valid = draft.validate().unwrap();
            assert_eq!(valid.expression, f.expression);
            assert_eq!(draft.applied(&valid), state);
            let mut local = state.clone();
            let first = draft.chips()[0].id;
            local.remove_condition(first).unwrap();
            assert!(local.filter.is_none());
            assert_eq!(local.text, state.text);
            assert_eq!(local.sort, state.sort);
            assert_eq!(local.options.regex, regex);
            assert_eq!(local.conditions().is_empty(), draft.chips().len() == 1);
            assert_eq!(lib.definition(f.id), Some(f));
            if f.is_custom() {
                assert_eq!(local.advanced, "size:>500mb dm:last7d");
                assert_eq!(lib.selected(&local).unwrap().id, FilterId::All);
                lib.activate(&mut local, f.id).unwrap();
                assert_eq!(local, state);
            }
            state.advanced = "!hidden: ext:csv".into();
            let extra = Draft::search(&state, &mut 1);
            assert_eq!(extra.document.original(), state.advanced);
            state.remove_condition(extra.chips()[1].id).unwrap();
            assert_eq!(state.advanced, "!hidden:");
            assert_eq!(state.filter.as_ref(), Some(f));
            state.clear_conditions();
            assert_eq!(state.conditions(), f.expression);
            state.clear_conditions();
            assert_eq!(state.conditions(), "");
        }
    }
}
