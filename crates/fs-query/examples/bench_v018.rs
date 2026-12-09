#![forbid(unsafe_code)]
//! F018-09 realistic multilingual synthetic benchmark harness (Dataset B: 1M / 3M / 5M entries).
//!
//! Run in `--release`:
//!   `cargo run --release -p fs-query --example bench_v018 -- --scale 5000000 --json out.json`

use chrono::{FixedOffset, TimeZone};
use fs_index::{
    CREATED_UNKNOWN, EntryFlags as F, EntryId as Id, IndexStore, Metadata, Volume, VolumeId,
    VolumeIndex,
    sort::{SortColumn as Col, SortOrder as Order},
};
use fs_query::{
    executor::{Generation, Matches, Search, SearchSort},
    parser::{Options, TypoMode, parse_at, parse_with_at},
    time::TimeSource,
    volumes::VolumeSearch,
};
use std::{
    error::Error,
    fmt::Write as _,
    fs,
    hint::black_box,
    io::Write as _,
    process::Command,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering as Atomic},
    },
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const GENERATOR_VERSION: &str = "dataset_b_v1";
const GENERATOR_SEED: u64 = 0x0005_F018_2026_0001;

struct FixedClock(chrono::DateTime<FixedOffset>);
impl TimeSource for FixedClock {
    fn now(&self) -> chrono::DateTime<FixedOffset> {
        self.0
    }
    fn day_start(&self, date: chrono::NaiveDate) -> Option<i64> {
        Some(
            self.0
                .offset()
                .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
                .earliest()?
                .timestamp(),
        )
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }
    fn pick(&mut self, bound: usize) -> usize {
        ((self.next() >> 32) as usize) % bound
    }
}

struct MetricRow {
    category: &'static str,
    name: String,
    n: usize,
    hits: Option<usize>,
    median_us: f64,
    p95_us: f64,
}

fn rss_kib() -> Result<u64> {
    let out = Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()?;
    if !out.status.success() {
        return Err("ps failed".into());
    }
    Ok(std::str::from_utf8(&out.stdout)?.trim().parse()?)
}

fn summarize(samples: &mut [Duration]) -> (f64, f64) {
    samples.sort_unstable();
    let n = samples.len();
    let median = (samples[(n - 1) / 2] + samples[n / 2]) / 2;
    let p95 = samples[(95 * n).div_ceil(100) - 1];
    (median.as_secs_f64() * 1e6, p95.as_secs_f64() * 1e6)
}

fn record_row(
    rows: &mut Vec<MetricRow>,
    category: &'static str,
    name: impl Into<String>,
    hits: Option<usize>,
    mut samples: Vec<Duration>,
) {
    let n = samples.len();
    let (median_us, p95_us) = summarize(&mut samples);
    let name = name.into();
    println!("[{category}] {name}: n={n} hits={hits:?} median={median_us:.1}us p95={p95_us:.1}us");
    rows.push(MetricRow {
        category,
        name,
        n,
        hits,
        median_us,
        p95_us,
    });
}

