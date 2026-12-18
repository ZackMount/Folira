#![forbid(unsafe_code)]
//! Acceptance tests for F018-01 (Unicode NFC/NFD & i18n search), F018-05 (relative time
//! clock injection & expiration), and F018-06 (exact file size units & boundary semantics).

use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone};
use fs_index::{
    EntryFlags as F, EntryId as Id, Metadata, Volume, VolumeId, VolumeIndex,
    sort::{SortColumn, SortOrder},
};
use fs_query::{
    executor::{Generation, Matches, Search},
    parser::{Options, parse, parse_at, parse_with, parse_with_at},
    time::{ROLLING_HOUR_REFRESH, ROLLING_MINUTE_REFRESH, TimeSource},
};
use std::time::Duration;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn run_query(index: &VolumeIndex, query: &fs_query::parser::Query) -> Result<Vec<Id>> {
    let generation = Generation::default();
    let mut search = Search::default();
    let mut ids: Vec<Id> = match search.run(
        index,
        query,
        SortColumn::Name,
        SortOrder::Asc,
        &generation,
        generation.next(),
    )? {
        Matches::Cached(rows) => (0..rows.len()).map(|i| rows.at(i)).collect(),
        Matches::Filtered(xs) | Matches::Scored { ids: xs, .. } => xs.to_vec(),
    };
    ids.sort_by_key(|id| id.0);
    Ok(ids)
}

struct UnicodeFixture {
    index: VolumeIndex,
    nfd_dir: Id,
    composed_cafe: Id,
    decomposed_cafe: Id,
    upper_nfd: Id,
    jp_decomposed: Id,
    jp_composed: Id,
    emoji: Id,
    hangul_decomposed: Id,
    hangul_composed: Id,
    long_id: Id,
    raw_non_utf8: Id,
}

fn build_unicode_fixture() -> Result<UnicodeFixture> {
    let mut index = VolumeIndex::new(
        Volume {
            id: VolumeId(1),
            mount: "/Root".into(),
            name: "Root".into(),
            uuid: "u-uni".into(),
        },
        Metadata {
            inode: 1,
            flags: F::IS_DIR,
            ..Metadata::default()
        },
    )?;
    let nfd_dir = index.insert(
        Id::ROOT,
        "Re\u{0301}sume\u{0301}s".as_bytes(),
        Metadata {
            inode: 2,
            flags: F::IS_DIR,
            ..Metadata::default()
        },
    )?;
    let add = |idx: &mut VolumeIndex, parent: Id, name: &[u8], inode: u64| -> Result<Id> {
        Ok(idx.insert(
            parent,
            name,
            Metadata {
                inode,
                logical: 128,
                allocated: 4096,
                ..Metadata::default()
            },
        )?)
    };
    let composed_cafe = add(&mut index, nfd_dir, "Café.pdf".as_bytes(), 10)?;
    let decomposed_cafe = add(&mut index, nfd_dir, "Cafe\u{0301}_NFD.pdf".as_bytes(), 11)?;
    let upper_nfd = add(
        &mut index,
        Id::ROOT,
        "CAFE\u{0301}_UPPER.pdf".as_bytes(),
        12,
    )?;
    let jp_decomposed = add(
        &mut index,
        Id::ROOT,
        "か\u{3099}そ\u{3099}う.png".as_bytes(),
        13,
    )?;
    let jp_composed = add(&mut index, Id::ROOT, "がぞう.png".as_bytes(), 14)?;
    let emoji = add(&mut index, Id::ROOT, "家族👨‍👩‍👧‍👦_2026.heic".as_bytes(), 15)?;
    let hangul_decomposed = add(
        &mut index,
        Id::ROOT,
        "\u{1112}\u{1161}\u{11AB}.txt".as_bytes(),
        16,
    )?;
    let hangul_composed = add(&mut index, Id::ROOT, "한.txt".as_bytes(), 17)?;
    let long_name = format!("{}Cafe\u{0301}.bin", "a".repeat(220));
    let long_id = add(&mut index, Id::ROOT, long_name.as_bytes(), 18)?;
    let raw_non_utf8 = add(&mut index, Id::ROOT, b"Bad\xff\xfeName.dat", 19)?;
    Ok(UnicodeFixture {
        index,
        nfd_dir,
        composed_cafe,
        decomposed_cafe,
        upper_nfd,
        jp_decomposed,
        jp_composed,
        emoji,
        hangul_decomposed,
        hangul_composed,
        long_id,
        raw_non_utf8,
    })
}

