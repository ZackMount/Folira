use chrono::{DateTime, Duration, Local, NaiveDate, NaiveTime, TimeZone};
use fs_events::{EventKind, LiveEvent, Origin, ProcessInfo};
use std::{cell::RefCell, path::PathBuf};

pub(super) enum Parsed {
    Event(LiveEvent),
    Unsupported,
    Invalid,
}
fn classify(name: &str) -> Option<EventKind> {
    use EventKind::{IoClose, IoFsync, IoOpen, IoRead, IoRename, IoStat, IoUnlink, IoWrite};
    let name = name.trim_end_matches('*');
    let base = name.split_once('[').map_or(name, |x| x.0);
    let mut buffer = [0; 40];
    let call = if base.bytes().any(|b| b.is_ascii_uppercase()) {
        let folded = buffer.get_mut(..base.len())?;
        folded.copy_from_slice(base.as_bytes());
        folded.make_ascii_lowercase();
        std::str::from_utf8(folded).expect("ASCII folding preserves UTF-8")
    } else {
        base
    };
    let call = call.strip_suffix("_nocancel").unwrap_or(call);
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

fn decimal(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    if bytes.len() > 19 {
        return bytes.iter().try_fold(0u64, |n, &b| {
            let digit = b.wrapping_sub(b'0');
            if digit > 9 {
                return None;
            }
            n.checked_mul(10)?.checked_add(u64::from(digit))
        });
    }
    let mut n = 0;
    for &b in bytes {
        let digit = b.wrapping_sub(b'0');
        if digit > 9 {
            return None;
        }
        n = n * 10 + u64::from(digit);
    }
    Some(n)
}
fn signed(text: &str) -> Option<i32> {
    if let Some(negative) = text.strip_prefix('-') {
        let n = decimal(negative)?;
        (n <= 1u64 << 31).then(|| 0u32.wrapping_sub(n as u32).cast_signed())
    } else {
        let n = decimal(text.strip_prefix('+').unwrap_or(text))?;
        (n >> 31 == 0).then_some(n as i32)
    }
}
fn micros(value: &str) -> Option<u64> {
    let (whole, fraction) = value.split_once('.')?;
    let powers = [1_000_000, 100_000, 10_000, 1000, 100, 10, 1];
    decimal(whole)?
        .checked_mul(1_000_000)?
        .checked_add(decimal(fraction)? * powers.get(fraction.len())?)
}
struct LocalDays {
    refreshed: i64,
    regular: Option<i64>,
    date: NaiveDate,
    offset: i32,
    days: [(NaiveDate, Option<i64>); 3],
}
impl LocalDays {
    fn new(date: NaiveDate, offset: i32, refreshed: i64) -> Self {
        let days = [-1, 0, 1].map(|day| {
            let d = date + Duration::days(day);
            let first = Local
                .from_local_datetime(&d.and_time(NaiveTime::MIN))
                .single();
            let last = Local
                .from_local_datetime(&d.and_hms_opt(23, 59, 59).expect("valid clock"))
                .single();
            let start = first
                .zip(last)
                .filter(|(a, b)| a.offset() == b.offset())
                .map(|(a, _)| a.timestamp_micros());
            (d, start)
        });
        let regular = days[0]
            .1
            .zip(days[1].1)
            .zip(days[2].1)
            .and_then(|((prev, today), next)| {
                (today - prev == 86_400_000_000 && next - today == 86_400_000_000).then_some(today)
            });
        Self {
            refreshed,
            regular,
            date,
            offset,
            days,
        }
    }
}
thread_local! {
    static LOCAL_DAYS: RefCell<Option<LocalDays>> = const { RefCell::new(None) };
}
fn timestamp(clock: &str, now: DateTime<Local>) -> Option<i64> {
    let [h0, h1, b':', m0, m1, b':', s0, s1, b'.', fraction @ ..] = clock.as_bytes() else {
        return None;
    };
    let [h0, h1, m0, m1, s0, s1] = [h0, h1, m0, m1, s0, s1].map(|b| b.wrapping_sub(b'0'));
    if h0 > 2
        || h1 > 9
        || m0 > 5
        || m1 > 9
        || s0 > 5
        || s1 > 9
        || fraction.is_empty()
        || fraction.len() > 6
    {
        return None;
    }
    let hour = u32::from(h0 * 10 + h1);
    if hour >= 24 {
        return None;
    }
    let minute = u32::from(m0 * 10 + m1);
    let second = u32::from(s0 * 10 + s1);
    let mut tick = 0;
    for &byte in fraction {
        let digit = byte.wrapping_sub(b'0');
        if digit > 9 {
            return None;
        }
        tick = tick * 10 + u32::from(digit);
    }
    let us = tick * [1_000_000, 100_000, 10_000, 1000, 100, 10, 1][fraction.len()];
    let within = i64::from(hour * 3600 + minute * 60 + second) * 1_000_000 + i64::from(us);
    LOCAL_DAYS.with_borrow_mut(|slot| {
        let now_second = now.timestamp();
        if slot.as_ref().is_none_or(|day| day.refreshed != now_second) {
            let date = now.date_naive();
            let offset = now.offset().local_minus_utc();
            if let Some(cache) = slot
                .as_mut()
                .filter(|cache| cache.date == date && cache.offset == offset)
            {
                cache.refreshed = now_second;
            } else {
                *slot = Some(LocalDays::new(date, offset, now_second));
            }
        }
        let now = now.timestamp_micros();
        let cache = slot.as_ref().expect("initialized days");
        if let Some(midnight) = cache.regular {
            let today = midnight + within;
            let difference = today - now;
            return Some(if difference >= 43_200_000_000 {
                today - 86_400_000_000
            } else if difference >= -43_200_000_000 {
                today
            } else {
                today + 86_400_000_000
            });
        }
        cache
            .days
            .iter()
            .flat_map(|&(d, start)| {
                if let Some(zero) = start {
                    return [Some(zero + within), None];
                }
                let time = d
                    .and_hms_micro_opt(hour, minute, second, us)
                    .expect("validated clock");
                let local = Local.from_local_datetime(&time);
                [local.earliest(), local.latest()].map(|v| v.map(|t| t.timestamp_micros()))
            })
            .flatten()
            .min_by_key(|&t| t.abs_diff(now))
    })
}
fn padding(text: &str) -> &str {
    let (words, _) = text.as_bytes().as_chunks::<8>();
    let skip = words
        .iter()
        .take_while(|&&word| word == *b"        ")
        .count()
        * 8;
    text[skip..].trim_start()
}
fn head(text: &str) -> (&str, &str) {
    let (first, rest) = text.split_once([' ', '\t']).unwrap_or((text, ""));
    (first, padding(rest))
}
#[derive(Default)]
struct Attributes {
    fd: Option<i32>,
    bytes: Option<u64>,
    errno: Option<i32>,
}
fn metadata(body: &str) -> Option<(&str, Attributes)> {
    let mut path = body;
    let mut attrs = Attributes::default();
    loop {
        if let Some(field) = path.strip_prefix('[')
            && let Some((num, rest)) = field.split_once(']')
            && rest.chars().next().is_none_or(char::is_whitespace)
            && !num.trim().is_empty()
            && num.trim().bytes().all(|b| b.is_ascii_digit())
        {
            if attrs.errno.is_none() {
                attrs.errno = Some(signed(num.trim())?);
            }
            path = padding(rest);
            continue;
        }
        let (attr, rest) = head(path);
        if attr.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
            && attr.as_bytes().get(1) == Some(&b'=')
            && attr.len() > 2
        {
            if let Some(raw) = attr.strip_prefix("F=")
                && attrs.fd.is_none()
            {
                attrs.fd = Some(signed(raw)?);
            }
            if let Some(raw) = attr.strip_prefix("B=")
                && attrs.bytes.is_none()
            {
                attrs.bytes = Some(
                    if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
                        match u64::from_str_radix(hex, 16) {
                            Ok(v) => v,
                            Err(_) => return None,
                        }
                    } else {
                        decimal(raw.strip_prefix('+').unwrap_or(raw))?
                    },
                );
            }
        } else if !attr
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .is_some_and(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphabetic() || b"_+-".contains(&b))
            })
        {
            return Some((path, attrs));
        }
        path = rest;
    }
}
fn fields(text: &str, now: DateTime<Local>) -> Option<Parsed> {
    let (clock, tail) = head(text.trim_start());
    let (call, rest) = head(tail);
    let timestamp_us = timestamp(clock, now)?;
    let (body, tid) = rest.trim_end().rsplit_once('.')?;
    let thread_id = decimal(tid)?;
    // The elapsed field precedes the process name, which can contain spaces.
    let mut waited = false;
    let mut cursor = body;
    let (path, name, elapsed_us) = loop {
        let (token, next) = head(cursor);
        if token.is_empty() {
            return None;
        }
        if token.as_bytes().first().is_some_and(u8::is_ascii_digit)
            && let Some(elapsed) = micros(token.strip_suffix('W').unwrap_or(token))
        {
            let proc = if let Some(next) = next
                .strip_prefix('W')
                .filter(|s| s.starts_with(char::is_whitespace))
            {
                waited = true;
                padding(next)
            } else {
                next
            };
            if !proc.is_empty() {
                waited |= token.ends_with('W');
                let end = body.len() - cursor.len();
                break (body[..end].trim(), proc.trim_end(), elapsed);
            }
        }
        cursor = next;
    };
    let Some(kind) = classify(call) else {
        return Some(Parsed::Unsupported);
    };
    let (path, attrs) = metadata(path)?;
    Some(Parsed::Event(LiveEvent {
        timestamp_us,
        kind,
        path: PathBuf::from(path),
        origin: Origin::Deep(ProcessInfo {
            name: name.into(),
            thread_id,
            pid: None,
            syscall: call.into(),
            descriptor: attrs.fd,
            io_bytes: attrs.bytes,
            elapsed_us,
            errno: attrs.errno,
            waited,
        }),
    }))
}
pub(super) fn line(text: &str, now: DateTime<Local>) -> Parsed {
    fields(text, now).unwrap_or(Parsed::Invalid)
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