fn build_skeleton(v: &mut VolumeIndex, next_inode: &mut u64, now: i64) -> Result<(Vec<Id>, Id)> {
    let mut dirs = Vec::new();
    let mut mk = |parent: Id, name: &str| -> Result<Id> {
        *next_inode += 1;
        let id = v.insert(
            parent,
            name.as_bytes(),
            Metadata {
                inode: *next_inode,
                modified: now - 86_400,
                created: now - 86_400 * 30,
                flags: F::IS_DIR,
                ..Metadata::default()
            },
        )?;
        Ok(id)
    };
    let apps = mk(Id::ROOT, "Applications")?;
    for app in [
        "Visual Studio Code.app",
        "Google Chrome.app",
        "Adobe Photoshop 2026.app",
        "Folira.app",
    ] {
        let a = mk(apps, app)?;
        let c = mk(a, "Contents")?;
        dirs.push(mk(c, "MacOS")?);
        dirs.push(mk(c, "Resources")?);
        dirs.push(mk(c, "Frameworks")?);
    }
    let users = mk(Id::ROOT, "Users")?;
    let home = mk(users, "bench")?;
    for sub in ["Desktop", "Documents", "Downloads", "Pictures", "Movies"] {
        dirs.push(mk(home, sub)?);
    }
    let lib = mk(home, "Library")?;
    dirs.push(mk(lib, "Caches")?);
    let projects = mk(home, "Projects")?;
    for repo in ["folira", "webapp", "ml-core"] {
        let r = mk(projects, repo)?;
        dirs.push(mk(r, "src")?);
        dirs.push(mk(r, "node_modules")?);
        dirs.push(mk(r, "target")?);
        dirs.push(mk(r, "assets")?);
    }
    let trash = mk(home, ".Trash")?;
    Ok((dirs, trash))
}

fn generate_name(rng: &mut Rng, seq: u64, is_dir: bool, buf: &mut Vec<u8>) {
    const ASCII_STEMS: &[&str] = &[
        "report",
        "UserProfileController",
        "CMakeLists",
        "config",
        "index",
        "main",
        "render_pass",
        "cache_entry",
        "Visual_Studio_Module",
        "backup_archive",
        "ChromeExtension",
        "PhotoshopBrush",
    ];
    const EXTS: &[&str] = &[
        "rs", "ts", "tsx", "js", "json", "toml", "md", "pdf", "docx", "xlsx", "png", "jpg", "heic",
        "mov", "mp4", "zip", "log", "dylib", "plist", "bin",
    ];
    buf.clear();
    let bucket = seq % 200;
    if is_dir {
        let _ = write!(buf, "pkg_{seq:07}");
        return;
    }
    match bucket {
        0 => {
            let _ = write!(buf, "Café_Résumé_{seq}.pdf");
        }
        1 => {
            let _ = write!(buf, "Cafe\u{0301}_Re\u{0301}sume\u{0301}_{seq}.pdf");
        }
        2 | 3 => {
            let _ = write!(buf, "项目报告_{seq}_2026.pdf");
        }
        4 => {
            let _ = write!(buf, "成都大厦照片_{seq}.heic");
        }
        5 => {
            let _ = write!(buf, "か\u{3099}そ\u{3099}う_{seq}.png");
        }
        6 => {
            let _ = write!(buf, "がぞう_{seq}.png");
        }
        7 => {
            let _ = write!(buf, "家族👨‍👩‍👧‍👦_{seq}.heic");
        }
        8 => {
            let _ = write!(buf, "한글문서_{seq}.txt");
        }
        9 => {
            let _ = write!(
                buf,
                "long_nested_artifact_segment_alpha_beta_gamma_delta_epsilon_zeta_eta_theta_iota_kappa_lambda_mu_nu_xi_omicron_pi_rho_sigma_tau_Visual_Studio_Code_{seq}.log"
            );
        }
        10..=21 => {
            let _ = write!(buf, ".dotcfg_{seq}.json");
        }
        _ => {
            let stem = ASCII_STEMS[rng.pick(ASCII_STEMS.len())];
            let ext = EXTS[rng.pick(EXTS.len())];
            let _ = write!(buf, "{stem}_{seq}.{ext}");
        }
    }
}

