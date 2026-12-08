mod values;

use crate::glob::{Glob, has_wildcard};
use values::range;
pub(crate) use values::{dates, size};
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("byte {offset}: {message}")]
pub struct ParseError {
    pub offset: usize,
    pub message: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query(pub(crate) Expr);
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Expr {
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
    Dir(bool),
    Dataless,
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
    Depth,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Name,
    FuzzyName,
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
struct Parser<'a> {
    s: &'a str,
    pos: usize,
    fuzzy: bool,
}
impl Parser<'_> {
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
            Ok(Expr::All(items))
        }
    }
    fn unary(&mut self, depth: u8) -> Result<Expr, ParseError> {
        if depth >= 64 {
            return Err(self.error("nesting limit"));
        }
        self.space();
        if self.eat('!') {
            return Ok(Expr::Not(Box::new(self.unary(depth + 1)?)));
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
                colon = Some(token.len());
            }
            token.push(c);
        }
        if quoted {
            return Err(self.error("unterminated quote"));
        }
        if token.is_empty() {
            return Err(self.error("expected term"));
        }
        let (key, value) = colon.map_or(("", token.as_str()), |i| (&token[..i], &token[i + 1..]));
        term(key, value, self.fuzzy && !saw_quote).map_err(|message| ParseError {
            offset: start + colon.map_or(0, |i| i + 1),
            message,
        })
    }
}
/// # Errors
/// Reports the UTF-8 byte offset of malformed syntax or predicates.
pub fn parse(s: &str) -> Result<Query, ParseError> {
    parse_expr(s, false)
}
fn parse_expr(s: &str, fuzzy: bool) -> Result<Query, ParseError> {
    let mut p = Parser { s, pos: 0, fuzzy };
    p.space();
    if p.peek().is_none() {
        return Ok(Query(Expr::All(vec![])));
    }
    let e = p.or(0)?;
    if p.peek().is_some() {
        return Err(p.error("unexpected token"));
    }
    Ok(Query(e))
}
fn term(key: &str, value: &str, fuzzy_plain: bool) -> Result<Expr, String> {
    let key = key.to_ascii_lowercase();
    let k = key.as_str();
    if value.is_empty() {
        return match k {
            "file" => Ok(Expr::Dir(false)),
            "folder" | "dir" => Ok(Expr::Dir(true)),
            "dataless" => Ok(Expr::Dataless),
            "empty" => Ok(Expr::Number(Field::Size, 0, 0)),
            "ext" | "type" | "size" | "alloc" | "disk" | "dm" | "modified" | "date" | "mtime"
            | "depth" | "dup" | "regex" | "ww" | "case" | "path" | "parent" => {
                Err("missing value".into())
            }
            _ => Err(format!("unknown or invalid modifier {key}")),
        };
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
            Ok(Expr::Ext(xs))
        }
        "size" | "alloc" | "disk" | "dm" | "modified" | "date" | "mtime" | "depth" => {
            let f = match k {
                "size" => Field::Size,
                "alloc" | "disk" => Field::Alloc,
                "dm" | "modified" | "date" | "mtime" => Field::Modified,
                _ => Field::Depth,
            };
            let (a, b) = range(f, value).ok_or("invalid comparison or range")?;
            Ok(Expr::Number(f, a, b))
        }
        "dup" if value.eq_ignore_ascii_case("name") || value.eq_ignore_ascii_case("size") => {
            Ok(Expr::Dup(value.eq_ignore_ascii_case("name")))
        }
        "regex" | "ww" => {
            let pattern = if k == "ww" {
                format!(r"(?i)\b{}\b", regex::escape(value))
            } else {
                format!("(?i){value}")
            };
            regex::bytes::Regex::new(&pattern)
                .map(|r| Expr::Regex(Pattern(r)))
                .map_err(|e| e.to_string())
        }
        "case" => {
            if has_wildcard(value) {
                Ok(Expr::Glob(Target::Case, Glob::compile(value, false, true)))
            } else {
                Ok(Expr::Text(Target::Case, value.as_bytes().to_vec()))
            }
        }
        "" | "path" | "parent" => {
            let t = match k {
                "parent" => Target::Parent,
                "path" => Target::Path,
                _ if value.contains('/') => Target::Path,
                _ if fuzzy_plain => Target::FuzzyName,
                _ => Target::Name,
            };
            if has_wildcard(value) {
                let path_mode = matches!(t, Target::Path | Target::Parent);
                let glob_target = if t == Target::FuzzyName {
                    Target::Name
                } else {
                    t
                };
                Ok(Expr::Glob(
                    glob_target,
                    Glob::compile(value, path_mode, false),
                ))
            } else {
                Ok(Expr::Text(t, fs_index::fold(value.as_bytes())))
            }
        }
        _ => Err(format!("unknown or invalid modifier {key}")),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub case: bool,
    pub regex: bool,
    pub directories: Option<bool>,
    pub fuzzy: bool,
}
/// # Errors
/// Reports syntax offsets in the original input, including raw regular expressions.
pub fn parse_with(s: &str, options: Options) -> Result<Query, ParseError> {
    let expr = if s.is_empty() {
        Expr::All(vec![])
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
        Expr::Regex(Pattern(pattern))
    } else if options.case {
        if has_wildcard(s) {
            let target = if s.contains('/') {
                Target::CasePath
            } else {
                Target::Case
            };
            Expr::Glob(target, Glob::compile(s, target == Target::CasePath, true))
        } else {
            Expr::Text(Target::Case, s.as_bytes().to_vec())
        }
    } else {
        parse_expr(s, options.fuzzy)?.0
    };
    Ok(Query(if let Some(dir) = options.directories {
        Expr::All(vec![Expr::Dir(dir), expr])
    } else {
        expr
    }))
}
enum HighlightRule {
    Full(regex::bytes::Regex),
    Captures(regex::bytes::Regex),
    Fuzzy {
        exact: regex::bytes::Regex,
        query: Vec<u8>,
    },
}

