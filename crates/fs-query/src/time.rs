//! Reference wall-clock abstraction and query time-dependency validity tracking.
//!
//! All relative time predicates (`dm:` / `dc:`) within a single query share one captured
//! wall-clock timestamp and timezone offset. Calendar predicates expire at their exact next
//! local calendar boundary; rolling minute/hour windows refresh on bounded cadences.

use chrono::{DateTime, FixedOffset, Local, NaiveDate, TimeZone};
use std::time::Duration;

/// Bounded maximum staleness for rolling minute queries (`last5min`, `30min`) while visible.
pub const ROLLING_MINUTE_REFRESH: Duration = Duration::from_secs(5);
/// Bounded maximum staleness for rolling hour queries (`last1h`, `24h`) while visible.
pub const ROLLING_HOUR_REFRESH: Duration = Duration::from_secs(60);

/// Wall-clock and local calendar boundary provider.
///
/// Production code uses [`LocalTimeSource`]; tests inject deterministic clocks covering
/// midnight rollovers, month/year/leap-day transitions, DST shifts, clock jumps, and sleep.
pub trait TimeSource {
    /// Current wall-clock instant with the active local UTC offset.
    fn now(&self) -> DateTime<FixedOffset>;

    /// Unix timestamp (seconds) of local midnight `00:00:00` on `date`.
    fn day_start(&self, date: NaiveDate) -> Option<i64>;
}

/// System wall-clock and local timezone provider backed by `chrono::Local`.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalTimeSource;

impl TimeSource for LocalTimeSource {
    fn now(&self) -> DateTime<FixedOffset> {
        Local::now().fixed_offset()
    }

    fn day_start(&self, date: NaiveDate) -> Option<i64> {
        let naive = date.and_hms_opt(0, 0, 0)?;
        Some(Local.from_local_datetime(&naive).earliest()?.timestamp())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DateDependency {
    pub relative: bool,
    pub calendar_expires_at: Option<i64>,
    pub rolling_interval: Option<Duration>,
}

impl DateDependency {
    pub(crate) const NONE: Self = Self {
        relative: false,
        calendar_expires_at: None,
        rolling_interval: None,
    };

    pub(crate) fn merge(&mut self, other: Self) {
        self.relative |= other.relative;
        self.calendar_expires_at = match (self.calendar_expires_at, other.calendar_expires_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self.rolling_interval = match (self.rolling_interval, other.rolling_interval) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
}

/// Time validity metadata computed once when parsing a [`crate::parser::Query`].
///
/// Queries without relative date expressions report `relative == false` and return `None`
/// from [`Self::next_refresh_delay`], incurring zero background timer wakeups.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueryValidity {
    pub relative: bool,
    pub parsed_at: i64,
    pub tz_offset_secs: i32,
    pub calendar_expires_at: Option<i64>,
    pub rolling_interval: Option<Duration>,
}

impl QueryValidity {
    pub(crate) fn from_parts(now: DateTime<FixedOffset>, dep: DateDependency) -> Self {
        Self {
            relative: dep.relative,
            parsed_at: now.timestamp(),
            tz_offset_secs: now.offset().local_minus_utc(),
            calendar_expires_at: dep.calendar_expires_at,
            rolling_interval: dep.rolling_interval,
        }
    }

    /// Delay until this query's relative date bounds must be re-evaluated at `now`.
    ///
    /// Returns `None` for non-relative queries (absolute dates or non-date queries).
    /// Returns `Some(Duration::ZERO)` when already stale (expired boundary, elapsed rolling
    /// cadence, timezone/DST offset change, or wall-clock jump backward).
    #[must_use]
    pub fn next_refresh_delay(&self, now: DateTime<FixedOffset>) -> Option<Duration> {
        if !self.relative {
            return None;
        }
        let now_ts = now.timestamp();
        if now.offset().local_minus_utc() != self.tz_offset_secs || now_ts < self.parsed_at {
            return Some(Duration::ZERO);
        }
        let mut soonest: Option<Duration> = None;
        if let Some(exp) = self.calendar_expires_at {
            if now_ts >= exp {
                return Some(Duration::ZERO);
            }
            let rem = Duration::from_secs((exp - now_ts).cast_unsigned());
            soonest = Some(rem);
        }
        if let Some(interval) = self.rolling_interval {
            let elapsed = (now_ts - self.parsed_at).cast_unsigned();
            let iv_secs = interval.as_secs();
            if elapsed >= iv_secs {
                return Some(Duration::ZERO);
            }
            let rem = Duration::from_secs(iv_secs - elapsed);
            soonest = Some(soonest.map_or(rem, |s| s.min(rem)));
        }
        soonest
    }

    /// Initial refresh delay measured from `self.parsed_at` right after parsing.
    #[must_use]
    pub fn initial_refresh_delay(&self) -> Option<Duration> {
        if !self.relative {
            return None;
        }
        let mut soonest: Option<Duration> = None;
        if let Some(exp) = self.calendar_expires_at {
            let secs = exp.saturating_sub(self.parsed_at).max(0).cast_unsigned();
            soonest = Some(Duration::from_secs(secs));
        }
        if let Some(interval) = self.rolling_interval {
            soonest = Some(soonest.map_or(interval, |s| s.min(interval)));
        }
        soonest
    }

    /// Returns `true` when this query is time-dependent and its bounds are stale at `now`.
    #[must_use]
    pub fn is_stale(&self, now: DateTime<FixedOffset>) -> bool {
        self.next_refresh_delay(now).is_some_and(|d| d.is_zero())
    }
}