fn generate_volume(
    vol_id: VolumeId,
    mount: &str,
    total_entries: usize,
    seed: u64,
    now: i64,
) -> Result<(VolumeIndex, Duration)> {
    let start = Instant::now();
    let mut rng = Rng(seed);
    let volume = Volume {
        id: vol_id,
        mount: mount.into(),
        uuid: format!("bench-b-{}", vol_id.0),
        name: format!("BenchB-{}", vol_id.0),
    };
    let mut v = VolumeIndex::new(
        volume,
        Metadata {
            inode: 1,
            modified: now,
            created: now - 86_400 * 365,
            flags: F::IS_DIR,
            ..Metadata::default()
        },
    )?;
    v.reserve(total_entries, total_entries * 28);
    let mut next_inode = 10u64;
    let (mut dirs, trash_dir) = build_skeleton(&mut v, &mut next_inode, now)?;
    let mut name_buf = Vec::with_capacity(220);

    while v.count() < total_entries {
        let seq = next_inode;
        next_inode += 1;
        let is_dir = seq.is_multiple_of(37) && dirs.len() < total_entries / 20;
        let in_trash = !is_dir && seq.is_multiple_of(120);
        let parent = if in_trash {
            trash_dir
        } else {
            dirs[rng.pick(dirs.len())]
        };
        generate_name(&mut rng, seq, is_dir, &mut name_buf);

        let mut flags = if is_dir { F::IS_DIR } else { F::empty() };
        if !is_dir && seq.is_multiple_of(55) {
            flags |= F::IS_SYMLINK;
        } else if !is_dir && seq.is_multiple_of(95) {
            flags |= F::IS_DATALESS;
        }
        if !is_dir && seq.is_multiple_of(40) {
            flags |= F::IS_HIDDEN;
        }

        // Heavy-tailed size distribution: empty, small configs, KB docs, MB media, occasional GB.
        let logical = if is_dir {
            0
        } else {
            match seq % 100 {
                0..=2 => 0,
                3..=59 => (rng.next() % 16_384) + 128,
                60..=89 => (rng.next() % 2_000_000) + 16_384,
                90..=98 => (rng.next() % 150_000_000) + 2_000_000,
                _ => (rng.next() % 3_000_000_000) + 200_000_000,
            }
        };
        let allocated = if is_dir || flags.contains(F::IS_DATALESS) {
            0
        } else {
            logical.next_multiple_of(4096)
        };
        let age = (rng.next() % (86_400 * 365 * 4)).cast_signed();
        let modified = now - age;
        let created = if seq.is_multiple_of(50) {
            CREATED_UNKNOWN
        } else {
            modified - (rng.next() % (86_400 * 60)).cast_signed()
        };
        let id = v.insert(
            parent,
            &name_buf,
            Metadata {
                inode: seq,
                logical,
                allocated,
                modified,
                created,
                flags,
            },
        )?;
        if is_dir {
            dirs.push(id);
        }
    }
    Ok((v, start.elapsed()))
}

fn hit_count(m: &Matches) -> usize {
    match m {
        Matches::Cached(r) => r.len(),
        Matches::Filtered(ids) | Matches::Scored { ids, .. } => ids.len(),
    }
}

type QueryCase = (
    &'static str,
    &'static str,
    &'static str,
    Options,
    SearchSort,
);

fn basic_query_cases() -> Vec<QueryCase> {
    let name_asc = SearchSort::Column(Col::Name, Order::Asc);
    let alloc_desc = SearchSort::Column(Col::AllocSize, Order::Desc);
    let mod_desc = SearchSort::Column(Col::Modified, Order::Desc);
    let def = Options::default();
    vec![
        ("basic", "empty_cached", "", def, alloc_desc),
        ("basic", "single_char_a", "a", def, alloc_desc),
        ("basic", "short_report", "report", def, alloc_desc),
        (
            "basic",
            "long_UserProfileController",
            "UserProfileController",
            def,
            alloc_desc,
        ),
        (
            "basic",
            "path_Projects_folira_src",
            "path:Projects/folira/src",
            def,
            name_asc,
        ),
        ("basic", "glob_rs", "*.rs", def, alloc_desc),
        ("basic", "glob_2026_pdf", "*2026*.pdf", def, alloc_desc),
        (
            "basic",
            "regex_Visual_Code",
            r#"regex:"^Visual.*Code\.app$""#,
            def,
            name_asc,
        ),
        (
            "basic",
            "size_and_dm",
            "ext:pdf size:>1mb dm:last30d",
            def,
            mod_desc,
        ),
    ]
}

