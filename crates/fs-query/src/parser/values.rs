use super::Field;
use crate::time::{
    DateDependency, LocalTimeSource, ROLLING_HOUR_REFRESH, ROLLING_MINUTE_REFRESH, TimeSource,
};
use chrono::{DateTime, Datelike, Days, FixedOffset, Months, NaiveDate};

pub(super) fn range_at(
    f: Field,
    s: &str,
    now: DateTime<FixedOffset>,
    source: &(impl TimeSource + ?Sized),
) -> Option<(i128, i128, DateDependency)> {
    let value = |x: &str| -> Option<(i128, i128, DateDependency)> {
        if matches!(f, Field::Modified | Field::Created) {
            return dates_at(x, now, source);
        }
        let n = if f == Field::Depth {
            i128::from(x.parse::<u16>().ok()?)
        } else {
            i128::from(size(x)?)
        };
        Some((n, n, DateDependency::NONE))
    };
    if let Some((a, b)) = s.split_once("..") {
        let (l, _, mut dep) = value(a)?;
        let (_, h, dep_b) = value(b)?;
        dep.merge(dep_b);
        return (l <= h).then_some((l, h, dep));
    }
    for op in [">=", "<=", ">", "<", "==", "="] {
        if let Some(x) = s.strip_prefix(op) {
            let (l, h, dep) = value(x)?;
            let (lo, hi) = match op {
                ">=" => (l, i128::MAX),
                "<=" => (i128::MIN, h),
                ">" => (h + 1, i128::MAX),
                "<" => (i128::MIN, l - 1),
                _ => (l, h),
            };
            return Some((lo, hi, dep));
        }
    }
    value(s)
}

/// Exact integer/decimal byte-size parser.
///
/// Both `kb/mb/gb/tb` and `kib/mib/gib/tib` use binary powers of 1024 for backward
/// compatibility. Fractional inputs use exact `u128` arithmetic with deterministic
/// half-away-from-zero rounding and reject any result exceeding `u64::MAX`.
pub(crate) fn size(s: &str) -> Option<u64> {
    if s.eq_ignore_ascii_case("empty") {
        return Some(0);
    }
    let i = s
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(s.len());
    let num = &s[..i];
    if num.is_empty() || num == "." {
        return None;
    }
    let power = match s[i..].to_ascii_lowercase().as_str() {
        "" | "b" => 0,
        "k" | "kb" | "kib" => 1,
        "m" | "mb" | "mib" => 2,
        "g" | "gb" | "gib" => 3,
        "t" | "tb" | "tib" => 4,
        _ => return None,
    };
    let mult = 1024u128.pow(power);
    let Some((int_str, frac_str)) = num.split_once('.') else {
        let int_val = num.parse::<u128>().ok()?;
        return u64::try_from(int_val.checked_mul(mult)?).ok();
    };
    if frac_str.contains('.') {
        return None;
    }
    let int_val: u128 = if int_str.is_empty() {
        0
    } else {
        int_str.parse().ok()?
    };
    let int_bytes = int_val.checked_mul(mult)?;
    let frac_bytes = if frac_str.is_empty() {
        0
    } else {
        let trimmed = frac_str.trim_end_matches('0');
        if trimmed.is_empty() {
            0
        } else {
            let take = trimmed.len().min(18);
            let frac_val: u128 = trimmed[..take].parse().ok()?;
            let scale = 10u128.pow(take as u32);
            let numer = frac_val.checked_mul(mult)?;
            let quot = numer / scale;
            let rem = numer % scale;
            let round_up = rem.checked_mul(2)? >= scale;
            quot + u128::from(round_up)
        }
    };
    u64::try_from(int_bytes.checked_add(frac_bytes)?).ok()
}

fn day_start(source: &(impl TimeSource + ?Sized), d: NaiveDate) -> Option<i128> {
    source.day_start(d).map(i128::from)
}

