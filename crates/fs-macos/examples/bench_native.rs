#![forbid(unsafe_code)]
//! F018-09 Dataset C benchmark: real macOS filesystem scans (read-only system directories) plus
//! isolated `tempfile` incremental `FSEvents` convergence, journal batch commit & lock-hold latency,
//! gap repair throughput, and file-operation (APFS clone / move) throughput.

use fs_events::RawFsEvent;
use fs_index::{EntryId as Id, VolumeId};
use fs_macos::{
    actions::{PasteSource, paste_sources_into_dir},
    apfs,
    coordinator::{IndexCoordinator, State},
    scanner::{ScanProgress, scan},
};
use std::{
    error::Error,
    fmt::Write as _,
    fs,
    path::Path,
    process::Command,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn rss_kib() -> Result<u64> {
    let out = Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()?;
    Ok(std::str::from_utf8(&out.stdout)?.trim().parse()?)
}

fn summarize(samples: &mut [Duration]) -> (f64, f64) {
    samples.sort_unstable();
    let n = samples.len();
    let median = (samples[(n - 1) / 2] + samples[n / 2]) / 2;
    let p95 = samples[(95 * n).div_ceil(100) - 1];
    (median.as_secs_f64() * 1e6, p95.as_secs_f64() * 1e6)
}

struct ScanBench {
    path: String,
    files: u32,
    dirs: u32,
    total_entries: usize,
    errors: usize,
    median_ms: f64,
    p95_ms: f64,
    entries_per_sec: f64,
    rss_kib: u64,
}

fn bench_real_scan(path: &str, iters: usize) -> Result<ScanBench> {
    let vol = apfs::volume(VolumeId(1), Path::new(path))?;
    let mut samples = Vec::with_capacity(iters);
    let mut last_files = 0;
    let mut last_dirs = 0;
    let mut last_total = 0;
    let mut last_errors = 0;
    let mut peak_rss = 0;
    for _ in 0..iters {
        let t = Instant::now();
        let res = scan(vol.clone(), &ScanProgress::default())?;
        samples.push(t.elapsed());
        let totals = res.index.totals(Id::ROOT);
        last_files = totals.files;
        last_dirs = totals.dirs + 1;
        last_total = res.index.count();
        last_errors = res.errors.len();
        peak_rss = peak_rss.max(rss_kib()?);
    }
    let (med_micros, tail_micros) = summarize(&mut samples);
    let median_ms = med_micros / 1000.0;
    let p95_ms = tail_micros / 1000.0;
    let eps = last_total as f64 / (median_ms / 1000.0);
    println!(
        "[real_scan] {path}: entries={last_total} (files={last_files}, dirs={last_dirs}) errors={last_errors} median={median_ms:.2}ms p95={p95_ms:.2}ms rate={eps:.0}/s rss={peak_rss} KiB"
    );
    Ok(ScanBench {
        path: path.into(),
        files: last_files,
        dirs: last_dirs,
        total_entries: last_total,
        errors: last_errors,
        median_ms,
        p95_ms,
        entries_per_sec: eps,
        rss_kib: peak_rss,
    })
}

fn bench_file_ops(base: &Path, out: &mut Vec<(String, usize, f64, f64)>) -> Result<()> {
    let ops_src = base.join("ops_src");
    let ops_dst = base.join("ops_dst");
    let ops_mv = base.join("ops_mv");
    fs::create_dir_all(&ops_src)?;
    fs::create_dir_all(&ops_dst)?;
    fs::create_dir_all(&ops_mv)?;
    let mut sources = Vec::with_capacity(200);
    for i in 0..200usize {
        let p = ops_src.join(format!("doc_{i:03}.bin"));
        fs::write(&p, vec![7u8; 4096])?;
        sources.push(PasteSource::from(p));
    }
    let cancel = AtomicBool::new(false);
    let t_copy = Instant::now();
    let copied = paste_sources_into_dir(&sources, &ops_dst, false, &cancel)?;
    let copy_us = t_copy.elapsed().as_secs_f64() * 1e6;
    assert_eq!(copied.succeeded.len(), 200);

    let mv_sources: Vec<PasteSource> = copied
        .succeeded
        .into_iter()
        .map(PasteSource::from)
        .collect();
    let t_move = Instant::now();
    let moved = paste_sources_into_dir(&mv_sources, &ops_mv, true, &cancel)?;
    let move_us = t_move.elapsed().as_secs_f64() * 1e6;
    assert_eq!(moved.succeeded.len(), 200);
    println!("[file_ops] 200_files: copy_apfs_clone={copy_us:.1}us move_same_vol={move_us:.1}us");
    out.push(("file_ops_copy_200_us".into(), 1, copy_us, copy_us));
    out.push(("file_ops_move_200_us".into(), 1, move_us, move_us));
    Ok(())
}

fn bench_incremental_and_ops() -> Result<Vec<(String, usize, f64, f64)>> {
    let mut out = Vec::new();
    let tmp = tempfile::tempdir()?;
    let base = tmp.path().canonicalize()?;
    let root = base.join("watched");
    fs::create_dir_all(&root)?;
    let snap = base.join("bench.idx");
    let vol = apfs::volume(VolumeId(2), &root)?;
    let mut coord = IndexCoordinator::open(vol, &snap, &ScanProgress::default())?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while coord.state != State::Live {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() || !coord.pump(rem)? {
            break;
        }
    }

    let mut live_lat = Vec::with_capacity(10);
    for i in 0..10usize {
        let name = format!("live_{i}.txt");
        let file = root.join(&name);
        let t = Instant::now();
        fs::write(&file, b"hello-fsevents")?;
        let d = Instant::now() + Duration::from_secs(5);
        while coord.index.child(Id::ROOT, name.as_bytes()).is_none() {
            let rem = d.saturating_duration_since(Instant::now());
            if rem.is_zero() || !coord.pump(rem)? {
                return Err("live FSEvents latency timeout".into());
            }
        }
        live_lat.push(t.elapsed());
    }
    let (m, p) = summarize(&mut live_lat);
    println!("[fsevents] live_create_convergence: n=10 median={m:.1}us p95={p:.1}us");
    out.push(("fsevents_live_create_us".into(), 10, m, p));

    let batch_dir = root.join("batch_1000");
    fs::create_dir_all(&batch_dir)?;
    let mut events = Vec::with_capacity(1000);
    let fid = coord.index.last_fsevent_id;
    for i in 0..1000usize {
        let p = batch_dir.join(format!("f_{i:04}.rs"));
        fs::write(&p, b"fn item() {}")?;
        events.push(RawFsEvent {
            id: fid,
            flags: 0x1_0100,
            path: p,
        });
    }
    coord.apply(&[RawFsEvent {
        id: fid,
        flags: 0x2_0100,
        path: batch_dir.clone(),
    }])?;
    for i in 0..1000usize {
        fs::write(batch_dir.join(format!("f_{i:04}.rs")), b"fn item() { 42 }")?;
    }
    let t_plan = Instant::now();
    let probes = coord.plan(&events);
    let plan_us = t_plan.elapsed().as_secs_f64() * 1e6;
    let t_inspect = Instant::now();
    let obs: Vec<_> = probes
        .into_iter()
        .map(fs_macos::coordinator::Probe::inspect)
        .collect::<std::io::Result<_>>()?;
    let inspect_us = t_inspect.elapsed().as_secs_f64() * 1e6;
    let owners = coord.resolve_hardlinks(&obs);
    let t_commit = Instant::now();
    let _ = coord.commit_prepared(obs, owners)?;
    let commit_us = t_commit.elapsed().as_secs_f64() * 1e6;
    println!(
        "[journal] batch_1000_update: plan={plan_us:.1}us inspect_offlock={inspect_us:.1}us commit_writelock={commit_us:.1}us"
    );
    out.push(("journal_1000_plan_us".into(), 1, plan_us, plan_us));
    out.push((
        "journal_1000_inspect_offlock_us".into(),
        1,
        inspect_us,
        inspect_us,
    ));
    out.push((
        "journal_1000_commit_writelock_us".into(),
        1,
        commit_us,
        commit_us,
    ));

    let mut repair_samples = Vec::with_capacity(5);
    for _ in 0..5 {
        let t = Instant::now();
        coord.apply(&[RawFsEvent {
            id: fid,
            flags: 0x1 | 0x2,
            path: batch_dir.clone(),
        }])?;
        repair_samples.push(t.elapsed());
    }
    let (m, p) = summarize(&mut repair_samples);
    println!("[repair] gap_1000_entries: n=5 median={m:.1}us p95={p:.1}us");
    out.push(("gap_repair_1000_us".into(), 5, m, p));

    bench_file_ops(&base, &mut out)?;
    Ok(out)
}

fn main() -> Result<()> {
    let json_out = std::env::args().skip_while(|a| a != "--json").nth(1);

    let mut scans = Vec::new();
    for path in ["/usr/share", "/System/Library/Frameworks"] {
        if Path::new(path).is_dir() {
            scans.push(bench_real_scan(path, 5)?);
        }
    }
    let native = bench_incremental_and_ops()?;

    if let Some(path) = json_out {
        let mut s = String::from("{\n  \"real_scans\": [\n");
        for (i, sc) in scans.iter().enumerate() {
            let comma = if i + 1 < scans.len() { "," } else { "" };
            let _ = writeln!(
                s,
                "    {{\"path\":\"{}\",\"files\":{},\"dirs\":{},\"total_entries\":{},\"errors\":{},\"median_ms\":{:.2},\"p95_ms\":{:.2},\"entries_per_sec\":{:.0},\"rss_kib\":{}}}{comma}",
                sc.path,
                sc.files,
                sc.dirs,
                sc.total_entries,
                sc.errors,
                sc.median_ms,
                sc.p95_ms,
                sc.entries_per_sec,
                sc.rss_kib
            );
        }
        s.push_str("  ],\n  \"native_ops\": [\n");
        for (i, (name, n, med, p95)) in native.iter().enumerate() {
            let comma = if i + 1 < native.len() { "," } else { "" };
            let _ = writeln!(
                s,
                "    {{\"name\":\"{name}\",\"n\":{n},\"median_us\":{med:.2},\"p95_us\":{p95:.2}}}{comma}"
            );
        }
        s.push_str("  ]\n}\n");
        fs::write(path, s)?;
    }
    Ok(())
}