fn v018_query_cases() -> Vec<QueryCase> {
    let def = Options::default();
    let fuzzy = Options { fuzzy: true, ..def };
    let fuzzy_typo = Options {
        fuzzy: true,
        typo: TypoMode::Edit1,
        ..def
    };
    let name_asc = SearchSort::Column(Col::Name, Order::Asc);
    let created_desc = SearchSort::Column(Col::Created, Order::Desc);
    let rel = SearchSort::Relevance;
    vec![
        ("v018_new", "unicode_nfc_nfd_Cafe", "Café", def, name_asc),
        ("v018_new", "unicode_case_Cafe", "case:Café", def, name_asc),
        ("v018_new", "pinyin_xmbg_fuzzy", "xmbg", fuzzy, name_asc),
        ("v018_new", "word_fuzzy_vsc", "vsc", fuzzy, name_asc),
        (
            "v018_new",
            "typo_modifier_chorme",
            "typo:chorme",
            def,
            name_asc,
        ),
        (
            "v018_new",
            "typo_optin_chorme",
            "chorme",
            fuzzy_typo,
            name_asc,
        ),
        ("v018_new", "dc_last30d", "dc:last30d", def, created_desc),
        ("v018_new", "dc_unknown", "dc:unknown", def, name_asc),
        ("v018_new", "flag_hidden", "hidden:", def, name_asc),
        ("v018_new", "flag_symlink", "symlink:", def, name_asc),
        ("v018_new", "flag_trashed", "trashed:", def, name_asc),
        ("relevance", "rel_vsc_fuzzy", "vsc", fuzzy, rel),
        ("relevance", "rel_report", "report", def, rel),
        ("relevance", "rel_xmbg_fuzzy", "xmbg", fuzzy, rel),
        ("relevance", "rel_typo_chorme", "typo:chorme", def, rel),
    ]
}

fn query_cases() -> Vec<QueryCase> {
    let mut cases = basic_query_cases();
    cases.extend(v018_query_cases());
    cases
}

fn bench_queries(index: &VolumeIndex, clock: &FixedClock, rows: &mut Vec<MetricRow>) -> Result<()> {
    let generation = Generation::default();
    for (cat, name, text, opts, sort) in query_cases() {
        let mut samples = Vec::with_capacity(20);
        let mut hits = 0;
        for i in 0..20 {
            let mut search = Search::default();
            let start = Instant::now();
            let query = parse_with_at(text, opts, clock)?;
            let matched = search.run_sorted(index, &query, sort, &generation, generation.next())?;
            samples.push(start.elapsed());
            if i == 0 {
                hits = hit_count(&matched);
            }
            black_box(matched);
        }
        record_row(rows, cat, name, Some(hits), samples);
    }
    Ok(())
}

