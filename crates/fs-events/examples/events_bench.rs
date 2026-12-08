#![forbid(unsafe_code)]
use fs_events::{EventKind, EventStore, Filter, Format, LiveEvent, Origin, Source};
use std::{
    hint::black_box,
    time::{Duration, Instant},
};
fn report(label: &str, mut times: Vec<Duration>) {
    times.sort_unstable();
    println!(
        "{label} n=20 median {:?}, p95 {:?}",
        (times[9] + times[10]) / 2,
        times[18]
    );
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut store = EventStore::default();
    let mut ingest = vec![];
    let mut filter = vec![];
    let mut page = vec![];
    for round in 0..20u64 {
        store.set_filter(Filter::default());
        let start = Instant::now();
        for i in 0..100_000 {
            let id = round * 100_000 + i;
            store.push(LiveEvent {
                timestamp_us: 1_800_000_000_000_000 + id.cast_signed(),
                kind: EventKind::Modified,
                path: format!("/Users/fixture/目录 {}/document-{i}.txt", i % 100).into(),
                origin: Origin::Journal {
                    volume: 0,
                    id,
                    flags: 0x1000,
                    replay: false,
                    ext_id: 1,
                    before: Some(i),
                    after: Some(i + 1),
                },
            });
        }
        ingest.push(start.elapsed());
        let start = Instant::now();
        store.set_filter(Filter::new(
            Source::Journal,
            EventKind::Modified.bit(),
            r"目录 [0-9]/document-.*\.txt$",
            true,
            "",
        )?);
        filter.push(start.elapsed());
        assert_eq!(store.len(), (round as usize + 1) * 10_000);
        assert!(store.used_bytes() <= store.max_bytes());
        let start = Instant::now();
        for j in 0..1000 {
            for i in 0..40 {
                black_box(store.row(j * 9 + i));
            }
        }
        page.push(start.elapsed() / 1000);
    }
    report("100k append including path construction", ingest);
    report("100k regex rebuild", filter);
    report("40 row lookup", page);
    println!("retained={} evicted={}", store.total(), store.evicted);
    store.set_filter(Filter::default());
    let snapshot = store.snapshot();
    let dir = tempfile::tempdir()?;
    for format in [Format::Csv, Format::Json] {
        let path = dir.path().join(format.extension());
        let mut samples = vec![];
        for _ in 0..20 {
            let start = Instant::now();
            fs_events::export(&path, format, &snapshot)?;
            samples.push(start.elapsed());
        }
        report(format.extension(), samples);
    }
    Ok(())
}
