mod combined;
mod conflict;
pub use combined::{Input, QueryError, combined_at};
mod highlights;
mod syntax;
mod values;
pub use syntax::{Syntax, operand, syntax};

pub use crate::glob::has_wildcard as is_glob;
pub use highlights::Highlights;

use crate::{
    glob::{Glob, has_wildcard},
    time::{DateDependency, LocalTimeSource, QueryValidity, TimeSource},
};
use chrono::{DateTime, FixedOffset};
use values::range_at;
pub(crate) use values::{dates, size};
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("byte {offset}: {message}")]
pub struct ParseError {
    pub offset: usize,
    pub message: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub(crate) expr: Expr,
    validity: QueryValidity,
}

impl Query {
    #[must_use]
    pub const fn validity(&self) -> QueryValidity {
        self.validity
    }

    #[must_use]
    pub const fn is_time_dependent(&self) -> bool {
        self.validity.relative
    }

    #[must_use]
    pub fn initial_refresh_delay(&self) -> Option<std::time::Duration> {
        self.validity.initial_refresh_delay()
    }

    #[must_use]
    pub fn next_refresh_delay(&self, now: DateTime<FixedOffset>) -> Option<std::time::Duration> {
        self.validity.next_refresh_delay(now)
    }

    #[must_use]
    pub fn is_stale(&self, now: DateTime<FixedOffset>) -> bool {
        self.validity.is_stale(now)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Expr {
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
    Dir(bool),
    Dataless,
    Flag(fs_index::EntryFlags),
    Trashed,
    CreatedUnknown,
    Ext(Vec<Vec<u8>>),
    Number(Field, i128, i128),
    Text(Target, Vec<u8>),
    Glob(Target, Glob),
    Regex(Pattern),
    Dup(bool),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Size,
    Alloc,
    Modified,
    Created,
    Depth,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Name,
    FuzzyName,
    TypoName,
    FuzzyTypoName,
    Case,
    Path,
    CasePath,
    Parent,
}
#[derive(Clone, Debug)]
pub(crate) struct Pattern(pub regex::bytes::Regex);
impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_str() == other.0.as_str()
    }
}
impl Eq for Pattern {}
struct Parser<'a, T: TimeSource + ?Sized> {
    s: &'a str,
    pos: usize,
    fuzzy: bool,
    typo: bool,
    now: Option<DateTime<FixedOffset>>,
    time: &'a T,
    time_dep: DateDependency,
    trace: Option<&'a mut Vec<Syntax>>,
}
impl<T: TimeSource + ?Sized> Parser<'_, T> {
    fn error(&self, message: &str) -> ParseError {
        ParseError {
            offset: self.pos,
            message: message.into(),
        }
    }
    fn peek(&self) -> Option<char> {
        self.s[self.pos..].chars().next()
    }
    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += c.len_utf8();
            true
        } else {
            false
        }
    }
    fn space(&mut self) -> bool {
        let start = self.pos;
        while let Some(c) = self.peek().filter(|c| c.is_whitespace()) {
            self.pos += c.len_utf8();
        }
        self.pos != start
    }
    fn or(&mut self, depth: u8) -> Result<Expr, ParseError> {
        let first = self.and(depth)?;
        if !self.eat('|') {
            return Ok(first);
        }
        let mut items = vec![first];
        loop {
            items.push(self.and(depth)?);
            if !self.eat('|') {
                break;
            }
        }
        if let Some(nodes) = &mut self.trace {
            let parts = nodes.split_off(nodes.len() - items.len());
            nodes.push(Syntax::Any(parts));
        }
        Ok(Expr::Any(items))
    }
    fn and(&mut self, depth: u8) -> Result<Expr, ParseError> {
        self.space();
        let mut items = vec![self.unary(depth)?];
        while self.space() && !matches!(self.peek(), None | Some('|' | ')')) {
            items.push(self.unary(depth)?);
        }
        if items.len() == 1 {
            Ok(items.remove(0))
        } else {
            if let Some(nodes) = &mut self.trace {
                let parts = nodes.split_off(nodes.len() - items.len());
                nodes.push(Syntax::All(parts));
            }
            Ok(Expr::All(items))
        }
    }
    fn unary(&mut self, depth: u8) -> Result<Expr, ParseError> {
        if depth >= 64 {
            return Err(self.error("nesting limit"));
        }
        self.space();
        if self.eat('!') {
            let expr = self.unary(depth + 1)?;
            if let Some(nodes) = &mut self.trace {
                let child = nodes.pop().expect("parsed operand");
                nodes.push(Syntax::Not(Box::new(child)));
            }
            return Ok(Expr::Not(Box::new(expr)));
        }
        if self.eat('(') {
            let e = self.or(depth + 1)?;
            if !self.eat(')') {
                return Err(self.error("expected )"));
            }
            return Ok(e);
        }
        let start = self.pos;
        let mut token = String::new();
        let mut quoted = false;
        let mut saw_quote = false;
        let mut colon = None;
        while let Some(c) = self.peek() {
            if !quoted && (c.is_whitespace() || "()|".contains(c)) {
                break;
            }
            self.pos += c.len_utf8();
            if c == '"' {
                quoted = !quoted;
                saw_quote = true;
                continue;
            }
            if quoted && c == '\\' && self.eat('"') {
                token.push('"');
                continue;
            }
            if !quoted && c == ':' && colon.is_none() {
                // Quotes and escapes disappear from the decoded token. Error
                // offsets must still address the original UTF-8 input.
                colon = Some((token.len(), self.pos));
            }
            token.push(c);
        }
        if quoted {
            return Err(self.error("unterminated quote"));
        }
        if token.is_empty() {
            return Err(self.error("expected term"));
        }
        let (key, value) = colon.map_or(("", token.as_str()), |(i, _)| {
            (&token[..i], &token[i + 1..])
        });
        let (expr, dep) = term(
            key,
            value,
            self.fuzzy && !saw_quote,
            self.typo && !saw_quote,
            &mut self.now,
            self.time,
        )
        .map_err(|message| ParseError {
            offset: colon.map_or(start, |(_, pos)| pos),
            message,
        })?;
        if let Some(nodes) = &mut self.trace {
            nodes.push(Syntax::Term {
                raw: self.s[start..self.pos].into(),
                key: key.into(),
                value: value.into(),
                quoted: saw_quote,
            });
        }
        self.time_dep.merge(dep);
        Ok(expr)
    }
}
/// # Errors
/// Reports the UTF-8 byte offset of malformed syntax or predicates.
pub fn parse(s: &str) -> Result<Query, ParseError> {
    parse_at(s, &LocalTimeSource)
}
/// Parse a query using an explicit reference clock and timezone source.
///
/// # Errors
/// Reports the UTF-8 byte offset of malformed syntax or predicates.
pub fn parse_at(s: &str, source: &(impl TimeSource + ?Sized)) -> Result<Query, ParseError> {
    parse_expr(s, false, false, source)
}
fn parse_expr<T: TimeSource + ?Sized>(
    s: &str,
    fuzzy: bool,
    typo: bool,
    source: &T,
) -> Result<Query, ParseError> {
    parse_recording(s, fuzzy, typo, source, None)
}