fn bench_interactive(v: &VolumeIndex, clock: &FixedClock, rows: &mut Vec<MetricRow>) -> Result<()> {
    let g = Generation::default();
    let mut narrow_step = Vec::with_capacity(20);
    let mut widen_step = Vec::with_capacity(20);
    let mut sort_switch = Vec::with_capacity(20);
    let mut cancel_times = Vec::with_capacity(20);
    let mut narrow_hits = 0;
    let mut widen_hits = 0;

    for i in 0..20 {
        let mut s = Search::default();
        let q1 = parse_at("re", clock)?;
        black_box(s.run(v, &q1, Col::AllocSize, Order::Desc, &g, g.next())?);

        let t = Instant::now();
        let q2 = parse_at("rep", clock)?;
        let m2 = s.run(v, &q2, Col::AllocSize, Order::Desc, &g, g.next())?;
        narrow_step.push(t.elapsed());
        if i == 0 {
            narrow_hits = hit_count(&m2);
        }

        let t = Instant::now();
        let q3 = parse_at("r", clock)?;
        let m3 = s.run(v, &q3, Col::AllocSize, Order::Desc, &g, g.next())?;
        widen_step.push(t.elapsed());
        if i == 0 {
            widen_hits = hit_count(&m3);
        }

        let t = Instant::now();
        let sw = s.run_sorted(
            v,
            &q2,
            SearchSort::Column(Col::Created, Order::Desc),
            &g,
            g.next(),
        )?;
        sort_switch.push(t.elapsed());
        black_box(sw);

        let stale = g.next();
        g.next();
        let t = Instant::now();
        let _ = s.run_sorted(v, &q2, SearchSort::Relevance, &g, stale);
        cancel_times.push(t.elapsed());
    }
    record_row(
        rows,
        "interactive",
        "narrow_re_to_rep",
        Some(narrow_hits),
        narrow_step,
    );
    record_row(
        rows,
        "interactive",
        "widen_rep_to_r",
        Some(widen_hits),
        widen_step,
    );
    record_row(
        rows,
        "interactive",
        "sort_switch_to_created",
        Some(narrow_hits),
        sort_switch,
    );
    record_row(rows, "interactive", "cancel_superseded", None, cancel_times);
    Ok(())
}

fn bench_multivolume(
    total_entries: usize,
    now: i64,
    clock: &FixedClock,
    rows: &mut Vec<MetricRow>,
) -> Result<()> {
    let half = total_entries / 2;
    let (v1, _) = generate_volume(VolumeId(1), "/", half, GENERATOR_SEED ^ 0xA1, now)?;
    let (v2, _) = generate_volume(
        VolumeId(2),
        "/Volumes/Data",
        total_entries - half,
        GENERATOR_SEED ^ 0xB2,
        now,
    )?;
    let store = IndexStore::from([(VolumeId(1), v1), (VolumeId(2), v2)]);
    let g = Generation::default();

    for (label, text, sort) in [
        (
            "multivol_col_report",
            "report",
            SearchSort::Column(Col::AllocSize, Order::Desc),
        ),
        ("multivol_rel_report", "report", SearchSort::Relevance),
    ] {
        let mut prep_samples = Vec::with_capacity(10);
        let mut page_samples = Vec::with_capacity(20);
        let mut hits = 0;
        let q = parse_at(text, clock)?;
        let mut vs = VolumeSearch::default();
        let mut last_rows = None;
        for i in 0..10 {
            let mut fresh = VolumeSearch::default();
            let t = Instant::now();
            let r = fresh.prepare_sorted(store.values(), &q, sort, &g, g.next())?;
            prep_samples.push(t.elapsed());
            if i == 0 {
                hits = r.len();
            }
            last_rows = Some(r);
        }
        let prepared = last_rows.unwrap();
        let deep_start = prepared.len().saturating_sub(200).min(100_000);
        let deep_end = (deep_start + 100).min(prepared.len());
        for _ in 0..20 {
            let t = Instant::now();
            let slice: Vec<_> = prepared
                .page(deep_start..deep_end, |id| &store[&id])
                .collect();
            page_samples.push(t.elapsed());
            black_box(slice);
        }
        let _ = &mut vs;
        record_row(rows, "multivol", label, Some(hits), prep_samples);
        record_row(
            rows,
            "multivol",
            format!("{label}_deep_page_{deep_start}"),
            Some(deep_end - deep_start),
            page_samples,
        );
    }
    Ok(())
}

