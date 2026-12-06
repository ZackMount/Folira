use chrono::{DateTime, Duration, Local, NaiveTime, TimeZone};
use fs_events::{EventKind, LiveEvent, Origin, ProcessInfo};
use regex::Regex;
use std::{path::PathBuf, sync::LazyLock};

static LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\s*(\d\d:\d\d:\d\d\.\d{1,6})\s+(\S+)\s+(?:(.*?)\s+)?(\d+\.\d{1,6})\s*(W)?\s+(.+)\.(\d+)\s*$",
    )
    .expect("wide trace grammar")
});
// Only consume leading metadata. A truncated path can start in the middle
// of a component, and a filename may itself contain "B=" or brackets.
static ATTRS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:[A-Z]=\S+|\([A-Z_+a-z-]+\)|\[\s*\d+\s*\])(?:\s+|$))*")
        .expect("trace metadata")
});
static ERRNO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[\s*(\d+)\s*\]").expect("errno grammar"));
pub(super) enum Parsed {
    Event(LiveEvent),
    Unsupported,
    Invalid,
}
fn classify(name: &str) -> Option<EventKind> {
    use EventKind::{IoClose, IoFsync, IoOpen, IoRead, IoRename, IoStat, IoUnlink, IoWrite};
    let name = name.trim_end_matches('*').to_ascii_lowercase();
    let base = name.split_once('[').map_or(name.as_str(), |x| x.0);
    let call = base.strip_suffix("_nocancel").unwrap_or(base);
    Some(match call {
        "read" | "pread" | "readv" | "preadv" | "rddata" | "rdmeta" => IoRead,
        "write" | "pwrite" | "writev" | "pwritev" | "wrdata" | "wrmeta" => IoWrite,
        "open" | "openat" | "open_extended" | "open_dprotected_np" | "openat_dprotected_np" => {
            IoOpen
        }
        "close" | "close_guarded" => IoClose,
        "stat" | "stat64" | "lstat" | "lstat64" | "fstat" | "fstat64" | "fstatat" | "fstatat64"
        | "statfs" | "statfs64" | "getattrlist" | "getattrlistbulk" => IoStat,
        "fsync" | "fdatasync" => IoFsync,
        "rename" | "renameat" | "renameatx_np" | "renamex_np" => IoRename,
        "unlink" | "unlinkat" => IoUnlink,
        _ => return None,
    })
}
fn micros(value: &str) -> Option<u64> {
    let (whole, fraction) = value.split_once('.')?;
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(fraction.parse::<u64>().ok()? * 10u64.pow(6 - fraction.len() as u32))
}
fn timestamp(clock: &str, now: DateTime<Local>) -> Option<i64> {
    let time = NaiveTime::parse_from_str(clock, "%H:%M:%S%.f").ok()?;
    // Wide output omits the date and UTC offset. Choose the nearest real local
    // instant, including both occurrences of a repeated hour at the DST boundary.
    let date = now.date_naive();
    [-1, 0, 1]
        .into_iter()
        .filter_map(|day| date.checked_add_signed(Duration::days(day)))
        .flat_map(|d| {
            let t = Local.from_local_datetime(&d.and_time(time));
            [t.earliest(), t.latest()]
        })
        .flatten()
        .min_by_key(|t| (t.timestamp_micros() - now.timestamp_micros()).unsigned_abs())
        .map(|t| t.timestamp_micros())
}
fn fields(c: &regex::Captures<'_>, kind: EventKind, now: DateTime<Local>) -> Option<LiveEvent> {
    let body = c.get(3).map_or("", |m| m.as_str().trim());
    let (attrs, path) = body.split_at(
        ATTRS
            .find(body)
            .expect("zero or more metadata fields")
            .end(),
    );
    let descriptor = match attrs.split_whitespace().find_map(|s| s.strip_prefix("F=")) {
        Some(raw) => Some(raw.parse().ok()?),
        None => None,
    };
    let io_bytes = match attrs.split_whitespace().find_map(|s| s.strip_prefix("B=")) {
        None => None,
        Some(raw) => Some(
            if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
                u64::from_str_radix(hex, 16).ok()?
            } else {
                raw.parse().ok()?
            },
        ),
    };
    let errno = match ERRNO.captures(attrs) {
        Some(e) => Some(e[1].parse().ok()?),
        None => None,
    };
    let name = c[6].trim();
    if name.is_empty() {
        return None;
    }
    Some(LiveEvent {
        timestamp_us: timestamp(&c[1], now)?,
        kind,
        path: PathBuf::from(path),
        origin: Origin::Deep(ProcessInfo {
            name: name.into(),
            thread_id: c[7].parse().ok()?,
            pid: None,
            syscall: c[2].into(),
            descriptor,
            io_bytes,
            elapsed_us: micros(&c[4])?,
            errno,
            waited: c.get(5).is_some(),
        }),
    })
}
pub(super) fn line(text: &str, now: DateTime<Local>) -> Parsed {
    let Some(c) = LINE.captures(text) else {
        return Parsed::Invalid;
    };
    let Some(kind) = classify(&c[2]) else {
        return Parsed::Unsupported;
    };
    fields(&c, kind, now).map_or(Parsed::Invalid, Parsed::Event)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;
    fn sample(s: &str) -> LiveEvent {
        let Parsed::Event(e) = line(s, Local::now()) else {
            panic!("expected trace event: {s}")
        };
        e
    }
    #[test]
    fn captured_wide_output_preserves_partial_path_and_thread_identity() {
        let rows: Vec<_> = include_str!("../../tests/fixtures/fs_usage.txt")
            .lines()
            .map(sample)
            .collect();
        assert_eq!(
            rows[0].path,
            PathBuf::from("private/tmp/aefs-m4.E1JkuM/watch/AetherM4Probe second sample.txt")
        );
        for (row, (kind, bytes, elapsed)) in rows.iter().zip([
            (EventKind::IoOpen, None, 116),
            (EventKind::IoWrite, Some(4096), 27),
            (EventKind::IoRead, Some(4096), 3),
        ]) {
            let p = row.process().unwrap();
            assert_eq!(row.kind, kind);
            assert_eq!(p.thread_id, 30_942_940);
            assert_eq!(p.pid, None);
            assert_eq!(p.name, "Python");
            assert_eq!(p.descriptor, Some(3));
            assert_eq!(p.io_bytes, bytes);
            assert_eq!(p.elapsed_us, elapsed);
            assert_eq!(row.size_delta(), None);
        }
        assert!(rows[2].path.as_os_str().is_empty());
    }
    #[test]
    fn long_names_wait_errors_and_decimal_bytes() {
        let event = sample(
            "09:31:22.000001  pread_nocancel F=22 B=512 [  13] /tmp/中文 B=7 [4].txt  0.123456 W Long Process.Name.Worker.9999999999",
        );
        let p = event.process().unwrap();
        assert_eq!(p.name, "Long Process.Name.Worker");
        assert_eq!(p.errno, Some(13));
        assert_eq!(p.io_bytes, Some(512));
        assert!(p.waited);
        assert_eq!(p.elapsed_us, 123_456);
        assert_eq!(event.path, PathBuf::from("/tmp/中文 B=7 [4].txt"));
        for (call, kind) in [
            ("pwrite", EventKind::IoWrite),
            ("rename", EventKind::IoRename),
            ("unlink", EventKind::IoUnlink),
            ("stat64", EventKind::IoStat),
            ("fsync", EventKind::IoFsync),
            ("close", EventKind::IoClose),
            ("openat", EventKind::IoOpen),
            ("RdData[A]", EventKind::IoRead),
        ] {
            assert_eq!(
                sample(&format!("01:02:03.100001 {call} F=4 0.01W app.4")).kind,
                kind
            );
        }
    }
    #[test]
    fn midnight_rollover_and_invalid_lines() {
        let now = Local
            .with_ymd_and_hms(2026, 12, 5, 0, 0, 1)
            .single()
            .unwrap();
        let t = DateTime::from_timestamp_micros(timestamp("23:59:59.999999", now).unwrap())
            .unwrap()
            .with_timezone(&Local);
        assert_eq!(t.date_naive(), now.date_naive().pred_opt().unwrap());
        assert_eq!(t.nanosecond(), 999_999_000);
        for bad in [
            "",
            "garbage",
            "11:22:33.000000 read B=0xno 0.1 app.3",
            "25:00:00.100000 open /tmp/x 0.02 app.3",
            "11:11:11.111111 close F=x 0.1 app.3",
            "11:11:11.111111 open /x 0.1 missing-id",
        ] {
            assert!(matches!(line(bad, now), Parsed::Invalid), "{bad}");
        }
        assert!(matches!(
            line("11:11:11.111111 mmap F=2 0.010000 app.1", now),
            Parsed::Unsupported
        ));
    }
}

#[cfg(all(test, not(debug_assertions)))]
#[test]
fn release_parse_captured_lines() {
    let lines: Vec<_> = include_str!("../../tests/fixtures/fs_usage.txt")
        .lines()
        .collect();
    let mut samples = vec![];
    let now = Local::now();
    for _ in 0..20 {
        let start = std::time::Instant::now();
        for i in 0..100_000 {
            assert!(matches!(
                std::hint::black_box(line(lines[i % lines.len()], now)),
                Parsed::Event(_)
            ));
        }
        samples.push(start.elapsed());
    }
    samples.sort_unstable();
    println!(
        "parse 100k wide lines n=20 median {:?} p95 {:?}",
        (samples[9] + samples[10]) / 2,
        samples[18]
    );
}