fn parse_recording<T: TimeSource + ?Sized>(
    s: &str,
    fuzzy: bool,
    typo: bool,
    source: &T,
    trace: Option<&mut Vec<Syntax>>,
) -> Result<Query, ParseError> {
    let mut p = Parser {
        trace,
        s,
        pos: 0,
        fuzzy,
        typo,
        now: None,
        time: source,
        time_dep: DateDependency::NONE,
    };
    p.space();
    if p.peek().is_none() {
        return Ok(Query {
            expr: Expr::All(vec![]),
            validity: QueryValidity::default(),
        });
    }
    let expr = p.or(0)?;
    if p.peek().is_some() {
        return Err(p.error("unexpected token"));
    }
    let validity = match p.now {
        Some(now) if p.time_dep.relative => QueryValidity::from_parts(now, p.time_dep),
        _ => QueryValidity::default(),
    };
    Ok(Query { expr, validity })
}
fn empty_value_term(key: &str) -> Result<Expr, String> {
    match key {
        "file" => Ok(Expr::Dir(false)),
        "folder" | "dir" => Ok(Expr::Dir(true)),
        "dataless" => Ok(Expr::Dataless),
        "hidden" => Ok(Expr::Flag(fs_index::EntryFlags::IS_HIDDEN)),
        "symlink" | "link" => Ok(Expr::Flag(fs_index::EntryFlags::IS_SYMLINK)),
        "trashed" => Ok(Expr::Trashed),
        "empty" => Ok(Expr::Number(Field::Size, 0, 0)),
        "ext" | "type" | "size" | "alloc" | "disk" | "dm" | "modified" | "date" | "mtime"
        | "dc" | "created" | "birthtime" | "depth" | "dup" | "regex" | "ww" | "case" | "path"
        | "parent" | "typo" => Err("missing value".into()),
        _ => Err(format!("unknown or invalid modifier {key}")),
    }
}

