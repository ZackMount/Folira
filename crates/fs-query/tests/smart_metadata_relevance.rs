#![forbid(unsafe_code)]
//! Acceptance tests for F018-02 (Pinyin, fuzzy, optional typo tolerance, incremental safety),
//! F018-03 (backend relevance sorting single- & multi-volume), and F018-04 (`dc:` creation
//! time, `CREATED_UNKNOWN`, `SortColumn::Created`, reliable flag filters, autocomplete & lint).

use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone};
use fs_index::{
    CREATED_UNKNOWN, EntryFlags as F, EntryId as Id, IndexStore, Metadata, Volume, VolumeId,
    VolumeIndex,
    sort::{SortColumn, SortOrder},
};
use fs_query::{
    complete::complete,
    executor::{Cancelled, Generation, Matches, Search, SearchSort},
    lint::lint,
    parser::{Options, TypoMode, parse, parse_at, parse_with},
    time::TimeSource,
    volumes::VolumeSearch,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn ids_for(
    search: &mut Search,
    idx: &VolumeIndex,
    q: &fs_query::parser::Query,
    sort: SearchSort,
) -> Result<Vec<Id>> {
    let g = Generation::default();
    Ok(match search.run_sorted(idx, q, sort, &g, g.next())? {
        Matches::Cached(r) => (0..r.len()).map(|i| r.at(i)).collect(),
        Matches::Filtered(ids) | Matches::Scored { ids, .. } => ids.to_vec(),
    })
}

fn build_smart_index() -> Result<(VolumeIndex, [Id; 7])> {
    let mut idx = VolumeIndex::new(
        Volume {
            id: VolumeId(1),
            mount: "/Apps".into(),
            name: "Apps".into(),
            uuid: "u-f02".into(),
        },
        Metadata {
            inode: 1,
            flags: F::IS_DIR,
            ..Metadata::default()
        },
    )?;
    let add = |idx: &mut VolumeIndex, name: &str, inode: u64| -> Result<Id> {
        Ok(idx.insert(
            Id::ROOT,
            name.as_bytes(),
            Metadata {
                inode,
                logical: 256,
                allocated: 4096,
                ..Metadata::default()
            },
        )?)
    };
    let vsc = add(&mut idx, "Visual Studio Code.app", 2)?;
    let cml = add(&mut idx, "CMakeLists.txt", 3)?;
    let xmbg = add(&mut idx, "项目_报告2026.pdf", 4)?;
    let chrome = add(&mut idx, "Google Chrome.app", 5)?;
    let ps = add(&mut idx, "Adobe Photoshop 2026.app", 6)?;
    let long_name = format!("{}_Visual_Studio_Code.txt", "prefix".repeat(28));
    assert!(long_name.len() > 160 && long_name.len() < 255);
    let long_vsc = add(&mut idx, &long_name, 7)?;
    let chengdu = add(&mut idx, "成都大厦.jpg", 8)?;
    Ok((idx, [vsc, cml, xmbg, chrome, ps, long_vsc, chengdu]))
}

#[test]
fn f018_02_pinyin_fuzzy_long_names_optional_typo_and_highlights() -> Result<()> {
    let (idx, [vsc, cml, xmbg, chrome, ps, long_vsc, chengdu]) = build_smart_index()?;
    let fuzzy_only = Options {
        fuzzy: true,
        typo: TypoMode::Off,
        ..Options::default()
    };
    let fuzzy_typo = Options {
        fuzzy: true,
        typo: TypoMode::Edit1,
        ..Options::default()
    };
    let mut search = Search::default();
    let col = SearchSort::Column(SortColumn::Name, SortOrder::Asc);

    // Existing Pinyin & word-boundary matches (including filenames > 128 bytes & new polyphones).
    assert_eq!(
        ids_for(&mut search, &idx, &parse_with("vsc", fuzzy_only)?, col)?,
        vec![long_vsc, vsc]
    );
    assert_eq!(
        ids_for(&mut search, &idx, &parse_with("cml", fuzzy_only)?, col)?,
        vec![cml]
    );
    assert_eq!(
        ids_for(&mut search, &idx, &parse_with("xmbg", fuzzy_only)?, col)?,
        vec![xmbg]
    );
    assert_eq!(
        ids_for(&mut search, &idx, &parse_with("xiangmu", fuzzy_only)?, col)?,
        vec![xmbg]
    );
    assert_eq!(
        ids_for(
            &mut search,
            &idx,
            &parse_with("chengdudasha", fuzzy_only)?,
            col
        )?,
        vec![chengdu]
    );

    // Default behavior (`TypoMode::Off`) rejects spelling errors.
    assert_eq!(
        ids_for(&mut search, &idx, &parse_with("chorme", fuzzy_only)?, col)?,
        [] as [Id; 0]
    );
    assert_eq!(
        ids_for(&mut search, &idx, &parse_with("photoshp", fuzzy_only)?, col)?,
        [] as [Id; 0]
    );

    // Explicit `TypoMode::Edit1` AND explicit `typo:` modifier match single-edit typos.
    assert_eq!(
        ids_for(&mut search, &idx, &parse_with("chorme", fuzzy_typo)?, col)?,
        vec![chrome]
    );
    assert_eq!(
        ids_for(&mut search, &idx, &parse_with("photoshp", fuzzy_typo)?, col)?,
        vec![ps]
    );
    assert_eq!(
        ids_for(&mut search, &idx, &parse("typo:chorme")?, col)?,
        vec![chrome]
    );
    assert_eq!(
        ids_for(&mut search, &idx, &parse("typo:photoshp")?, col)?,
        vec![ps]
    );

    // Non-monotonic typo prefix sequence (`chrm` -> miss, `chorme` -> hit) must not be
    // corrupted by incremental narrowing!
    let mut seq = Search::default();
    assert_eq!(
        ids_for(&mut seq, &idx, &parse_with("chrm", fuzzy_typo)?, col)?,
        [] as [Id; 0]
    );
    assert_eq!(
        ids_for(&mut seq, &idx, &parse_with("chorm", fuzzy_typo)?, col)?,
        vec![chrome]
    );
    assert_eq!(
        ids_for(&mut seq, &idx, &parse_with("chorme", fuzzy_typo)?, col)?,
        vec![chrome]
    );

    // Highlights stay aligned to actual matched words without fabricating contiguous bridges.
    let hl_typo = parse("typo:chorme")?.highlights()?;
    let ranges = hl_typo.ranges("Google Chrome.app", false);
    assert_eq!(ranges, vec![7..13]);
    assert_eq!(&"Google Chrome.app"[ranges[0].clone()], "Chrome");

    let hl_py = parse_with("xmbg", fuzzy_only)?.highlights()?;
    let py_ranges = hl_py.ranges("项目_报告2026.pdf", false);
    assert_eq!(
        py_ranges
            .iter()
            .map(|r| &"项目_报告2026.pdf"[r.clone()])
            .collect::<Vec<_>>(),
        vec!["项目", "报告"]
    );
    Ok(())
}

fn make_rel_vol(id: u16, mount: &str) -> Result<VolumeIndex> {
    Ok(VolumeIndex::new(
        Volume {
            id: VolumeId(id),
            mount: mount.into(),
            name: format!("vol-{id}"),
            uuid: format!("u-rel-{id}"),
        },
        Metadata {
            inode: 1,
            flags: F::IS_DIR,
            ..Metadata::default()
        },
    )?)
}

fn add_rel_file(idx: &mut VolumeIndex, name: &str, inode: u64, size: u64) -> Result<Id> {
    Ok(idx.insert(
        Id::ROOT,
        name.as_bytes(),
        Metadata {
            inode,
            logical: size,
            allocated: size.next_multiple_of(4096),
            ..Metadata::default()
        },
    )?)
}

#[test]
fn f018_03_single_volume_relevance_tiers_and_fallback() -> Result<()> {
    let mut v1 = make_rel_vol(1, "/Vol1")?;
    let exact_full = add_rel_file(&mut v1, "vsc", 2, 100)?;
    let exact_stem = add_rel_file(&mut v1, "vsc.txt", 3, 200)?;
    let prefix = add_rel_file(&mut v1, "vsc_settings.json", 4, 300)?;
    let boundary = add_rel_file(&mut v1, "my_vsc_helper.rs", 5, 400)?;
    let acronym = add_rel_file(&mut v1, "Visual Studio Code.app", 6, 500)?;
    let mid_noise = add_rel_file(&mut v1, "avsc_cache_dump.log", 7, 600)?;

    let fuzzy_opts = Options {
        fuzzy: true,
        ..Options::default()
    };
    let q_vsc = parse_with("vsc", fuzzy_opts)?;
    let mut s = Search::default();
    let ranked = ids_for(&mut s, &v1, &q_vsc, SearchSort::Relevance)?;
    assert_eq!(
        ranked,
        vec![exact_full, exact_stem, prefix, boundary, acronym, mid_noise],
        "expected exact > stem > prefix > word-boundary > acronym > mid-word noise"
    );

    // Typo hit ranks strictly below exact / stem / prefix / fuzzy hits.
    let chrome = add_rel_file(&mut v1, "Google Chrome.app", 10, 500)?;
    let chorme_exact = add_rel_file(&mut v1, "chorme.txt", 11, 500)?;
    let typo_opts = Options {
        fuzzy: true,
        typo: TypoMode::Edit1,
        ..Options::default()
    };
    let ranked_typo = ids_for(
        &mut s,
        &v1,
        &parse_with("chorme", typo_opts)?,
        SearchSort::Relevance,
    )?;
    assert_eq!(ranked_typo, vec![chorme_exact, chrome]);

    // Filter-only & empty queries have deterministic fallback order.
    let empty_a = ids_for(&mut s, &v1, &parse("")?, SearchSort::Relevance)?;
    let empty_b = ids_for(
        &mut Search::default(),
        &v1,
        &parse("")?,
        SearchSort::Relevance,
    )?;
    assert_eq!(empty_a, empty_b);
    let filter_only = ids_for(
        &mut s,
        &v1,
        &parse("file: size:>=300")?,
        SearchSort::Relevance,
    )?;
    assert_ne!(filter_only, [] as [Id; 0]);
    Ok(())
}

#[test]
fn f018_03_multi_volume_relevance_merge_paging_and_cancellation() -> Result<()> {
    let mut v1 = make_rel_vol(1, "/Vol1")?;
    let exact_full = add_rel_file(&mut v1, "vsc", 2, 100)?;
    add_rel_file(&mut v1, "vsc.txt", 3, 200)?;
    add_rel_file(&mut v1, "vsc_settings.json", 4, 300)?;
    add_rel_file(&mut v1, "my_vsc_helper.rs", 5, 400)?;
    add_rel_file(&mut v1, "Visual Studio Code.app", 6, 500)?;
    add_rel_file(&mut v1, "avsc_cache_dump.log", 7, 600)?;

    let mut v2 = make_rel_vol(2, "/Vol2")?;
    let v2_exact = add_rel_file(&mut v2, "vsc", 20, 100)?;
    let v2_prefix = add_rel_file(&mut v2, "vsc_runner.sh", 21, 100)?;
    let v2_noise = add_rel_file(&mut v2, "zz_avsc_temp_backup_dump.log", 22, 100)?;
    let store = IndexStore::from([(VolumeId(1), v1), (VolumeId(2), v2)]);

    let q_vsc = parse_with(
        "vsc",
        Options {
            fuzzy: true,
            ..Options::default()
        },
    )?;
    let mut multi = VolumeSearch::default();
    let g = Generation::default();
    let rows = multi.prepare_sorted(store.values(), &q_vsc, SearchSort::Relevance, &g, g.next())?;
    assert_eq!(rows.len(), 9);
    let all: Vec<_> = rows.page(0..rows.len(), |id| &store[&id]).collect();
    // Both exact `"vsc"` matches come first, deterministically ordered by VolumeId(1) < VolumeId(2).
    assert_eq!(all[0].volume, VolumeId(1));
    assert_eq!(all[0].entry, exact_full);
    assert_eq!(all[1].volume, VolumeId(2));
    assert_eq!(all[1].entry, v2_exact);
    // Deep pagination returns exact slices without truncation.
    assert_eq!(
        rows.page(4..8, |id| &store[&id]).collect::<Vec<_>>(),
        all[4..8]
    );
    assert_eq!(all[8].volume, VolumeId(2));
    assert_eq!(all[8].entry, v2_noise);
    assert!(
        all.iter()
            .any(|k| k.volume == VolumeId(2) && k.entry == v2_prefix)
    );

    // Cancelled generation aborts relevance sort without poisoning session cache.
    let old_ticket = g.next();
    g.next();
    assert!(matches!(
        multi.prepare_sorted(
            store.values(),
            &q_vsc,
            SearchSort::Relevance,
            &g,
            old_ticket
        ),
        Err(Cancelled)
    ));
    Ok(())
}

struct FixedClock(DateTime<FixedOffset>);
impl TimeSource for FixedClock {
    fn now(&self) -> DateTime<FixedOffset> {
        self.0
    }
    fn day_start(&self, date: NaiveDate) -> Option<i64> {
        Some(
            self.0
                .offset()
                .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
                .earliest()?
                .timestamp(),
        )
    }
}

struct MetadataFixture {
    clock: FixedClock,
    ts_today: i64,
    idx: VolumeIndex,
    f_today: Id,
    f_yest: Id,
    f_jan_link: Id,
    f_unknown: Id,
    f_in_trash: Id,
}

fn add_meta_entry(
    idx: &mut VolumeIndex,
    parent: Id,
    name: &[u8],
    inode: u64,
    modified: i64,
    created: i64,
    flags: F,
) -> Result<Id> {
    let is_dir = flags.contains(F::IS_DIR);
    Ok(idx.insert(
        parent,
        name,
        Metadata {
            inode,
            logical: if is_dir { 0 } else { inode * 10 },
            allocated: if is_dir { 0 } else { 4096 },
            modified,
            created,
            flags,
        },
    )?)
}

fn build_metadata_fixture() -> Result<MetadataFixture> {
    let utc = |y, m, d, h| {
        FixedOffset::east_opt(0)
            .unwrap()
            .with_ymd_and_hms(y, m, d, h, 0, 0)
            .unwrap()
    };
    let clock = FixedClock(utc(2026, 6, 15, 12));
    let ts_today = clock.now().timestamp();
    let ts_yest = ts_today - 86_400;
    let ts_jan = utc(2026, 1, 15, 10).timestamp();
    let ts_old = utc(2020, 5, 1, 0).timestamp();

    let mut idx = VolumeIndex::new(
        Volume {
            id: VolumeId(1),
            mount: "/Users/alice".into(),
            name: "alice".into(),
            uuid: "u-f04".into(),
        },
        Metadata {
            inode: 1,
            flags: F::IS_DIR,
            modified: ts_today,
            created: ts_old,
            ..Metadata::default()
        },
    )?;
    let f_today = add_meta_entry(
        &mut idx,
        Id::ROOT,
        b"today.txt",
        2,
        ts_old,
        ts_today,
        F::empty(),
    )?;
    let f_yest = add_meta_entry(
        &mut idx,
        Id::ROOT,
        b".secret_yest",
        3,
        ts_today,
        ts_yest,
        F::IS_HIDDEN,
    )?;
    let f_jan_link = add_meta_entry(
        &mut idx,
        Id::ROOT,
        b"shortcut",
        4,
        ts_today,
        ts_jan,
        F::IS_SYMLINK,
    )?;
    let f_unknown = add_meta_entry(
        &mut idx,
        Id::ROOT,
        b"fat_file.bin",
        5,
        ts_today,
        CREATED_UNKNOWN,
        F::empty(),
    )?;
    let trash_dir = add_meta_entry(
        &mut idx,
        Id::ROOT,
        b".Trash",
        6,
        ts_today,
        ts_old,
        F::IS_DIR,
    )?;
    let f_in_trash = add_meta_entry(
        &mut idx,
        trash_dir,
        b"discarded.mov",
        7,
        ts_today,
        ts_jan,
        F::empty(),
    )?;
    Ok(MetadataFixture {
        clock,
        ts_today,
        idx,
        f_today,
        f_yest,
        f_jan_link,
        f_unknown,
        f_in_trash,
    })
}

#[test]
fn f018_04_creation_time_unknown_and_sort() -> Result<()> {
    let fx = build_metadata_fixture()?;
    let mut s = Search::default();
    let by_name = SearchSort::Column(SortColumn::Name, SortOrder::Asc);

    assert_eq!(
        ids_for(
            &mut s,
            &fx.idx,
            &parse_at("file: dc:today", &fx.clock)?,
            by_name
        )?,
        vec![fx.f_today]
    );
    assert_eq!(
        ids_for(
            &mut s,
            &fx.idx,
            &parse_at("file: dc:yesterday", &fx.clock)?,
            by_name
        )?,
        vec![fx.f_yest]
    );
    assert_eq!(
        ids_for(
            &mut s,
            &fx.idx,
            &parse_at("file: dc:last7d", &fx.clock)?,
            by_name
        )?,
        vec![fx.f_yest, fx.f_today]
    );
    assert_eq!(
        ids_for(
            &mut s,
            &fx.idx,
            &parse_at("file: dc:2026-01..2026-05", &fx.clock)?,
            by_name
        )?,
        vec![fx.f_in_trash, fx.f_jan_link]
    );
    assert_eq!(
        ids_for(
            &mut s,
            &fx.idx,
            &parse_at("file: dc:<2000-01-01", &fx.clock)?,
            by_name
        )?,
        Vec::<Id>::new()
    );
    assert_eq!(
        ids_for(
            &mut s,
            &fx.idx,
            &parse_at("file: dc:1970", &fx.clock)?,
            by_name
        )?,
        Vec::<Id>::new()
    );
    assert_eq!(
        ids_for(
            &mut s,
            &fx.idx,
            &parse_at("file: dc:unknown", &fx.clock)?,
            by_name
        )?,
        vec![fx.f_unknown]
    );
    assert!(parse_at("dc:today", &fx.clock)?.is_time_dependent());

    let desc = ids_for(
        &mut s,
        &fx.idx,
        &parse("file:")?,
        SearchSort::Column(SortColumn::Created, SortOrder::Desc),
    )?;
    assert_eq!(desc[0], fx.f_today);
    assert_eq!(desc[1], fx.f_yest);
    assert_eq!(*desc.last().unwrap(), fx.f_unknown);

    let tmp = tempfile::tempdir()?;
    let snap = tmp.path().join("f04.idx");
    fx.idx.save(&snap)?;
    let loaded = VolumeIndex::load(fx.idx.volume.clone(), &snap)?;
    assert_eq!(loaded.created(fx.f_unknown), None);
    assert_eq!(loaded.created(fx.f_today), Some(fx.ts_today));
    Ok(())
}

#[test]
fn f018_04_reliable_flags_complete_and_lint() -> Result<()> {
    let mut fx = build_metadata_fixture()?;
    let mut s = Search::default();
    let by_name = SearchSort::Column(SortColumn::Name, SortOrder::Asc);

    assert_eq!(
        ids_for(&mut s, &fx.idx, &parse("file: hidden:")?, by_name)?,
        vec![fx.f_yest]
    );
    assert_eq!(
        ids_for(&mut s, &fx.idx, &parse("symlink:")?, by_name)?,
        vec![fx.f_jan_link]
    );
    assert_eq!(
        ids_for(&mut s, &fx.idx, &parse("link:")?, by_name)?,
        vec![fx.f_jan_link]
    );
    assert_eq!(
        ids_for(&mut s, &fx.idx, &parse("trashed:")?, by_name)?,
        vec![fx.f_in_trash]
    );
    fx.idx.set_trashed_subtree(fx.f_today, true);
    assert_eq!(
        ids_for(&mut s, &fx.idx, &parse("trashed:")?, by_name)?,
        vec![fx.f_in_trash, fx.f_today]
    );
    fx.idx.set_trashed_subtree(fx.f_today, false);
    assert_eq!(
        ids_for(&mut s, &fx.idx, &parse("trashed:")?, by_name)?,
        vec![fx.f_in_trash]
    );

    let dc_menu = complete("dc:", 3, Options::default(), &[]).expect("dc completion");
    assert!(dc_menu.items.iter().any(|i| i.insert == "today"));
    let dc_unk = complete("dc:un", 5, Options::default(), &[]).expect("dc:unknown completion");
    assert_eq!(dc_unk.items[0].insert, "unknown");
    let hid_menu = complete("hi", 2, Options::default(), &[]).expect("hidden modifier completion");
    assert!(hid_menu.items.iter().any(|i| i.insert == "hidden:"));

    let report = lint(
        "dc:last7d dc:unknown hidden: !symlink: trashed: typo:chorme",
        Options::default(),
    );
    assert_eq!(report.diagnostics, []);
    Ok(())
}