#[derive(Default)]
pub struct Highlights(Vec<(bool, HighlightRule)>);
impl Query {
    /// # Errors
    /// Reports regular expression size limits when compiling literal display matches.
    pub fn highlights(&self) -> Result<Highlights, regex::Error> {
        let mut out = vec![];
        let mut stack = vec![(&self.0, false)];
        while let Some((expr, negative)) = stack.pop() {
            match expr {
                Expr::All(xs) | Expr::Any(xs) => stack.extend(xs.iter().map(|x| (x, negative))),
                Expr::Not(x) => stack.push((x, !negative)),
                Expr::Regex(r) if !negative => out.push((false, HighlightRule::Full(r.0.clone()))),
                Expr::Glob(target, glob) if !negative => {
                    if let Some(re) =
                        glob.highlight_regex(matches!(target, Target::Case | Target::CasePath))?
                    {
                        out.push((
                            matches!(target, Target::Path | Target::CasePath | Target::Parent),
                            HighlightRule::Captures(re),
                        ));
                    }
                }
                Expr::Text(target, text) if !negative => {
                    let pattern = regex::escape(&String::from_utf8_lossy(text));
                    let exact = regex::bytes::RegexBuilder::new(&pattern)
                        .case_insensitive(*target != Target::Case)
                        .build()?;
                    if *target == Target::FuzzyName {
                        out.push((
                            false,
                            HighlightRule::Fuzzy {
                                exact,
                                query: text.clone(),
                            },
                        ));
                    } else {
                        out.push((
                            matches!(target, Target::Path | Target::Parent),
                            HighlightRule::Full(exact),
                        ));
                    }
                }
                _ => (),
            }
        }
        Ok(Highlights(out))
    }
}
impl Highlights {
    #[must_use]
    pub fn ranges(&self, text: &str, path: bool) -> Vec<std::ops::Range<usize>> {
        let bytes = text.as_bytes();
        let mut ranges = Vec::new();
        for (is_path, rule) in &self.0 {
            if *is_path != path {
                continue;
            }
            match rule {
                HighlightRule::Full(re) => {
                    for m in re.find_iter(bytes) {
                        ranges.push(m.range());
                    }
                }
                HighlightRule::Captures(re) => {
                    for cap in re.captures_iter(bytes) {
                        for idx in 1..cap.len() {
                            if let Some(m) = cap.get(idx) {
                                ranges.push(m.range());
                            }
                        }
                    }
                }
                HighlightRule::Fuzzy { exact, query } => {
                    let before = ranges.len();
                    for m in exact.find_iter(bytes) {
                        ranges.push(m.range());
                    }
                    if ranges.len() == before {
                        if crate::pinyin::has_cjk(bytes) {
                            crate::pinyin::highlight_ranges(text, query, &mut ranges);
                        }
                        if ranges.len() == before {
                            crate::fuzzy::highlight_ranges(text, query, &mut ranges);
                        }
                    }
                }
            }
        }
        ranges.retain(|r| {
            !r.is_empty() && text.is_char_boundary(r.start) && text.is_char_boundary(r.end)
        });
        ranges.sort_unstable_by_key(|r| r.start);
        ranges
    }
}

impl Query {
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
                Expr::Dataless => a.dataless != b.dataless,
                _ => false,
            }
        }
        before.entries != after.entries || depends(&self.0, before, after)
    }
}
