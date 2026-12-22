use super::{Expr, Options, ParseError, Query, parse_at, parse_with_at};
use crate::time::{DateDependency, QueryValidity, TimeSource};
use chrono::{DateTime, FixedOffset, NaiveDate};
use std::cell::OnceCell;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Text,
    Filter,
}
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{input:?}: {error}")]
pub struct QueryError {
    pub input: Input,
    pub error: ParseError,
}

struct Clock<'a, T: ?Sized>(&'a T, OnceCell<DateTime<FixedOffset>>);
impl<T: TimeSource + ?Sized> TimeSource for Clock<'_, T> {
    fn now(&self) -> DateTime<FixedOffset> {
        *self.1.get_or_init(|| self.0.now())
    }
    fn day_start(&self, date: NaiveDate) -> Option<i64> {
        self.0.day_start(date)
    }
}

/// Toolbar options affect the text only. Extension bytes are already folded by the index.
/// # Errors
/// Reports the original input and byte offset, without synthetic parentheses or prefixes.
pub fn combined_at(
    text: &str,
    options: Options,
    filter: &str,
    extension: Option<&[u8]>,
    source: &(impl TimeSource + ?Sized),
) -> Result<Query, QueryError> {
    let clock = Clock(source, OnceCell::new());
    // An empty search box need not add an empty conjunction around the
    // directory constraint for every candidate in a large index. Only the
    // item-kind switch applies to a filter, never the text matching modes.
    let filter_only = text.is_empty() && !filter.is_empty();
    let (primary, modes, input) = if filter_only {
        (
            filter,
            Options {
                directories: options.directories,
                ..Options::default()
            },
            Input::Filter,
        )
    } else {
        (text, options, Input::Text)
    };
    let mut query =
        parse_with_at(primary, modes, &clock).map_err(|error| QueryError { input, error })?;
    if !filter_only && !filter.is_empty() {
        let other = parse_at(filter, &clock).map_err(|error| QueryError {
            input: Input::Filter,
            error,
        })?;
        if other.validity.relative {
            let mut dependency = DateDependency::NONE;
            for v in [query.validity, other.validity] {
                dependency.merge(DateDependency {
                    relative: v.relative,
                    calendar_expires_at: v.calendar_expires_at,
                    rolling_interval: v.rolling_interval,
                });
            }
            query.validity = QueryValidity::from_parts(clock.now(), dependency);
        }
        query.expr = and(query.expr, other.expr);
    }
    if let Some(ext) = extension {
        query.expr = and(
            and(query.expr, Expr::Dir(false)),
            Expr::Ext(vec![ext.to_vec()]),
        );
    }
    Ok(query)
}

fn and(left: Expr, right: Expr) -> Expr {
    if matches!(&left,Expr::All(xs) if xs.is_empty()) {
        return right;
    }
    if matches!(&right,Expr::All(xs) if xs.is_empty()) {
        return left;
    }
    Expr::All(vec![left, right])
}
