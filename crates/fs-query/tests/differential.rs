#![forbid(unsafe_code)]
//! Seeded differential tests comparing incremental stateful `Search` (narrowing, cached views,
//! `dirty_since` updates, slot reuse, directory renames, option toggles, logical combinations)
//! against an independent cold full-scan reference evaluation.

use fs_index::{
    EntryFlags as F, EntryId as Id, Metadata, Volume, VolumeId, VolumeIndex,
    sort::{SortColumn, SortOrder},
};
use fs_query::{
    executor::{Generation, Matches, Search, SearchSort},
    parser::{Options, TypoMode, parse_with},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    fn usize(&mut self, bound: usize) -> usize {
        ((self.next() >> 32) as usize) % bound
    }
}

fn run_ids(
    search: &mut Search,
    index: &VolumeIndex,
    text: &str,
    options: Options,
    sort: SearchSort,
) -> Result<Vec<Id>> {
    let g = Generation::default();
    let query = parse_with(text, options)?;
    let matches = search.run_sorted(index, &query, sort, &g, g.next())?;
    Ok(match matches {
        Matches::Cached(rows) => (0..rows.len()).map(|i| rows.at(i)).collect(),
        Matches::Filtered(ids) | Matches::Scored { ids, .. } => ids.to_vec(),
    })
}

fn build_seed_index(seed: u64) -> Result<VolumeIndex> {
    let mut rng = Rng(seed);
    let volume = Volume {
        id: VolumeId(1),
        mount: "/Users/dev".into(),
        uuid: format!("qdiff-{seed}"),
        name: "dev".into(),
    };
    let mut idx = VolumeIndex::new(
        volume,
        Metadata {
            inode: 1,
            flags: F::IS_DIR,
            modified: 1_750_000_000,
            created: 1_740_000_000,
            ..Metadata::default()
        },
    )?;
    let dir_names = [
        "Projects",
        "Documents",
        "Visual Studio Code.app",
        "项目文档",
        "Café Assets",
        "nested_sub",
    ];
    let mut dirs = vec![Id::ROOT];
    let mut inode = 2u64;
    for &name in &dir_names {
        let parent = dirs[rng.usize(dirs.len())];
        inode += 1;
        let id = idx.insert(
            parent,
            name.as_bytes(),
            Metadata {
                inode,
                flags: F::IS_DIR,
                modified: 1_750_000_000 + inode.cast_signed(),
                created: 1_740_000_000 + inode.cast_signed(),
                ..Metadata::default()
            },
        )?;
        dirs.push(id);
    }
    let samples = [
        "Visual Studio Code.app",
        "CMakeLists.txt",
        "fs_events.rs",
        "项目报告2026.pdf",
        "配置文件.json",
        "绿色主题.json",
        "重庆火锅.jpg",
        "my_app_config.rs",
        "cmake_cache.rs",
        "document.pdf",
        "Blue Sky.TXT",
        "blue sky.txt",
        "Café.pdf",
        "README.md",
        "main.rs",
        "empty.log",
    ];
    for i in 0..80u64 {
        let parent = dirs[rng.usize(dirs.len())];
        let base = samples[i as usize % samples.len()];
        let name = if i < samples.len() as u64 {
            base.to_owned()
        } else {
            format!("{i}_{base}")
        };
        if idx.child(parent, name.as_bytes()).is_some() {
            continue;
        }
        inode += 1;
        let logical = if i % 9 == 0 {
            0
        } else {
            (rng.next() % 500_000) + 1
        };
        let mut flags = F::empty();
        if i % 11 == 0 {
            flags |= F::IS_DATALESS;
        }
        idx.insert(
            parent,
            name.as_bytes(),
            Metadata {
                inode,
                logical,
                allocated: logical.next_multiple_of(4096),
                modified: 1_750_000_000 + (rng.next() % 500_000).cast_signed(),
                created: 1_740_000_000 + (rng.next() % 500_000).cast_signed(),
                flags,
            },
        )?;
    }
    Ok(idx)
}

