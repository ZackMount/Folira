#![forbid(unsafe_code)]
use fs_index::{
    EntryFlags, EntryId, Metadata, Volume, VolumeId, VolumeIndex,
    sort::{SortColumn as Col, SortOrder as Order},
};
use fs_query::{
    executor::{Generation, Matches, Search},
    parser::parse,
};
use std::{
    error::Error,
    hint::black_box,
    process::Command,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
fn rss(stage: &str) -> Result<()> {
    let out = Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()?;
    if !out.status.success() {
        return Err("ps failed".into());
    }
    println!(
        "{stage} RSS {} KiB",
        std::str::from_utf8(&out.stdout)?.trim()
    );
    Ok(())
}
fn report(label: &str, mut samples: Vec<Duration>) {
    samples.sort_unstable();
    let n = samples.len();
    println!(
        "{label} n={n} median {:?} p95 {:?}",
        (samples[(n - 1) / 2] + samples[n / 2]) / 2,
        samples[(95 * n).div_ceil(100) - 1]
    );
}
fn make() -> Result<VolumeIndex> {
    use std::io::Write;
    let volume = Volume {
        id: VolumeId(1),
        mount: "/bench".into(),
        uuid: "synthetic".into(),
        name: "bench".into(),
    };
    let mut v = VolumeIndex::new(volume, Metadata::default())?;
    v.reserve(2_999_999, 2_999_999 * 22);
    let mut buf = Vec::with_capacity(32);
    let mut parent = EntryId::ROOT;
    let mut state = 13u64;
    for i in 1..3_000_000u64 {
        buf.clear();
        let dir = i % 101 == 1;
        let ext = ["txt", "jpg", "mov", "pdf", "log"][i as usize % 5];
        write!(buf, "document-{i:09}.{ext}")?;
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let logical = state >> 33;
        let m = Metadata {
            inode: i,
            logical,
            allocated: logical.next_multiple_of(4096),
            modified: 1_600_000_000 + i.cast_signed(),
            created: 1_600_000_000,
            flags: if dir {
                EntryFlags::IS_DIR
            } else {
                EntryFlags::empty()
            },
        };
        if dir {
            parent = v.insert(EntryId::ROOT, &buf, m)?;
        } else {
            v.insert(parent, &buf, m)?;
        }
    }
    Ok(v)
}
fn main() -> Result<()> {
    let v = make()?;
    if std::env::args().nth(1).as_deref() == Some("resident") {
        rss("index")?;
        black_box(v.sorted(Col::AllocSize, Order::Desc));
        rss("one desktop view")?;
        black_box(v.sorted(Col::LogicalSize, Order::Desc));
        rss("two desktop views")?;
        for col in [Col::Name, Col::Extension] {
            let start = Instant::now();
            black_box(v.sorted(col, Order::Asc));
            println!("{col:?} cold {:?}", start.elapsed());
        }
        rss("after switching through four columns")?;
        black_box(&v);
        return Ok(());
    }
    if let Some(path) = std::env::args_os().nth(1) {
        v.save(std::path::Path::new(&path))?;
        return Ok(());
    }
    rss("index")?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("bench.idx");
    let mut saves = vec![];
    for _ in 0..10 {
        let start = Instant::now();
        v.save(&path)?;
        saves.push(start.elapsed());
    }
    report("save", saves);
    println!("snapshot bytes {}", path.metadata()?.len());
    let volume = v.volume.clone();
    drop(v);
    let mut loads = vec![];
    let mut sorts = vec![];
    let mut logical = vec![];
    let mut modified = vec![];
    for _ in 0..10 {
        let start = Instant::now();
        let x = VolumeIndex::load(volume.clone(), &path)?;
        loads.push(start.elapsed());
        let start = Instant::now();
        black_box(x.sorted(Col::AllocSize, Order::Desc));
        sorts.push(start.elapsed());
        let start = Instant::now();
        black_box(x.sorted(Col::LogicalSize, Order::Desc));
        logical.push(start.elapsed());
        let start = Instant::now();
        black_box(x.sorted(Col::Modified, Order::Desc));
        modified.push(start.elapsed());
    }
    report("load", loads);
    report("cold allocated", sorts);
    report("cold logical", logical);
    report("cold modified", modified);
    let mut v = VolumeIndex::load(volume, &path)?;
    v.warm_numeric();
    rss("three numeric views")?;
    let g = Generation::default();
    let mut full = vec![];
    let mut narrow = vec![];
    let mut cached = vec![];
    for i in 0..20 {
        let mut search = Search::default();
        for (s, times) in [
            ("", &mut cached),
            ("001 ext:jpg size:>500mb", &mut full),
            ("0012 ext:jpg size:>500mb", &mut narrow),
        ] {
            let column = if s.is_empty() {
                [Col::LogicalSize, Col::Modified, Col::AllocSize][i % 3]
            } else {
                Col::AllocSize
            };
            let start = Instant::now();
            let q = parse(s)?;
            let hits = match search.run(&v, &q, column, Order::Desc, &g, g.next())? {
                Matches::Cached(rows) => rows.len(),
                Matches::Filtered(ids) | Matches::Scored { ids, .. } => ids.len(),
            };
            times.push(start.elapsed());
            if i == 0 {
                println!("{s:?} hits={hits}");
            }
        }
    }
    report("cached", cached);
    report("full", full);
    report("narrow", narrow);
    rss("after queries")?;
    Ok(())
}