fn write_json(
    path: &str,
    scale: usize,
    files: u32,
    dirs: u32,
    snapshot_bytes: u64,
    rss_points: &[(&str, u64)],
    rows: &[MetricRow],
) -> Result<()> {
    let mut s = String::from("{\n");
    let _ = writeln!(s, "  \"generator\": \"{GENERATOR_VERSION}\",");
    let _ = writeln!(s, "  \"seed\": {GENERATOR_SEED},");
    let _ = writeln!(s, "  \"total_entries\": {scale},");
    let _ = writeln!(s, "  \"files\": {files},");
    let _ = writeln!(s, "  \"dirs\": {dirs},");
    let _ = writeln!(s, "  \"snapshot_bytes\": {snapshot_bytes},");
    let _ = writeln!(s, "  \"rss_sampling\": \"ps -o rss= (KiB)\",");
    s.push_str("  \"rss_kib\": {\n");
    for (i, (k, v)) in rss_points.iter().enumerate() {
        let comma = if i + 1 < rss_points.len() { "," } else { "" };
        let _ = writeln!(s, "    \"{k}\": {v}{comma}");
    }
    s.push_str("  },\n  \"metrics\": [\n");
    for (i, r) in rows.iter().enumerate() {
        let comma = if i + 1 < rows.len() { "," } else { "" };
        let hits = r.hits.map_or_else(|| "null".to_string(), |h| h.to_string());
        let _ = writeln!(
            s,
            "    {{\"category\":\"{}\",\"name\":\"{}\",\"n\":{},\"hits\":{},\"median_us\":{:.2},\"p95_us\":{:.2}}}{comma}",
            r.category, r.name, r.n, hits, r.median_us, r.p95_us
        );
    }
    s.push_str("  ]\n}\n");
    fs::write(path, s)?;
    Ok(())
}