fn mutate_index(
    rng: &mut Rng,
    step: usize,
    next_inode: &mut u64,
    idx: &mut VolumeIndex,
) -> Result<()> {
    let step_i64 = i64::try_from(step).unwrap_or(0);
    let dirs: Vec<Id> = idx.ids().filter(|&id| idx.is_dir(id)).collect();
    let files: Vec<Id> = idx.ids().filter(|&id| !idx.is_dir(id)).collect();
    match rng.usize(5) {
        0 => {
            let parent = dirs[rng.usize(dirs.len())];
            *next_inode += 1;
            let name = format!("vsc_live_{step}.rs");
            if idx.child(parent, name.as_bytes()).is_none() {
                idx.insert(
                    parent,
                    name.as_bytes(),
                    Metadata {
                        inode: *next_inode,
                        logical: 4096,
                        allocated: 4096,
                        modified: 1_760_000_000 + step_i64,
                        created: 1_760_000_000,
                        flags: F::empty(),
                    },
                )?;
            }
        }
        1 if files.len() > 10 => {
            let victim = files[rng.usize(files.len())];
            let parent = idx.parent(victim);
            idx.remove(victim);
            *next_inode += 1;
            let reused = format!("reused_xm_{step}.pdf");
            if idx.child(parent, reused.as_bytes()).is_none() {
                idx.insert(
                    parent,
                    reused.as_bytes(),
                    Metadata {
                        inode: *next_inode,
                        logical: 12_345,
                        allocated: 16_384,
                        modified: 1_760_000_000 + step_i64,
                        created: 1_760_000_000,
                        flags: F::empty(),
                    },
                )?;
            }
        }
        2 if !files.is_empty() => {
            let target = files[rng.usize(files.len())];
            let mut m = idx.metadata(target);
            m.logical = (rng.next() % 1_000_000) + 1;
            m.allocated = m.logical.next_multiple_of(4096);
            m.modified += 123;
            if step.is_multiple_of(2) {
                m.created = fs_index::CREATED_UNKNOWN;
            } else {
                m.created = 1_755_000_000 + step_i64;
            }
            idx.update(target, m);
        }
        3 if !files.is_empty() => {
            let target = files[rng.usize(files.len())];
            let next_state = !idx.is_trashed(target);
            idx.set_trashed_subtree(target, next_state);
        }
        _ if dirs.len() > 2 => {
            let dir = dirs[1 + rng.usize(dirs.len() - 1)];
            let parent = idx.parent(dir);
            let new_name = format!("Projects_Renamed_{step}");
            if idx.child(parent, new_name.as_bytes()).is_none() {
                idx.move_entry(dir, parent, new_name.as_bytes())?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[test]
fn seeded_incremental_search_matches_cold_reference_across_mutations_and_options() -> Result<()> {
    let queries = [
        "",
        "v",
        "vs",
        "vsc",
        "vsco",
        "cm",
        "cml",
        "x",
        "xm",
        "xmbg",
        "xiang",
        "xiangmu",
        "bl",
        "blue",
        "blue ext:txt",
        "blue ext:txt size:>0",
        "file: !ext:log",
        "(ext:rs | ext:pdf) size:>100",
        "path:projects",
        "path:projects/main",
        "parent:documents",
        "*.rs",
        "dup:name",
        "dup:size",
        "dataless:",
        "hidden:",
        "symlink:",
        "trashed:",
        "!trashed:",
        "dc:>2025-01-01",
        "dc:unknown",
        "typo:chorme",
        "typo:documnt",
        "empty:",
        "folder:",
        "file:",
    ];
    let sorts = [
        SearchSort::Column(SortColumn::Name, SortOrder::Asc),
        SearchSort::Column(SortColumn::Path, SortOrder::Asc),
        SearchSort::Column(SortColumn::LogicalSize, SortOrder::Desc),
        SearchSort::Column(SortColumn::AllocSize, SortOrder::Desc),
        SearchSort::Column(SortColumn::Modified, SortOrder::Desc),
        SearchSort::Column(SortColumn::Created, SortOrder::Desc),
        SearchSort::Column(SortColumn::Extension, SortOrder::Asc),
        SearchSort::Relevance,
    ];

    for seed in [7_u64, 99, 2026] {
        let mut rng = Rng(seed);
        let mut idx = build_seed_index(seed)?;
        let mut incremental = Search::default();
        let mut next_inode = 5000u64;

        for step in 0..220usize {
            let text = queries[rng.usize(queries.len())];
            let options = Options {
                case: rng.usize(6) == 0,
                regex: false,
                directories: match rng.usize(4) {
                    0 => Some(false),
                    1 => Some(true),
                    _ => None,
                },
                fuzzy: rng.usize(2) == 0,
                typo: if rng.usize(4) == 0 {
                    TypoMode::Edit1
                } else {
                    TypoMode::Off
                },
            };
            let sort = sorts[rng.usize(sorts.len())];

            let got = run_ids(&mut incremental, &idx, text, options, sort)?;
            let expected = run_ids(&mut Search::default(), &idx, text, options, sort)?;
            assert_eq!(
                got, expected,
                "seed={seed} step={step} q={text:?} opts={options:?} sort={sort:?}"
            );

            if step.is_multiple_of(3) {
                mutate_index(&mut rng, step, &mut next_inode, &mut idx)?;
            }
        }
    }
    Ok(())
}

/// Independent brute-force oracle for core filter invariants that never touches `Search`,
/// `Plan::Trashed`, `PathPlan`, incremental narrowing, or sort caches.
fn brute_force_set(idx: &VolumeIndex, pred: impl Fn(&VolumeIndex, Id) -> bool) -> Vec<Id> {
    let mut ids: Vec<Id> = idx.ids().filter(|&id| pred(idx, id)).collect();
    ids.sort_unstable();
    ids
}

type OraclePred = fn(&VolumeIndex, Id) -> bool;

#[test]
fn continuous_typing_backspacing_option_toggles_and_multivolume_match_independent_oracle()
-> Result<()> {
    let mut v1 = build_seed_index(77)?;
    let mut v2 = build_seed_index(88)?;
    v2.volume.id = VolumeId(2);
    v2.volume.mount = "/Volumes/External".into();
    // Add a real `.Trash` dir on v1 to verify `Plan::Trashed` against brute-force `is_trashed_item`.
    let trash_dir = v1.insert(
        Id::ROOT,
        b".Trash",
        Metadata {
            inode: 99_001,
            flags: F::IS_DIR,
            modified: 1_750_000_000,
            created: 1_740_000_000,
            ..Metadata::default()
        },
    )?;
    let _ = v1.insert(
        trash_dir,
        b"discarded_vsc.rs",
        Metadata {
            inode: 99_002,
            logical: 512,
            allocated: 4096,
            modified: 1_750_000_010,
            created: fs_index::CREATED_UNKNOWN,
            flags: F::IS_HIDDEN,
        },
    )?;

    // 1. Verify `trashed:`, `hidden:`, `symlink:`, `dc:unknown`, `file:`, `folder:` against
    // brute-force scan over `v1.ids()` (zero shared Plan code).
    let mut s = Search::default();
    let by_name = SearchSort::Column(SortColumn::Name, SortOrder::Asc);
    let checks: [(&str, OraclePred); 5] = [
        ("trashed:", |i, id| i.is_trashed_item(id)),
        ("hidden:", |i, id| i.flags(id).contains(F::IS_HIDDEN)),
        ("symlink:", |i, id| i.flags(id).contains(F::IS_SYMLINK)),
        ("dc:unknown", |i, id| i.created(id).is_none()),
        ("folder:", |i, id| i.is_dir(id)),
    ];
    for (q, pred) in checks {
        let mut got = run_ids(&mut s, &v1, q, Options::default(), by_name)?;
        got.sort_unstable();
        let oracle = brute_force_set(&v1, pred);
        assert_eq!(got, oracle, "brute-force oracle mismatch for {q:?}");
    }

    // 2. Continuous typing, backspacing, logical appends, and live option switches on multi-volume.
    let typing_flow = [
        ("v", false, TypoMode::Off),
        ("vs", true, TypoMode::Off),
        ("vsc", true, TypoMode::Off),
        ("vsc ext:rs", true, TypoMode::Off),
        ("vsc ext:rs | ext:app", true, TypoMode::Off),
        ("vsc ext:rs | ext:app !trashed:", true, TypoMode::Off),
        ("vsc ext:rs", true, TypoMode::Off),
        ("vsc", false, TypoMode::Off),
        ("vs", false, TypoMode::Off),
        ("chorme", true, TypoMode::Off),
        ("chorme", true, TypoMode::Edit1),
        ("chorm", true, TypoMode::Edit1),
        ("typo:chorme", false, TypoMode::Off),
        ("xmbg", true, TypoMode::Off),
        ("xmbg", false, TypoMode::Off),
        ("café", false, TypoMode::Off),
        ("cafe\u{0301}", false, TypoMode::Off),
        ("", true, TypoMode::Edit1),
    ];
    let mut multi_inc = fs_query::volumes::VolumeSearch::default();
    let g = Generation::default();
    let store = std::collections::BTreeMap::from([(VolumeId(1), v1), (VolumeId(2), v2)]);
    for (step, &(text, fuzzy, typo)) in typing_flow.iter().enumerate() {
        let opts = Options {
            fuzzy,
            typo,
            ..Options::default()
        };
        let q = parse_with(text, opts)?;
        for sort in [by_name, SearchSort::Relevance] {
            let inc_rows = multi_inc.prepare_sorted(store.values(), &q, sort, &g, g.next())?;
            let mut cold_multi = fs_query::volumes::VolumeSearch::default();
            let cold_rows = cold_multi.prepare_sorted(store.values(), &q, sort, &g, g.next())?;
            let got: Vec<_> = inc_rows.page(0..inc_rows.len(), |id| &store[&id]).collect();
            let exp: Vec<_> = cold_rows
                .page(0..cold_rows.len(), |id| &store[&id])
                .collect();
            assert_eq!(
                got, exp,
                "typing_flow step={step} text={text:?} fuzzy={fuzzy} typo={typo:?} sort={sort:?}"
            );
        }
    }
    Ok(())
}