#[test]
fn f018_01_unicode_nfc_nfd_case_paths_highlights_and_raw_identity() -> Result<()> {
    let fx = build_unicode_fixture()?;
    let v = &fx.index;

    // 1. Raw bytes and reconstructed paths stay byte-for-byte identical (file identity preserved).
    assert_eq!(v.name(fx.nfd_dir), "Re\u{0301}sume\u{0301}s".as_bytes());
    assert_eq!(
        v.name(fx.decomposed_cafe),
        "Cafe\u{0301}_NFD.pdf".as_bytes()
    );
    assert_eq!(v.name(fx.raw_non_utf8), b"Bad\xff\xfeName.dat");
    let mut raw_path = Vec::new();
    v.write_path(fx.decomposed_cafe, false, &mut raw_path);
    assert_eq!(
        raw_path,
        "/Root/Re\u{0301}sume\u{0301}s/Cafe\u{0301}_NFD.pdf".as_bytes()
    );

    // 2. Forward & reverse NFC/NFD matching (case-insensitive).
    for q in ["Café", "Cafe\u{0301}", "café", "cafe\u{0301}", "CAFÉ"] {
        assert_eq!(
            run_query(v, &parse(q)?)?,
            vec![
                fx.composed_cafe,
                fx.decomposed_cafe,
                fx.upper_nfd,
                fx.long_id
            ],
            "query={q:?}"
        );
    }

    // 3. Path matching across NFD directory with NFC query and vice versa.
    assert_eq!(
        run_query(v, &parse("path:résumés/café")?)?,
        vec![fx.composed_cafe, fx.decomposed_cafe]
    );
    assert_eq!(
        run_query(v, &parse("path:Re\u{0301}sume\u{0301}s/Café")?)?,
        vec![fx.composed_cafe, fx.decomposed_cafe]
    );

    // 4. Case-sensitive NFC/NFD matching (`case:` and `Options.case`).
    assert_eq!(
        run_query(v, &parse("case:Café")?)?,
        vec![fx.composed_cafe, fx.decomposed_cafe, fx.long_id]
    );
    assert_eq!(
        run_query(v, &parse("case:Cafe\u{0301}")?)?,
        vec![fx.composed_cafe, fx.decomposed_cafe, fx.long_id]
    );
    assert_eq!(run_query(v, &parse("case:CAFÉ")?)?, vec![fx.upper_nfd]);
    assert_eq!(run_query(v, &parse("case:café")?)?, [] as [Id; 0]);
    let case_path_q = parse_with(
        "Résumés/Café",
        Options {
            case: true,
            ..Options::default()
        },
    )?;
    assert_eq!(
        run_query(v, &case_path_q)?,
        vec![fx.composed_cafe, fx.decomposed_cafe]
    );

    // 5. Japanese dakuten, Hangul Jamo, Emoji, non-UTF-8 raw bytes, and globs.
    assert_eq!(
        run_query(v, &parse("がぞう")?)?,
        vec![fx.jp_decomposed, fx.jp_composed]
    );
    assert_eq!(
        run_query(v, &parse("か\u{3099}そ\u{3099}")?)?,
        vec![fx.jp_decomposed, fx.jp_composed]
    );
    assert_eq!(
        run_query(v, &parse("한")?)?,
        vec![fx.hangul_decomposed, fx.hangul_composed]
    );
    assert_eq!(
        run_query(v, &parse("\u{1112}\u{1161}\u{11AB}")?)?,
        vec![fx.hangul_decomposed, fx.hangul_composed]
    );
    assert_eq!(run_query(v, &parse("👨‍👩‍👧‍👦")?)?, vec![fx.emoji]);
    assert_eq!(run_query(v, &parse("bad")?)?, vec![fx.raw_non_utf8]);
    assert_eq!(run_query(v, &parse("name.dat")?)?, vec![fx.raw_non_utf8]);
    assert_eq!(
        run_query(v, &parse("café*.pdf")?)?,
        vec![fx.composed_cafe, fx.decomposed_cafe, fx.upper_nfd]
    );
    assert_eq!(
        run_query(v, &parse("case:Café*.pdf")?)?,
        vec![fx.composed_cafe, fx.decomposed_cafe]
    );
    assert_eq!(
        run_query(v, &parse(r#"regex:"^Café\.pdf$""#)?)?,
        vec![fx.composed_cafe]
    );

    // 6. Highlight ranges map back to exact valid UTF-8 display spans without splitting marks.
    let hl_nfc = parse("café")?.highlights()?;
    let nfd_disp = "Cafe\u{0301}_NFD.pdf";
    let r = hl_nfc.ranges(nfd_disp, false);
    assert_eq!(r, vec![0..6]);
    assert_eq!(&nfd_disp[r[0].clone()], "Cafe\u{0301}");

    let hl_glob = parse("café*.pdf")?.highlights()?;
    let rg = hl_glob.ranges(nfd_disp, false);
    assert_eq!(
        rg.iter()
            .map(|rng| &nfd_disp[rng.clone()])
            .collect::<Vec<_>>(),
        vec!["Cafe\u{0301}", ".pdf"]
    );
    Ok(())
}

/// Deterministic mock clock supporting timezone offset changes and simulated DST transitions.
struct MockClock {
    now: DateTime<FixedOffset>,
    dst_transition: Option<(NaiveDate, i32)>,
}

impl MockClock {
    fn at(y: i32, m: u32, d: u32, hh: u32, mm: u32, ss: u32, offset_secs: i32) -> Self {
        let offset = FixedOffset::east_opt(offset_secs).unwrap();
        let now = offset.with_ymd_and_hms(y, m, d, hh, mm, ss).unwrap();
        Self {
            now,
            dst_transition: None,
        }
    }

    fn offset_for_date(&self, date: NaiveDate) -> FixedOffset {
        if let Some((after_date, after_offset)) = self.dst_transition
            && date >= after_date
        {
            return FixedOffset::east_opt(after_offset).unwrap();
        }
        *self.now.offset()
    }
}

impl TimeSource for MockClock {
    fn now(&self) -> DateTime<FixedOffset> {
        self.now
    }

    fn day_start(&self, date: NaiveDate) -> Option<i64> {
        let off = self.offset_for_date(date);
        Some(
            off.from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
                .earliest()?
                .timestamp(),
        )
    }
}

#[test]
fn f018_05_relative_time_windows_boundaries_dst_leap_and_invalidation() -> Result<()> {
    let mut v = VolumeIndex::new(
        Volume {
            id: VolumeId(1),
            mount: "/T".into(),
            name: "T".into(),
            uuid: "u-time".into(),
        },
        Metadata {
            inode: 1,
            flags: F::IS_DIR,
            ..Metadata::default()
        },
    )?;

    // Base time: 2024-02-29 23:59:50 UTC (leap day, 10s before midnight).
    let t0 = MockClock::at(2024, 2, 29, 23, 59, 50, 0);
    let ts0 = t0.now().timestamp();
    let f_old = v.insert(
        Id::ROOT,
        b"old.txt",
        Metadata {
            inode: 2,
            modified: ts0 - 305, // 5m 5s ago -> outside last5min at t0
            ..Metadata::default()
        },
    )?;
    let f_edge = v.insert(
        Id::ROOT,
        b"edge.txt",
        Metadata {
            inode: 3,
            modified: ts0 - 298, // 4m 58s ago -> inside last5min at t0, exits after +5s
            ..Metadata::default()
        },
    )?;
    let f_future = v.insert(
        Id::ROOT,
        b"future.txt",
        Metadata {
            inode: 4,
            modified: ts0 + 3, // 3s in future -> outside last5min at t0, enters after +5s
            ..Metadata::default()
        },
    )?;

    // Rolling last5min at t0: only f_edge matches.
    let q0 = parse_at("file: dm:last5min", &t0)?;
    assert!(q0.is_time_dependent());
    assert_eq!(q0.initial_refresh_delay(), Some(ROLLING_MINUTE_REFRESH));
    assert_eq!(run_query(&v, &q0)?, vec![f_edge]);

    // Advance +5s: q0 is stale, re-parsed q1 drops f_edge and picks up f_future!
    let t1 = MockClock::at(2024, 2, 29, 23, 59, 55, 0);
    assert!(q0.is_stale(t1.now()));
    let q1 = parse_at("file: dm:last5min", &t1)?;
    assert_eq!(run_query(&v, &q1)?, vec![f_future]);

    // Rolling hour cadence is bounded at 60s.
    let q_hr = parse_at("file: dm:last1h", &t0)?;
    assert_eq!(q_hr.initial_refresh_delay(), Some(ROLLING_HOUR_REFRESH));

    // Calendar `today` on leap day 2024-02-29 expires in exactly 10 seconds at 2024-03-01 00:00:00.
    let q_today = parse_at("file: dm:today", &t0)?;
    assert_eq!(
        q_today.initial_refresh_delay(),
        Some(Duration::from_secs(10))
    );
    assert_eq!(run_query(&v, &q_today)?, vec![f_old, f_edge, f_future]);
    assert!(!q_today.is_stale(t1.now()));

    let t_march = MockClock::at(2024, 3, 1, 0, 0, 0, 0);
    assert!(q_today.is_stale(t_march.now()));
    let q_today_march = parse_at("file: dm:today", &t_march)?;
    assert_eq!(run_query(&v, &q_today_march)?, [] as [Id; 0]);
    let q_yest_march = parse_at("file: dm:yesterday", &t_march)?;
    assert_eq!(run_query(&v, &q_yest_march)?, vec![f_old, f_edge, f_future]);

    // DST spring-forward simulation: 2026-03-08 switches from UTC-5 to UTC-4 (23-hour day).
    let mut dst_clock = MockClock::at(2026, 3, 8, 1, 0, 0, -5 * 3600);
    dst_clock.dst_transition = Some((NaiveDate::from_ymd_opt(2026, 3, 9).unwrap(), -4 * 3600));
    let q_dst = parse_at("dm:today", &dst_clock)?;
    // 01:00 UTC-5 -> next midnight 00:00 UTC-4 is 22 hours (79,200s) away, not 23h.
    assert_eq!(
        q_dst.initial_refresh_delay(),
        Some(Duration::from_hours(22))
    );

    // Timezone offset change or backward clock jump immediately invalidates relative queries.
    let tz_shifted = MockClock::at(2024, 2, 29, 23, 59, 51, 3600);
    assert!(q_today.is_stale(tz_shifted.now()));
    let stepped_back = MockClock::at(2024, 2, 29, 23, 59, 40, 0);
    assert!(q_today.is_stale(stepped_back.now()));

    // Absolute date queries and plain queries never report time dependence or wakeups.
    for static_q in ["file: dm:2026-01..2026-06", "dm:>2026-01-01", "report"] {
        let q = parse_at(static_q, &t0)?;
        assert!(!q.is_time_dependent(), "{static_q}");
        assert_eq!(q.initial_refresh_delay(), None, "{static_q}");
        assert!(!q.is_stale(t_march.now()), "{static_q}");
    }

    // Compound AND / OR / NOT query picks the soonest expiry across all terms.
    let compound = parse_with_at(
        "(dm:thisyear | dm:last1h) !dm:last5min",
        Options::default(),
        &t0,
    )?;
    assert_eq!(
        compound.initial_refresh_delay(),
        Some(ROLLING_MINUTE_REFRESH)
    );
    Ok(())
}

#[test]
fn f018_06_size_units_boundaries_decimals_and_overflow_semantics() -> Result<()> {
    let mut v = VolumeIndex::new(
        Volume {
            id: VolumeId(1),
            mount: "/S".into(),
            name: "S".into(),
            uuid: "u-size".into(),
        },
        Metadata {
            inode: 1,
            flags: F::IS_DIR,
            ..Metadata::default()
        },
    )?;
    let add =
        |v: &mut VolumeIndex, name: &str, inode: u64, logical: u64, alloc: u64| -> Result<Id> {
            Ok(v.insert(
                Id::ROOT,
                name.as_bytes(),
                Metadata {
                    inode,
                    logical,
                    allocated: alloc,
                    ..Metadata::default()
                },
            )?)
        };
    let f0 = add(&mut v, "zero.bin", 2, 0, 0)?;
    let f1 = add(&mut v, "one.bin", 3, 1, 4096)?;
    let f1024 = add(&mut v, "one_kib.bin", 4, 1024, 4096)?;
    let f1536 = add(&mut v, "one_half_kib.bin", 5, 1536, 4096)?;
    let f1m = add(&mut v, "one_mib.bin", 6, 1024 * 1024, 4096)?;

    // Separate volume for u64::MAX so directory rollup sum stays within u64.
    let mut vmax = VolumeIndex::new(
        Volume {
            id: VolumeId(2),
            mount: "/Max".into(),
            name: "Max".into(),
            uuid: "u-max".into(),
        },
        Metadata {
            inode: 1,
            flags: F::IS_DIR,
            ..Metadata::default()
        },
    )?;
    let fmax = add(&mut vmax, "max.bin", 7, u64::MAX, 4096)?;

    // Binary 1024 powers remain identical across `kb/kib`, `mb/mib`, `gb/gib`, `tb/tib`.
    assert_eq!(run_query(&v, &parse("file: size:1kb")?)?, vec![f1024]);
    assert_eq!(run_query(&v, &parse("file: size:1kib")?)?, vec![f1024]);
    assert_eq!(run_query(&v, &parse("file: size:1.5kb")?)?, vec![f1536]);
    assert_eq!(run_query(&v, &parse("file: size:1mb")?)?, vec![f1m]);
    assert_eq!(run_query(&v, &parse("file: size:1mib")?)?, vec![f1m]);

    // Deterministic half-away-from-zero decimal rounding (`0.4b -> 0`, `0.5b -> 1`).
    assert_eq!(run_query(&v, &parse("file: size:0.4b")?)?, vec![f0]);
    assert_eq!(run_query(&v, &parse("file: size:0.5b")?)?, vec![f1]);
    // Half a byte in TiB needs 41 decimal places to express exactly.
    for (fraction, expected) in [
        ("00000000000045474735088646411895751953124", f0),
        ("00000000000045474735088646411895751953125", f1),
        ("000000000000454747350887", f1),
    ] {
        assert_eq!(
            run_query(&v, &parse(&format!("file: size:0.{fraction}tib"))?)?,
            vec![expected]
        );
    }

    // Closed inclusive range `..` vs strict `<` / `>` boundaries.
    assert_eq!(
        run_query(&v, &parse("file: size:1024..1536")?)?,
        vec![f1024, f1536]
    );
    assert_eq!(
        run_query(&v, &parse("file: size:>1024 size:<1mb")?)?,
        vec![f1536]
    );
    assert_eq!(run_query(&v, &parse("file: size:empty")?)?, vec![f0]);
    assert_eq!(run_query(&v, &parse("file: size:<0")?)?, Vec::<Id>::new());

    // Exact u64::MAX boundary works; overflow (integer or decimal) is rejected cleanly.
    assert_eq!(
        run_query(&vmax, &parse("file: size:18446744073709551615")?)?,
        vec![fmax]
    );
    assert_eq!(
        run_query(&vmax, &parse("file: size:>18446744073709551615")?)?,
        Vec::<Id>::new()
    );
    for invalid in [
        "size:18446744073709551616",
        "size:16777216tb",
        "size:16777216.0tb",
        "size:1.2.3kb",
        "size:.kb",
        "size:-1kb",
        "size:100mb..10mb",
        "size:10pb",
    ] {
        assert!(parse(invalid).is_err(), "expected error for {invalid}");
    }

    // Logical (`size:`) vs allocated (`alloc:`) remain distinct.
    assert_eq!(run_query(&v, &parse("file: alloc:0")?)?, vec![f0]);
    assert_eq!(
        run_query(&v, &parse("file: size:1mb alloc:4kb")?)?,
        vec![f1m]
    );
    Ok(())
}