fn bench_inflight_cancel(
    v: &VolumeIndex,
    clock: &FixedClock,
    rss_points: &mut Vec<(&'static str, u64)>,
    rows: &mut Vec<MetricRow>,
) -> Result<()> {
    let q_high = parse_at("a", clock)?;
    let g = Generation::default();
    rss_points.push(("before_rel_high_hit", rss_kib()?));
    {
        let mut s = Search::default();
        let matched = s.run_sorted(v, &q_high, SearchSort::Relevance, &g, g.next())?;
        rss_points.push(("during_rel_high_hit", rss_kib()?));
        black_box(matched);
    }
    rss_points.push(("after_rel_drop", rss_kib()?));

    let mut inflight_cancel = Vec::with_capacity(10);
    for _ in 0..10 {
        let gen_arc = Arc::new(Generation::default());
        let started = Arc::new(AtomicBool::new(false));
        let ticket = gen_arc.next();
        let g_worker = Arc::clone(&gen_arc);
        let s_worker = Arc::clone(&started);
        let q_clone = q_high.clone();
        let latency = thread::scope(|scope| {
            let handle = scope.spawn(move || {
                let mut search = Search::default();
                s_worker.store(true, Atomic::Release);
                let res = search.run_sorted(v, &q_clone, SearchSort::Relevance, &g_worker, ticket);
                (Instant::now(), res.is_err())
            });
            while !started.load(Atomic::Acquire) {
                thread::yield_now();
            }
            thread::sleep(Duration::from_millis(2));
            let cancel_at = Instant::now();
            gen_arc.next();
            let (done_at, cancelled) = handle.join().expect("cancel worker");
            cancelled.then(|| done_at.saturating_duration_since(cancel_at))
        });
        if let Some(dt) = latency {
            inflight_cancel.push(dt);
        }
    }
    if !inflight_cancel.is_empty() {
        record_row(
            rows,
            "interactive",
            "cancel_inflight_relevance",
            None,
            inflight_cancel,
        );
    }
    Ok(())
}

fn bench_concurrent_mutations(
    now: i64,
    clock: &FixedClock,
    rows: &mut Vec<MetricRow>,
) -> Result<()> {
    let g = Generation::default();
    let (mut_vol, _) = generate_volume(VolumeId(9), "/mut", 200_000, GENERATOR_SEED ^ 0x55, now)?;
    let shared = Arc::new(RwLock::new(mut_vol));
    let stop = Arc::new(AtomicBool::new(false));
    let writer_shared = Arc::clone(&shared);
    let writer_stop = Arc::clone(&stop);
    let writer = thread::spawn(move || -> usize {
        let mut commits = 0usize;
        let mut seq = 90_000_000u64;
        while !writer_stop.load(Atomic::Acquire) {
            let mut idx = writer_shared.write().expect("writer lock");
            for _ in 0..100 {
                seq += 1;
                let name = format!("live_report_{seq}.pdf");
                if let Ok(id) = idx.insert(
                    Id::ROOT,
                    name.as_bytes(),
                    Metadata {
                        inode: seq,
                        logical: 4096,
                        allocated: 4096,
                        modified: now,
                        created: now,
                        flags: F::empty(),
                    },
                ) {
                    idx.remove(id);
                }
            }
            drop(idx);
            commits += 1;
            thread::sleep(Duration::from_millis(1));
        }
        commits
    });

    let queries = [
        parse_at("report", clock)?,
        parse_with_at(
            "xmbg",
            Options {
                fuzzy: true,
                ..Options::default()
            },
            clock,
        )?,
        parse_at("Café", clock)?,
    ];
    let mut conc_samples = Vec::with_capacity(30);
    let mut search = Search::default();
    let mut last_hits = 0usize;
    for i in 0..30 {
        let q = &queries[i % queries.len()];
        let sort = if i % 2 == 0 {
            SearchSort::Relevance
        } else {
            SearchSort::Column(Col::AllocSize, Order::Desc)
        };
        let t = Instant::now();
        let guard = shared.read().expect("reader lock");
        let matched = search.run_sorted(&guard, q, sort, &g, g.next())?;
        conc_samples.push(t.elapsed());
        last_hits = hit_count(&matched);
        black_box(matched);
    }
    stop.store(true, Atomic::Release);
    let commits = writer.join().expect("writer thread");
    record_row(
        rows,
        "concurrent",
        format!("search_under_live_mutations_{commits}_batches"),
        Some(last_hits),
        conc_samples,
    );
    Ok(())
}

fn bench_snapshots_and_sorts(
    v: VolumeIndex,
    scale: usize,
    rss_points: &mut Vec<(&'static str, u64)>,
    rows: &mut Vec<MetricRow>,
) -> Result<(VolumeIndex, u64)> {
    let tmp = tempfile::tempdir()?;
    let snap = tmp.path().join("dataset_b.idx");
    let snap_iters = 5;
    let mut saves = Vec::with_capacity(snap_iters);
    for _ in 0..snap_iters {
        let t = Instant::now();
        v.save(&snap)?;
        saves.push(t.elapsed());
    }
    let snapshot_bytes = snap.metadata()?.len();
    record_row(rows, "snapshot", "save", Some(v.count()), saves);

    let volume = v.volume.clone();
    drop(v);
    let mut loads = Vec::with_capacity(snap_iters);
    let mut cold_alloc = Vec::with_capacity(snap_iters);
    let mut cold_created = Vec::with_capacity(snap_iters);
    let mut cold_logical = Vec::with_capacity(snap_iters);
    let mut cold_modified = Vec::with_capacity(snap_iters);
    let mut cold_name = Vec::with_capacity(snap_iters);
    let mut cold_ext = Vec::with_capacity(snap_iters);
    let mut cold_path = Vec::with_capacity(snap_iters);
    for _ in 0..snap_iters {
        let t = Instant::now();
        let x = VolumeIndex::load(volume.clone(), &snap)?;
        loads.push(t.elapsed());
        let t = Instant::now();
        black_box(x.sorted(Col::AllocSize, Order::Desc));
        cold_alloc.push(t.elapsed());
        let t = Instant::now();
        black_box(x.sorted(Col::Created, Order::Desc));
        cold_created.push(t.elapsed());
        let t = Instant::now();
        black_box(x.sorted(Col::LogicalSize, Order::Asc));
        cold_logical.push(t.elapsed());
        let t = Instant::now();
        black_box(x.sorted(Col::Modified, Order::Asc));
        cold_modified.push(t.elapsed());
        let t = Instant::now();
        black_box(x.sorted(Col::Name, Order::Asc));
        cold_name.push(t.elapsed());
        let t = Instant::now();
        black_box(x.sorted(Col::Extension, Order::Asc));
        cold_ext.push(t.elapsed());
        let t = Instant::now();
        black_box(x.sorted(Col::Path, Order::Asc));
        cold_path.push(t.elapsed());
    }
    record_row(rows, "snapshot", "load", Some(scale), loads);
    record_row(rows, "sort", "cold_alloc", Some(scale), cold_alloc);
    record_row(rows, "sort", "cold_created", Some(scale), cold_created);
    record_row(rows, "sort", "cold_LogicalSize", Some(scale), cold_logical);
    record_row(rows, "sort", "cold_Modified", Some(scale), cold_modified);
    record_row(rows, "sort", "cold_Name", Some(scale), cold_name);
    record_row(rows, "sort", "cold_Extension", Some(scale), cold_ext);
    record_row(rows, "sort", "cold_Path", Some(scale), cold_path);

    let mut v = VolumeIndex::load(volume, &snap)?;
    rss_points.push(("after_reload", rss_kib()?));
    v.warm_numeric();
    rss_points.push(("after_4col_cache", rss_kib()?));
    for col in [Col::Name, Col::Extension, Col::Path] {
        black_box(v.sorted(col, Order::Asc));
    }
    rss_points.push(("after_7col_cache", rss_kib()?));
    Ok((v, snapshot_bytes))
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let mut scale = 1_000_000usize;
    let mut json_out: Option<String> = None;
    let mut run_multivol = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--scale" => scale = args.next().ok_or("missing --scale value")?.parse()?,
            "--json" => json_out = Some(args.next().ok_or("missing --json value")?),
            "--multivol" => run_multivol = true,
            other => return Err(format!("unknown arg {other}").into()),
        }
    }

    let now_dt = FixedOffset::east_opt(0)
        .unwrap()
        .with_ymd_and_hms(2026, 6, 15, 12, 0, 0)
        .unwrap();
    let now = now_dt.timestamp();
    let clock = FixedClock(now_dt);

    let (v, build_time) = generate_volume(VolumeId(1), "/", scale, GENERATOR_SEED, now)?;
    let totals = v.totals(Id::ROOT);
    let mut rss_points = vec![("after_build", rss_kib()?)];
    let mut rows = Vec::new();
    record_row(
        &mut rows,
        "build",
        "synthetic_build",
        Some(v.count()),
        vec![build_time],
    );

    println!(
        "Dataset B ({GENERATOR_VERSION}, seed={GENERATOR_SEED}): total={} files={} dirs={} rss={} KiB ({:.1} MiB / {:.1} MB)",
        v.count(),
        totals.files,
        totals.dirs + 1,
        rss_points[0].1,
        rss_points[0].1 as f64 / 1024.0,
        rss_points[0].1 as f64 * 1024.0 / 1_000_000.0
    );

    let (v, snapshot_bytes) = bench_snapshots_and_sorts(v, scale, &mut rss_points, &mut rows)?;
    bench_queries(&v, &clock, &mut rows)?;
    bench_interactive(&v, &clock, &mut rows)?;
    bench_inflight_cancel(&v, &clock, &mut rss_points, &mut rows)?;
    bench_concurrent_mutations(now, &clock, &mut rows)?;
    rss_points.push(("after_queries", rss_kib()?));
    drop(v);

    if run_multivol {
        bench_multivolume(scale, now, &clock, &mut rows)?;
        rss_points.push(("after_multivol", rss_kib()?));
    }

    if let Some(path) = json_out {
        write_json(
            &path,
            scale,
            totals.files,
            totals.dirs + 1,
            snapshot_bytes,
            &rss_points,
            &rows,
        )?;
    }
    Ok(())
}