fn relative_date(
    lower: &str,
    now: DateTime<FixedOffset>,
    today: NaiveDate,
    source: &(impl TimeSource + ?Sized),
) -> Option<(i128, i128, DateDependency)> {
    let body = lower
        .strip_prefix("last")
        .or_else(|| lower.strip_prefix("past"))
        .unwrap_or(lower);
    let split = body.find(|c: char| !c.is_ascii_digit())?;
    if split == 0 || split == body.len() {
        return None;
    }
    let n: u32 = body[..split].parse().ok()?;
    if n == 0 || n > 10_000 {
        return None;
    }
    let unit = &body[split..];
    match unit {
        "min" | "mins" | "minute" | "minutes" => {
            let now_ts = i128::from(now.timestamp());
            Some((
                now_ts - i128::from(n) * 60,
                now_ts,
                DateDependency {
                    relative: true,
                    calendar_expires_at: None,
                    rolling_interval: Some(ROLLING_MINUTE_REFRESH),
                },
            ))
        }
        "h" | "hr" | "hrs" | "hour" | "hours" => {
            let now_ts = i128::from(now.timestamp());
            Some((
                now_ts - i128::from(n) * 3600,
                now_ts,
                DateDependency {
                    relative: true,
                    calendar_expires_at: None,
                    rolling_interval: Some(ROLLING_HOUR_REFRESH),
                },
            ))
        }
        "d" | "day" | "days" => {
            let a = today.checked_sub_days(Days::new(u64::from(n - 1)))?;
            let b = today.succ_opt()?;
            let end_ts = source.day_start(b)?;
            Some((
                day_start(source, a)?,
                i128::from(end_ts) - 1,
                DateDependency {
                    relative: true,
                    calendar_expires_at: Some(end_ts),
                    rolling_interval: None,
                },
            ))
        }
        "w" | "wk" | "wks" | "week" | "weeks" => {
            let days = u64::from(n).checked_mul(7)?;
            let a = today.checked_sub_days(Days::new(days - 1))?;
            let b = today.succ_opt()?;
            let end_ts = source.day_start(b)?;
            Some((
                day_start(source, a)?,
                i128::from(end_ts) - 1,
                DateDependency {
                    relative: true,
                    calendar_expires_at: Some(end_ts),
                    rolling_interval: None,
                },
            ))
        }
        "m" | "mo" | "mos" | "mon" | "month" | "months" => {
            let a = today.checked_sub_months(Months::new(n))?;
            let b = today.succ_opt()?;
            let end_ts = source.day_start(b)?;
            Some((
                day_start(source, a)?,
                i128::from(end_ts) - 1,
                DateDependency {
                    relative: true,
                    calendar_expires_at: Some(end_ts),
                    rolling_interval: None,
                },
            ))
        }
        "y" | "yr" | "yrs" | "year" | "years" => {
            let months = n.checked_mul(12)?;
            let a = today.checked_sub_months(Months::new(months))?;
            let b = today.succ_opt()?;
            let end_ts = source.day_start(b)?;
            Some((
                day_start(source, a)?,
                i128::from(end_ts) - 1,
                DateDependency {
                    relative: true,
                    calendar_expires_at: Some(end_ts),
                    rolling_interval: None,
                },
            ))
        }
        _ => None,
    }
}

fn calendar_date(s: &str) -> Option<(NaiveDate, NaiveDate)> {
    let normalized = s.replace('/', "-");
    if normalized.len() == 4 && normalized.bytes().all(|b| b.is_ascii_digit()) {
        let year: i32 = normalized.parse().ok()?;
        return Some((
            NaiveDate::from_ymd_opt(year, 1, 1)?,
            NaiveDate::from_ymd_opt(year + 1, 1, 1)?,
        ));
    }
    if normalized.len() == 7 {
        let d = NaiveDate::parse_from_str(&format!("{normalized}-01"), "%Y-%m-%d").ok()?;
        return Some((d, d.checked_add_months(Months::new(1))?));
    }
    let d = NaiveDate::parse_from_str(&normalized, "%Y-%m-%d").ok()?;
    Some((d, d.succ_opt()?))
}

pub(super) fn dates_at(
    s: &str,
    now: DateTime<FixedOffset>,
    source: &(impl TimeSource + ?Sized),
) -> Option<(i128, i128, DateDependency)> {
    let lower = s.to_ascii_lowercase();
    let today = now.date_naive();
    let jan = |y| NaiveDate::from_ymd_opt(y, 1, 1);
    let this_week_start =
        today.checked_sub_days(Days::new(u64::from(today.weekday().num_days_from_monday())))?;
    let this_month_start = NaiveDate::from_ymd_opt(today.year(), today.month(), 1)?;

    let (a, b, expires_date) = match lower.as_str() {
        "today" => {
            let next_day = today.succ_opt()?;
            (today, next_day, Some(next_day))
        }
        "yesterday" => (today.pred_opt()?, today, Some(today.succ_opt()?)),
        "thisweek" => {
            let next_day = today.succ_opt()?;
            (this_week_start, next_day, Some(next_day))
        }
        "lastweek" => (
            this_week_start.checked_sub_days(Days::new(7))?,
            this_week_start,
            Some(this_week_start.checked_add_days(Days::new(7))?),
        ),
        "thismonth" => {
            let next_month = this_month_start.checked_add_months(Months::new(1))?;
            (this_month_start, next_month, Some(next_month))
        }
        "lastmonth" => (
            this_month_start.checked_sub_months(Months::new(1))?,
            this_month_start,
            Some(this_month_start.checked_add_months(Months::new(1))?),
        ),
        "thisyear" => {
            let next_year = jan(today.year() + 1)?;
            (jan(today.year())?, next_year, Some(next_year))
        }
        "lastyear" => (
            jan(today.year() - 1)?,
            jan(today.year())?,
            Some(jan(today.year() + 1)?),
        ),
        _ => {
            if let Some(rel) = relative_date(&lower, now, today, source) {
                return Some(rel);
            }
            let (a, b) = calendar_date(&lower)?;
            (a, b, None)
        }
    };
    let dep = if let Some(exp) = expires_date {
        DateDependency {
            relative: true,
            calendar_expires_at: Some(source.day_start(exp)?),
            rolling_interval: None,
        }
    } else {
        DateDependency::NONE
    };
    Some((day_start(source, a)?, day_start(source, b)? - 1, dep))
}

pub(crate) fn dates(s: &str) -> Option<(i128, i128)> {
    let source = LocalTimeSource;
    let now = source.now();
    let (l, h, _) = dates_at(s, now, &source)?;
    Some((l, h))
}