fn plain_or_path_term(k: &str, value: &str, fuzzy_plain: bool, typo_plain: bool) -> Expr {
    let t = match k {
        "parent" => Target::Parent,
        "path" => Target::Path,
        _ if value.contains('/') => Target::Path,
        _ if fuzzy_plain && typo_plain => Target::FuzzyTypoName,
        _ if typo_plain => Target::TypoName,
        _ if fuzzy_plain => Target::FuzzyName,
        _ => Target::Name,
    };
    if has_wildcard(value) {
        let path_mode = matches!(t, Target::Path | Target::Parent);
        let glob_target = if matches!(
            t,
            Target::FuzzyName | Target::TypoName | Target::FuzzyTypoName
        ) {
            Target::Name
        } else {
            t
        };
        Expr::Glob(glob_target, Glob::compile(value, path_mode, false))
    } else {
        Expr::Text(t, fs_index::fold(value.as_bytes()))
    }
}

fn term<T: TimeSource + ?Sized>(
    key: &str,
    value: &str,
    fuzzy_plain: bool,
    typo_plain: bool,
    now: &mut Option<DateTime<FixedOffset>>,
    source: &T,
) -> Result<(Expr, DateDependency), String> {
    let key = key.to_ascii_lowercase();
    let k = key.as_str();
    if value.is_empty() {
        return Ok((empty_value_term(k)?, DateDependency::NONE));
    }
    match k {
        "ext" | "type" => {
            let xs: Vec<_> = value
                .split([';', ','])
                .map(|s| fs_index::fold(s.trim_start_matches('.').as_bytes()))
                .collect();
            if xs.iter().any(Vec::is_empty) {
                return Err("empty extension".into());
            }
            Ok((Expr::Ext(xs), DateDependency::NONE))
        }
        "size" | "alloc" | "disk" | "dm" | "modified" | "date" | "mtime" | "dc" | "created"
        | "birthtime" | "depth" => {
            let f = match k {
                "size" => Field::Size,
                "alloc" | "disk" => Field::Alloc,
                "dm" | "modified" | "date" | "mtime" => Field::Modified,
                "dc" | "created" | "birthtime" => Field::Created,
                _ => Field::Depth,
            };
            if f == Field::Created && value.eq_ignore_ascii_case("unknown") {
                return Ok((Expr::CreatedUnknown, DateDependency::NONE));
            }
            let reference_now = if matches!(f, Field::Modified | Field::Created) {
                *now.get_or_insert_with(|| source.now())
            } else {
                DateTime::UNIX_EPOCH.fixed_offset()
            };
            let (a, b, dep) =
                range_at(f, value, reference_now, source).ok_or("invalid comparison or range")?;
            Ok((Expr::Number(f, a, b), dep))
        }
        "dup" if value.eq_ignore_ascii_case("name") || value.eq_ignore_ascii_case("size") => Ok((
            Expr::Dup(value.eq_ignore_ascii_case("name")),
            DateDependency::NONE,
        )),
        "regex" | "ww" => {
            let pattern = if k == "ww" {
                format!(r"(?i)\b{}\b", regex::escape(value))
            } else {
                format!("(?i){value}")
            };
            regex::bytes::Regex::new(&pattern)
                .map(|r| (Expr::Regex(Pattern(r)), DateDependency::NONE))
                .map_err(|e| e.to_string())
        }
        "case" => {
            let target = if value.contains('/') {
                Target::CasePath
            } else {
                Target::Case
            };
            let expr = if has_wildcard(value) {
                Expr::Glob(
                    target,
                    Glob::compile(value, target == Target::CasePath, true),
                )
            } else {
                Expr::Text(target, fs_index::nfc(value.as_bytes()))
            };
            Ok((expr, DateDependency::NONE))
        }
        "typo" => {
            let target = if fuzzy_plain {
                Target::FuzzyTypoName
            } else {
                Target::TypoName
            };
            Ok((
                Expr::Text(target, fs_index::fold(value.as_bytes())),
                DateDependency::NONE,
            ))
        }
        "" | "path" | "parent" => Ok((
            plain_or_path_term(k, value, fuzzy_plain, typo_plain),
            DateDependency::NONE,
        )),
        _ => Err(format!("unknown or invalid modifier {key}")),
    }
}

