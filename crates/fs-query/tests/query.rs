#![forbid(unsafe_code)]
use fs_index::{
    EntryFlags as F, EntryId as Id, Metadata, Volume, VolumeId, VolumeIndex,
    sort::{SortColumn, SortOrder},
};
use fs_query::{
    executor::{Cancelled, Generation, Matches, Search},
    parser::parse,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn fixture() -> Result<VolumeIndex> {
    let mut v = VolumeIndex::new(
        Volume {
            id: VolumeId(1),
            mount: "/Home".into(),
            name: "Home".into(),
            uuid: "id".into(),
        },
        Metadata::default(),
    )?;
    let dir = v.insert(
        Id::ROOT,
        b"Docs",
        Metadata {
            inode: 1,
            flags: F::IS_DIR,
            ..Metadata::default()
        },
    )?;
    for (p, name, inode, size, flags) in [
        (dir, "Blue Sky.TXT", 2, 1024, F::empty()),
        (Id::ROOT, "blue sky.txt", 3, 0, F::IS_DATALESS),
        (dir, "中文.jpg", 4, 1024, F::empty()),
    ] {
        v.insert(
            p,
            name.as_bytes(),
            Metadata {
                inode,
                logical: size,
                allocated: 4096,
                modified: 1_770_000_000,
                flags,
                ..Metadata::default()
            },
        )?;
    }
    Ok(v)
}
fn hits(search: &mut Search, v: &mut VolumeIndex, s: &str) -> Result<Vec<u32>> {
    let g = Generation::default();
    let mut ids: Vec<_> = match search.run(
        v,
        &parse(s)?,
        SortColumn::Name,
        SortOrder::Asc,
        &g,
        g.next(),
    )? {
        Matches::Cached(r) => (0..r.len()).map(|i| r.at(i).0).collect(),
        Matches::Filtered(xs) | Matches::Scored { ids: xs, .. } => xs.iter().map(|x| x.0).collect(),
    };
    ids.sort_unstable();
    Ok(ids)
}
#[test]
fn operators_and_narrowing() -> Result<()> {
    let mut v = fixture()?;
    let mut search = Search::default();
    for (q, want) in [
        ("", vec![0, 1, 2, 3, 4]),
        ("bl", vec![2, 3]),
        ("blue ext:txt", vec![2, 3]),
        ("blue ext:txt size:>=1kb", vec![2]),
        ("folder:", vec![0, 1]),
        ("file: !(ext:jpg | dataless:)", vec![2]),
        ("ext:TXT;jpg", vec![2, 3, 4]),
        ("file: size:empty", vec![3]),
        ("file: alloc:4k..1mb", vec![2, 4]),
        ("file: dm:2026-01..2026-06", vec![2, 3, 4]),
        ("dm:>2026-01-01 file:", vec![2, 3, 4]),
        ("/home/docs/中", vec![4]),
        ("path:docs depth:2", vec![2, 4]),
        ("parent:docs", vec![2, 4]),
        ("case:Blue", vec![2]),
        ("ww:sky", vec![2, 3]),
        ("regex:\"^blue.*txt$\"", vec![2, 3]),
        ("dup:name", vec![2, 3]),
        ("dup:size", vec![2, 4]),
        ("\"blue sky\"", vec![2, 3]),
        ("!blue", vec![0, 1, 4]),
        ("!blueberry", vec![0, 1, 2, 3, 4]),
    ] {
        assert_eq!(hits(&mut search, &mut v, q)?, want, "{q}");
        assert_eq!(hits(&mut Search::default(), &mut v, q)?, want);
    }
    hits(&mut search, &mut v, "blue")?;
    v.insert(
        Id::ROOT,
        b"bluer",
        Metadata {
            inode: 9,
            ..Metadata::default()
        },
    )?;
    assert_eq!(hits(&mut search, &mut v, "bluer")?, [5]);
    Ok(())
}
#[test]
fn invalid_input_dates_and_cancellation() -> Result<()> {
    for s in [
        "!",
        "(",
        "a |",
        "a )",
        "\"a",
        "regex:[",
        "size:1zz",
        "size:2..1",
        "dm:2026-02-30",
        "depth:65536",
        "dup:x",
        "ext:",
        "unknown:1",
    ] {
        assert!(parse(s).is_err(), "{s}");
    }
    for date in ["today", "yesterday", "last7days", "last30days", "thisyear"] {
        parse(&format!("dm:{date}"))?;
    }
    let g = Generation::default();
    let old = g.next();
    g.next();
    assert!(matches!(
        Search::default().run(
            &fixture()?,
            &parse("x")?,
            SortColumn::Name,
            SortOrder::Asc,
            &g,
            old
        ),
        Err(Cancelled)
    ));
    Ok(())
}
#[test]
fn merges_cached_and_filtered_volumes() -> Result<()> {
    use fs_query::volumes::VolumeSearch;
    let first = fixture()?;
    let mut second = VolumeIndex::new(
        Volume {
            id: VolumeId(2),
            mount: "/External".into(),
            name: "External".into(),
            uuid: "other".into(),
        },
        Metadata::default(),
    )?;
    second.insert(
        Id::ROOT,
        b"x.png",
        Metadata {
            inode: 1,
            logical: 512,
            ..Metadata::default()
        },
    )?;
    let store = fs_index::IndexStore::from([(VolumeId(1), first), (VolumeId(2), second)]);
    let mut search = VolumeSearch::default();
    let g = Generation::default();
    for q in ["", "file:"] {
        let ids: Vec<_> = search
            .run(
                &store,
                &parse(q)?,
                SortColumn::LogicalSize,
                SortOrder::Desc,
                &g,
                g.next(),
            )?
            .collect();
        let sizes: Vec<_> = ids
            .iter()
            .map(|x| store[&x.volume].logical(x.entry))
            .collect();
        assert!(sizes.is_sorted_by(|a, b| a >= b));
        assert!(sizes.contains(&512));
    }
    Ok(())
}

#[test]
fn calendar_predicates_use_local_day_boundaries() -> Result<()> {
    use chrono::{Local, TimeZone};
    let mut v = fixture()?;
    let today = Local::now().date_naive();
    for (name, day, inode) in [("now", today, 80), ("prior", today.pred_opt().unwrap(), 81)] {
        let modified = Local
            .from_local_datetime(&day.and_hms_opt(12, 0, 0).unwrap())
            .earliest()
            .unwrap()
            .timestamp();
        v.insert(
            Id::ROOT,
            name.as_bytes(),
            Metadata {
                inode,
                modified,
                ..Metadata::default()
            },
        )?;
    }
    let mut search = Search::default();
    for (date, want) in [
        ("today", vec![5]),
        ("yesterday", vec![6]),
        ("last7days", vec![5, 6]),
        ("last30days", vec![5, 6]),
    ] {
        assert_eq!(
            hits(&mut search, &mut v, &format!("(now | prior) dm:{date}"))?,
            want
        );
    }
    assert_eq!(hits(&mut search, &mut v, "now dm:thisyear")?, [5]);
    Ok(())
}

#[test]
fn desktop_modes_and_positive_highlights() -> Result<()> {
    use fs_query::parser::{Options, parse_with};
    let v = fixture()?;
    let g = Generation::default();
    let mut search = Search::default();
    let q = parse_with(
        "^Blue.*TXT$",
        Options {
            case: true,
            regex: true,
            directories: Some(false),
            fuzzy: false,
            ..Options::default()
        },
    )?;
    let Matches::Filtered(rows) =
        search.run(&v, &q, SortColumn::Name, SortOrder::Asc, &g, g.next())?
    else {
        panic!("filtered query")
    };
    assert_eq!(rows.as_slice(), [Id(2)]);
    let h = parse("中文 !jpg path:Docs")?.highlights()?;
    assert_eq!(h.ranges("中文.jpg", false), vec![0..6]);
    assert_eq!(h.ranges("/home/docs/中文.jpg", true), vec![6..10]);
    assert!(
        parse_with(
            "[",
            Options {
                regex: true,
                ..Options::default()
            }
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn disabling_regex_case_is_a_broader_query() -> Result<()> {
    use fs_query::parser::{Options, parse_with};
    let v = fixture()?;
    let g = Generation::default();
    let mut search = Search::default();
    for (case, count) in [(true, 1), (false, 2)] {
        let query = parse_with(
            "Blue",
            Options {
                case,
                regex: true,
                directories: None,
                fuzzy: false,
                ..Options::default()
            },
        )?;
        let Matches::Filtered(rows) =
            search.run(&v, &query, SortColumn::Name, SortOrder::Asc, &g, g.next())?
        else {
            panic!("filtered query")
        };
        assert_eq!(rows.len(), count);
    }
    Ok(())
}

#[test]
fn deep_multi_volume_pages_match_sequential_merge_with_ties() -> Result<()> {
    use fs_query::volumes::VolumeSearch;
    let mut store = fs_index::IndexStore::new();
    for i in 0..4u16 {
        let id = VolumeId(i);
        let mut v = VolumeIndex::new(
            Volume {
                id,
                mount: format!("/mount-{i}").into(),
                name: i.to_string(),
                uuid: i.to_string(),
            },
            Metadata::default(),
        )?;
        for j in 0..(i * 27) {
            v.insert(
                Id::ROOT,
                format!("file-{j}.{}", if j % 2 == 0 { "txt" } else { "rs" }).as_bytes(),
                Metadata {
                    inode: u64::from(j) + 1,
                    logical: u64::from(j % 7),
                    ..Metadata::default()
                },
            )?;
        }
        store.insert(id, v);
    }
    let mut search = VolumeSearch::default();
    let g = Generation::default();
    for col in [
        SortColumn::Name,
        SortColumn::Path,
        SortColumn::LogicalSize,
        SortColumn::Extension,
        SortColumn::Modified,
    ] {
        for order in [SortOrder::Asc, SortOrder::Desc] {
            for input in ["", "file: ext:txt"] {
                let query = parse(input)?;
                let rows = search.prepare(store.values(), &query, col, order, &g, g.next())?;
                let all: Vec<_> = rows.page(0..rows.len(), |id| &store[&id]).collect();
                for start in (0..=all.len()).step_by(3) {
                    let end = (start + 12).min(all.len());
                    assert_eq!(
                        rows.page(start..end, |id| &store[&id]).collect::<Vec<_>>(),
                        all[start..end]
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn bash_wildcard_globs_match_filenames_and_paths() -> Result<()> {
    use fs_query::parser::{Options, parse_with};
    let mut v = fixture()?;
    let docs = Id(1);
    let img1 = v.insert(
        docs,
        b"shot_1.png",
        Metadata {
            inode: 40,
            ..Metadata::default()
        },
    )?;
    let img2 = v.insert(
        docs,
        b"shot_2.PNG",
        Metadata {
            inode: 41,
            ..Metadata::default()
        },
    )?;
    let img10 = v.insert(
        docs,
        b"shot_10.png",
        Metadata {
            inode: 42,
            ..Metadata::default()
        },
    )?;
    let other = v.insert(
        docs,
        b"shot_a.png",
        Metadata {
            inode: 43,
            ..Metadata::default()
        },
    )?;
    let mut search = Search::default();

    assert_eq!(
        hits(&mut search, &mut v, "*.png")?,
        vec![img1.0, img2.0, img10.0, other.0]
    );
    assert_eq!(
        hits(&mut search, &mut v, "shot_?.png")?,
        vec![img1.0, img2.0, other.0]
    );
    assert_eq!(
        hits(&mut search, &mut v, "shot_[0-9].png")?,
        vec![img1.0, img2.0]
    );
    assert_eq!(hits(&mut search, &mut v, "shot_[!0-9].png")?, vec![other.0]);
    assert_eq!(
        hits(&mut search, &mut v, "Docs/shot_[0-9].png")?,
        vec![img1.0, img2.0]
    );
    assert_eq!(
        hits(&mut search, &mut v, "*.png !shot_10*")?,
        vec![img1.0, img2.0, other.0]
    );
    let g = Generation::default();
    let q = parse_with(
        "*.PNG",
        Options {
            case: true,
            regex: false,
            directories: None,
            fuzzy: false,
            ..Options::default()
        },
    )?;
    let Matches::Filtered(rows) =
        search.run(&v, &q, SortColumn::Name, SortOrder::Asc, &g, g.next())?
    else {
        panic!("expected filtered");
    };
    assert_eq!(rows.as_slice(), [img2]);

    // Wildcard highlights must cover ONLY literal matched segments (never `*`/`?`/`[...]`).
    let hl = parse("*.png")?.highlights()?;
    let name = "weed_plant_02_diff_4k.png";
    let spans: Vec<&str> = hl
        .ranges(name, false)
        .into_iter()
        .map(|r| &name[r])
        .collect();
    assert_eq!(spans, [".png"]);

    let hl = parse("weed_*_4k.png")?.highlights()?;
    let spans: Vec<&str> = hl
        .ranges(name, false)
        .into_iter()
        .map(|r| &name[r])
        .collect();
    assert_eq!(spans, ["weed_", "_4k.png"]);

    let hl = parse("shot_?.png")?.highlights()?;
    let spans: Vec<&str> = hl
        .ranges("shot_1.png", false)
        .into_iter()
        .map(|r| &"shot_1.png"[r])
        .collect();
    assert_eq!(spans, ["shot_", ".png"]);

    let hl = parse("*")?.highlights()?;
    assert_eq!(hl.ranges(name, false), [] as [std::ops::Range<usize>; 0]);
    Ok(())
}

#[test]
fn published_pages_keep_their_order_across_mutation() -> Result<()> {
    use fs_query::volumes::VolumeSearch;
    let a = fixture()?;
    let mut b = fixture()?;
    b.volume.id = VolumeId(2);
    let mut search = VolumeSearch::default();
    let generation = Generation::default();
    let query = parse("")?;
    let old = search.prepare(
        [&a, &b],
        &query,
        SortColumn::LogicalSize,
        SortOrder::Desc,
        &generation,
        generation.next(),
    )?;
    let before: Vec<_> = old
        .page(0..old.len(), |_| {
            panic!("published order must not read live keys")
        })
        .collect();
    let removed = b.children(Id::ROOT).next().unwrap();
    b.remove(removed);
    assert_eq!(
        old.page(0..old.len(), |_| panic!("stale page read a deleted slot"))
            .collect::<Vec<_>>(),
        before
    );
    let fresh = search.prepare(
        [&a, &b],
        &query,
        SortColumn::LogicalSize,
        SortOrder::Desc,
        &generation,
        generation.next(),
    )?;
    assert!(fresh.len() < old.len());
    assert!(
        fresh
            .page(0..fresh.len(), |_| &a)
            .all(|key| key.volume != b.volume.id || b.live(key.entry))
    );
    Ok(())
}

#[test]
fn narrowing_reconsiders_journal_edits_and_reused_slots() -> Result<()> {
    let mut v = fixture()?;
    let stale = v.insert(
        Id::ROOT,
        b"foo-stale",
        Metadata {
            inode: 101,
            ..Metadata::default()
        },
    )?;
    let renamed = v.insert(
        Id::ROOT,
        b"delayed-name",
        Metadata {
            inode: 102,
            ..Metadata::default()
        },
    )?;
    let mut session = Search::default();
    assert!(hits(&mut session, &mut v, "foo")?.contains(&stale.0));
    v.remove(stale);
    v.insert(
        Id::ROOT,
        b"unrelated",
        Metadata {
            inode: 103,
            ..Metadata::default()
        },
    )?;
    v.move_entry(renamed, Id::ROOT, b"foobar-rename")?;
    let inserted = v.insert(
        Id::ROOT,
        b"foobar-new",
        Metadata {
            inode: 104,
            ..Metadata::default()
        },
    )?;
    let found = hits(&mut session, &mut v, "foobar")?;
    assert_eq!(found, hits(&mut Search::default(), &mut v, "foobar")?);
    assert!(found.contains(&renamed.0));
    assert!(found.contains(&inserted.0));
    assert!(!found.contains(&stale.0));
    Ok(())
}

fn build_large_path_index(mount: &str) -> Result<VolumeIndex> {
    let vol = Volume {
        id: VolumeId(1),
        mount: mount.into(),
        uuid: "u".into(),
        name: "n".into(),
    };
    let dir_meta = |inode| Metadata {
        inode,
        flags: F::IS_DIR,
        ..Metadata::default()
    };
    let file_meta = |inode| Metadata {
        inode,
        ..Metadata::default()
    };
    let mut idx = VolumeIndex::new(vol, dir_meta(1))?;
    let src = idx.append_scanned(Id::ROOT, b"Src", dir_meta(2))?;
    let deep = idx.append_scanned(src, b"Sub", dir_meta(3))?;
    idx.append_scanned(Id::ROOT, b"main.rs", file_meta(4))?;
    idx.append_scanned(src, b"main.rs", file_meta(5))?;
    for i in 0..17_000u64 {
        let parent = if i % 3 == 0 { deep } else { src };
        let name = if i % 500 == 0 {
            format!("Main_{i}.rs")
        } else {
            format!("file_{i}.txt")
        };
        idx.append_scanned(parent, name.as_bytes(), file_meta(100 + i))?;
    }
    idx.finish_build();
    Ok(idx)
}

fn reference_path_match(idx: &VolumeIndex, id: Id, text: &str, buf: &mut Vec<u8>) -> bool {
    match text {
        "path:src/main" => {
            idx.write_path(id, true, buf);
            memchr::memmem::find(buf, b"src/main").is_some()
        }
        "path:src/" => {
            idx.write_path(id, true, buf);
            memchr::memmem::find(buf, b"src/").is_some()
        }
        "path:/main" => {
            idx.write_path(id, true, buf);
            memchr::memmem::find(buf, b"/main").is_some()
        }
        "path:sub" => {
            idx.write_path(id, true, buf);
            memchr::memmem::find(buf, b"sub").is_some()
        }
        "Src/Main*" => {
            idx.write_path(id, false, buf);
            let s = std::str::from_utf8(buf).unwrap();
            s.contains("/Src/Main") && !s[s.find("/Src/Main").unwrap() + 9..].contains('/')
        }
        "parent:src" => {
            id != Id::ROOT && {
                idx.write_path(idx.parent(id), true, buf);
                memchr::memmem::find(buf, b"src").is_some()
            }
        }
        "parent:sub" => {
            id != Id::ROOT && {
                idx.write_path(idx.parent(id), true, buf);
                memchr::memmem::find(buf, b"sub").is_some()
            }
        }
        "path:src/sub/*main*" => {
            idx.write_path(id, true, buf);
            let s = std::str::from_utf8(buf).unwrap();
            s.find("/src/sub/")
                .is_some_and(|p| !s[p + 9..].contains('/') && s[p + 9..].contains("main"))
        }
        "path:src ext:rs" => {
            idx.extension(idx.ext(id)) == b"rs" && {
                idx.write_path(id, true, buf);
                memchr::memmem::find(buf, b"src").is_some()
            }
        }
        _ => unreachable!(),
    }
}

#[test]
fn parallel_dir_path_plans_match_exhaustive_path_evaluation() -> Result<()> {
    use fs_query::parser::{Options, parse_with};
    let queries = [
        ("path:src/main", false),
        ("path:src/", false),
        ("path:/main", false),
        ("path:sub", false),
        ("Src/Main*", true),
        ("parent:src", false),
        ("parent:sub", false),
        ("path:src/sub/*main*", false),
        ("path:src ext:rs", false),
    ];
    let g = Generation::default();
    for mount in ["/", "/Volumes/Data"] {
        let idx = build_large_path_index(mount)?;
        for (text, case) in queries {
            let q = parse_with(
                text,
                Options {
                    case,
                    ..Options::default()
                },
            )?;
            let mut search = Search::default();
            let Matches::Filtered(got) =
                search.run(&idx, &q, SortColumn::Name, SortOrder::Asc, &g, g.next())?
            else {
                panic!("expected filtered for {text}");
            };
            let mut buf = Vec::new();
            let mut expected: Vec<_> = idx
                .ids()
                .filter(|&id| reference_path_match(&idx, id, text, &mut buf))
                .collect();
            let mut got_sorted: Vec<_> = got.iter().copied().collect();
            got_sorted.sort_by_key(|id| id.0);
            expected.sort_by_key(|id| id.0);
            assert_eq!(
                got_sorted, expected,
                "mismatch for mount={mount} query={text}"
            );
        }
    }
    Ok(())
}

#[test]
fn files_only_cached_view_toggles_and_updates_without_rescan() -> Result<()> {
    use fs_index::EntryFlags;
    use fs_query::parser::{Options, parse_with};
    let dir_m = |inode| Metadata {
        flags: EntryFlags::IS_DIR,
        inode,
        ..Metadata::default()
    };
    let file_m = |inode, size| Metadata {
        logical: size,
        allocated: size,
        inode,
        ..Metadata::default()
    };
    let mut idx = VolumeIndex::new(
        fs_index::Volume {
            id: fs_index::VolumeId(0),
            mount: "/".into(),
            uuid: "u".into(),
            name: "Macintosh HD".into(),
        },
        dir_m(1),
    )?;
    let dir = idx.insert(Id::ROOT, b"Docs", dir_m(2))?;
    let small = idx.insert(dir, b"small.txt", file_m(3, 100))?;
    let big = idx.insert(dir, b"big.bin", file_m(4, 5000))?;

    let g = Generation::default();
    let mut search = Search::default();
    let hide_dirs = parse_with(
        "",
        Options {
            directories: Some(false),
            ..Options::default()
        },
    )?;
    let show_all = parse_with("", Options::default())?;
    let mut run_cached = |idx: &VolumeIndex, q, order| -> Result<fs_index::sort::Rows> {
        let Matches::Cached(rows) =
            search.run(idx, q, SortColumn::AllocSize, order, &g, g.next())?
        else {
            panic!("expected cached rows");
        };
        Ok(rows)
    };

    let files_desc = run_cached(&idx, &hide_dirs, SortOrder::Desc)?;
    assert_eq!(
        (files_desc.len(), files_desc.at(0), files_desc.at(1)),
        (2, big, small)
    );
    let all_desc = run_cached(&idx, &show_all, SortOrder::Desc)?;
    assert_eq!(all_desc.len(), 4);
    let files_again = run_cached(&idx, &hide_dirs, SortOrder::Asc)?;
    assert!(std::sync::Arc::ptr_eq(
        &files_desc.shared(),
        &files_again.shared()
    ));
    assert_eq!((files_again.at(0), files_again.at(1)), (small, big));

    let _new_dir = idx.insert(Id::ROOT, b"Temp", dir_m(5))?;
    let huge = idx.insert(dir, b"huge.tar", file_m(6, 9000))?;
    let updated = run_cached(&idx, &hide_dirs, SortOrder::Desc)?;
    assert_eq!(
        (updated.len(), updated.at(0), updated.at(1), updated.at(2)),
        (3, huge, big, small)
    );
    Ok(())
}

#[test]
fn pinyin_and_word_fuzzy_search_match_and_highlight_cleanly() -> Result<()> {
    use fs_index::EntryFlags;
    use fs_query::parser::{Options, parse_with};
    let mut idx = VolumeIndex::new(
        fs_index::Volume {
            id: fs_index::VolumeId(0),
            mount: "/".into(),
            uuid: "u".into(),
            name: "Macintosh HD".into(),
        },
        Metadata {
            flags: EntryFlags::IS_DIR,
            inode: 1,
            ..Metadata::default()
        },
    )?;
    let add = |idx: &mut VolumeIndex, name: &str, inode| -> Result<Id> {
        Ok(idx.insert(
            Id::ROOT,
            name.as_bytes(),
            Metadata {
                inode,
                logical: 100,
                allocated: 100,
                ..Metadata::default()
            },
        )?)
    };
    let report = add(&mut idx, "项目报告2026.pdf", 2)?;
    let vsc = add(&mut idx, "Visual Studio Code.app", 3)?;
    let noise = add(&mut idx, "cmake_cache.rs", 4)?;

    let fuzzy_opts = Options {
        fuzzy: true,
        ..Options::default()
    };
    let g = Generation::default();
    let mut search = Search::default();
    let mut run = |text: &str, opts: Options| -> Result<Vec<Id>> {
        let q = parse_with(text, opts)?;
        let Matches::Filtered(ids) =
            search.run(&idx, &q, SortColumn::Name, SortOrder::Asc, &g, g.next())?
        else {
            panic!("expected filtered");
        };
        Ok(ids.to_vec())
    };

    assert_eq!(run("xmbg", fuzzy_opts)?, vec![report]);
    assert_eq!(run("xiangmu", fuzzy_opts)?, vec![report]);
    // Quoted literal stays exact even with fuzzy enabled.
    assert_eq!(run("\"xmbg\"", fuzzy_opts)?, Vec::<Id>::new());
    // Narrowing across 2 -> 3 chars still discovers word-boundary fuzzy match `vsc`.
    assert_eq!(run("vs", fuzzy_opts)?, Vec::<Id>::new());
    assert_eq!(run("vsc", fuzzy_opts)?, vec![vsc]);
    assert!(!run("mac", fuzzy_opts)?.contains(&noise));
    // Disabling fuzzy immediately restores strict substring matching.
    assert_eq!(run("xmbg", Options::default())?, Vec::<Id>::new());
    assert_eq!(run("vsc", Options::default())?, Vec::<Id>::new());

    let hl = parse_with("xmbg", fuzzy_opts)?.highlights()?;
    let spans = hl.ranges("项目报告2026.pdf", false);
    assert_eq!(spans, vec![0.."项目报告".len()]);
    Ok(())
}
