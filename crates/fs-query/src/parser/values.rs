use super::Field;
use chrono::{Datelike, Days, Local, Months, NaiveDate, TimeZone};

pub(super) fn range(f: Field, s: &str) -> Option<(i128, i128)> {
    let value = |x: &str| -> Option<(i128, i128)> {
        if f == Field::Modified {
            return dates(x);
        }
        let n = if f == Field::Depth {
            i128::from(x.parse::<u16>().ok()?)
        } else {
            i128::from(size(x)?)
        };
        Some((n, n))
    };
    if let Some((a, b)) = s.split_once("..") {
        let (l, h) = (value(a)?.0, value(b)?.1);
        return (l <= h).then_some((l, h));
    }
    for op in [">=", "<=", ">", "<", "==", "="] {
        if let Some(x) = s.strip_prefix(op) {
            let (l, h) = value(x)?;
            return Some(match op {
                ">=" => (l, i128::MAX),
                "<=" => (i128::MIN, h),
                ">" => (h + 1, i128::MAX),
                "<" => (i128::MIN, l - 1),
                _ => (l, h),
            });
        }
    }
    value(s)
}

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
    let mult = 1024u64.pow(power);
    if !num.contains('.') {
        return num.parse::<u64>().ok()?.checked_mul(mult);
    }
    let val: f64 = num.parse().ok()?;
    if !val.is_finite() || val < 0. {
        return None;
    }
    let scaled = (val * mult as f64).round();
    if scaled > u64::MAX as f64 {
        return None;
    }
    Some(scaled as u64)
}

fn day_start(d: NaiveDate) -> Option<i128> {
    Some(i128::from(
        Local
            .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
            .earliest()?
            .timestamp(),
    ))
}

fn relative_date(lower: &str, today: NaiveDate) -> Option<(i128, i128)> {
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
            let now = i128::from(Local::now().timestamp());
            Some((now - i128::from(n) * 60, now))
        }
        "h" | "hr" | "hrs" | "hour" | "hours" => {
            let now = i128::from(Local::now().timestamp());
            Some((now - i128::from(n) * 3600, now))
        }
        "d" | "day" | "days" => {
            let a = today.checked_sub_days(Days::new(u64::from(n - 1)))?;
            let b = today.succ_opt()?;
            Some((day_start(a)?, day_start(b)? - 1))
        }
        "w" | "wk" | "wks" | "week" | "weeks" => {
            let days = u64::from(n).checked_mul(7)?;
            let a = today.checked_sub_days(Days::new(days - 1))?;
            let b = today.succ_opt()?;
            Some((day_start(a)?, day_start(b)? - 1))
        }
        "m" | "mo" | "mos" | "mon" | "month" | "months" => {
            let a = today.checked_sub_months(Months::new(n))?;
            let b = today.succ_opt()?;
            Some((day_start(a)?, day_start(b)? - 1))
        }
        "y" | "yr" | "yrs" | "year" | "years" => {
            let months = n.checked_mul(12)?;
            let a = today.checked_sub_months(Months::new(months))?;
            let b = today.succ_opt()?;
            Some((day_start(a)?, day_start(b)? - 1))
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

pub(crate) fn dates(s: &str) -> Option<(i128, i128)> {
    let lower = s.to_ascii_lowercase();
    let today = Local::now().date_naive();
    let jan = |y| NaiveDate::from_ymd_opt(y, 1, 1);
    let this_week_start =
        today.checked_sub_days(Days::new(u64::from(today.weekday().num_days_from_monday())))?;
    let this_month_start = NaiveDate::from_ymd_opt(today.year(), today.month(), 1)?;

    let (a, b) = match lower.as_str() {
        "today" => (today, today.succ_opt()?),
        "yesterday" => (today.pred_opt()?, today),
        "thisweek" => (this_week_start, today.succ_opt()?),
        "lastweek" => (
            this_week_start.checked_sub_days(Days::new(7))?,
            this_week_start,
        ),
        "thismonth" => (
            this_month_start,
            this_month_start.checked_add_months(Months::new(1))?,
        ),
        "lastmonth" => (
            this_month_start.checked_sub_months(Months::new(1))?,
            this_month_start,
        ),
        "thisyear" => (jan(today.year())?, jan(today.year() + 1)?),
        "lastyear" => (jan(today.year() - 1)?, jan(today.year())?),
        _ => {
            if let Some(rel) = relative_date(&lower, today) {
                return Some(rel);
            }
            calendar_date(&lower)?
        }
    };
    Some((day_start(a)?, day_start(b)? - 1))
}