/// Optional typo-tolerance mode for plain search terms (opt-in; off by default).
#[derive(
    serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash,
)]
pub enum TypoMode {
    #[default]
    Off,
    /// Allow up to 1 OSA edit (substitution, adjacent transposition, insertion, deletion).
    Edit1,
}

impl TypoMode {
    #[must_use]
    pub const fn is_enabled(self) -> bool {
        matches!(self, Self::Edit1)
    }
}

#[derive(
    serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash,
)]
#[serde(default)]
pub struct Options {
    pub case: bool,
    pub regex: bool,
    pub directories: Option<bool>,
    pub fuzzy: bool,
    pub typo: TypoMode,
}
/// # Errors
/// Reports syntax offsets in the original input, including raw regular expressions.
pub fn parse_with(s: &str, options: Options) -> Result<Query, ParseError> {
    parse_with_at(s, options, &LocalTimeSource)
}
/// Parse a query with toolbar options using a single reference clock snapshot.
///
/// # Errors
/// Reports syntax offsets in the original input, including raw regular expressions.
pub fn parse_with_at(
    s: &str,
    options: Options,
    source: &(impl TimeSource + ?Sized),
) -> Result<Query, ParseError> {
    let (expr, validity) = if s.is_empty() {
        (Expr::All(vec![]), QueryValidity::default())
    } else if options.regex {
        // Include flags in the pattern identity used by incremental narrowing.
        let pattern = regex::bytes::Regex::new(&format!(
            "{}{s}",
            if options.case { "(?-i)" } else { "(?i)" }
        ))
        .map_err(|e| ParseError {
            offset: 0,
            message: e.to_string(),
        })?;
        (Expr::Regex(Pattern(pattern)), QueryValidity::default())
    } else if options.case {
        let target = if s.contains('/') {
            Target::CasePath
        } else {
            Target::Case
        };
        let expr = if has_wildcard(s) {
            Expr::Glob(target, Glob::compile(s, target == Target::CasePath, true))
        } else {
            Expr::Text(target, fs_index::nfc(s.as_bytes()))
        };
        (expr, QueryValidity::default())
    } else {
        let parsed = parse_expr(s, options.fuzzy, options.typo.is_enabled(), source)?;
        (parsed.expr, parsed.validity)
    };
    Ok(Query {
        expr: if let Some(dir) = options.directories {
            Expr::All(vec![Expr::Dir(dir), expr])
        } else {
            expr
        },
        validity,
    })
}

impl Query {
    #[must_use]
    pub fn depends_on_trash(&self) -> bool {
        fn has_trash(expr: &Expr) -> bool {
            match expr {
                Expr::Trashed => true,
                Expr::All(xs) | Expr::Any(xs) => xs.iter().any(has_trash),
                Expr::Not(x) => has_trash(x),
                _ => false,
            }
        }
        has_trash(&self.expr)
    }

    #[must_use]
    pub fn affected(
        &self,
        before: fs_index::sort::Changes,
        after: fs_index::sort::Changes,
    ) -> bool {
        fn depends(expr: &Expr, b: fs_index::sort::Changes, a: fs_index::sort::Changes) -> bool {
            match expr {
                Expr::All(terms) | Expr::Any(terms) => terms.iter().any(|t| depends(t, b, a)),
                Expr::Not(t) => depends(t, b, a),
                Expr::Number(Field::Size, ..) | Expr::Dup(false) => a.logical != b.logical,
                Expr::Number(Field::Alloc, ..) => a.allocated != b.allocated,
                Expr::Number(Field::Modified, ..) => a.modified != b.modified,
                Expr::Number(Field::Created, ..) | Expr::CreatedUnknown => a.created != b.created,
                Expr::Dataless => a.dataless != b.dataless,
                Expr::Flag(_) => a.flags != b.flags,
                _ => false,
            }
        }
        before.entries != after.entries || depends(&self.expr, before, after)
    }
}
