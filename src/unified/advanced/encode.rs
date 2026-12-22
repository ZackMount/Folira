use super::{Field, Media, Op, Problem, Rule, extensions};
use fs_query::parser::{self, operand};

fn literal_glob(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        if matches!(c, '*' | '?' | '[' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

// Decode only the literal fragments this writer can generate. All other
// patterns stay in the explicit wildcard editor, including mixed glob classes.
fn literal_fragment(fragment: &str) -> Option<String> {
    if fragment.is_empty() {
        return None;
    }
    let mut chars = fragment.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next()?),
            '*' | '?' | '[' => return None,
            _ => out.push(c),
        }
    }
    (literal_glob(&out) == fragment).then_some(out)
}

pub(super) fn literal_pattern(field: Field, value: &str, quoted: bool) -> Option<(Op, String)> {
    let edge = if matches!(field, Field::Path | Field::Parent) || value.contains('/') {
        "**"
    } else {
        "*"
    };
    if let Some(literal) = value
        .strip_prefix(edge)
        .and_then(|v| v.strip_suffix(edge))
        .and_then(literal_fragment)
        && parser::is_glob(&literal)
    {
        return Some((
            if quoted && field == Field::Name {
                Op::Phrase
            } else {
                Op::Contains
            },
            literal,
        ));
    }
    if field == Field::Name {
        for (fragment, op) in [
            (value.strip_suffix('*'), Op::Prefix),
            (value.strip_prefix('*'), Op::Suffix),
        ] {
            if let Some(literal) = fragment.and_then(literal_fragment) {
                return Some((op, literal));
            }
        }
    }
    None
}

impl Rule {
    fn comparison(&self, field: &str) -> Result<String, Problem> {
        let part = |value: &str, unit: super::Unit| {
            let s = value.trim();
            if s.is_empty() {
                return Err(Problem::Missing);
            }
            if self.field.sized() {
                if !s.bytes().all(|c| c.is_ascii_digit() || c == b'.') || s.contains("..") {
                    return Err(Problem::Invalid);
                }
                Ok(format!("{s}{}", unit.suffix()))
            } else {
                if !s
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'/'))
                {
                    return Err(Problem::Invalid);
                }
                Ok(s.to_owned())
            }
        };
        let op = match self.op {
            Op::Unknown => return Ok("dc:unknown".into()),
            Op::Recent => {
                let n = self.value.trim();
                if n.is_empty() {
                    return Err(Problem::Missing);
                }
                if !n.bytes().all(|c| c.is_ascii_digit()) {
                    return Err(Problem::Invalid);
                }
                return Ok(format!("{field}:last{n}{}", self.unit.suffix()));
            }
            Op::Between => {
                let first = part(&self.value, self.unit)?;
                let last = part(&self.end, self.end_unit)?;
                return Ok(format!("{field}:{first}..{last}"));
            }
            Op::Equal => "",
            Op::Less => "<",
            Op::Greater => ">",
            Op::Max => "<=",
            Op::Min => ">=",
            _ => return Err(Problem::Invalid),
        };
        Ok(format!("{field}:{op}{}", part(&self.value, self.unit)?))
    }
    pub(super) fn encode(&self) -> Result<String, Problem> {
        let v = self.value.as_str();
        let code = match self.field {
            Field::Name | Field::Case | Field::Path | Field::Parent => {
                if v.is_empty() {
                    return Err(Problem::Missing);
                }
                if (self.field == Field::Name && v.contains('/'))
                    || (self.op == Op::Glob && !parser::is_glob(v))
                {
                    return Err(Problem::Invalid);
                }
                let prefix = match self.field {
                    Field::Path => "path:",
                    Field::Parent => "parent:",
                    Field::Case => "case:",
                    _ => "",
                };
                let glob = match self.op {
                    Op::Prefix => format!("{}*", literal_glob(v)),
                    Op::Suffix => format!("*{}", literal_glob(v)),
                    Op::Contains | Op::Phrase if parser::is_glob(v) => {
                        let edge = if matches!(self.field, Field::Path | Field::Parent)
                            || v.contains('/')
                        {
                            "**"
                        } else {
                            "*"
                        };
                        format!("{edge}{}{edge}", literal_glob(v))
                    }
                    _ => v.to_owned(),
                };
                format!("{prefix}{}", operand(&glob, self.op == Op::Phrase))
            }
            Field::Size => self.comparison("size")?,
            Field::Alloc => self.comparison("alloc")?,
            Field::Depth => self.comparison("depth")?,
            Field::Modified => self.comparison("dm")?,
            Field::Created => self.comparison("dc")?,
            Field::Category => {
                if self.media.is_empty() {
                    return Err(Problem::Missing);
                }
                format!("ext:{}", Media::expand(&self.media))
            }
            Field::Ext => {
                let list = extensions(v);
                if list.is_empty() {
                    return Err(Problem::Missing);
                }
                if list.iter().any(|x| x.contains('/')) {
                    return Err(Problem::Invalid);
                }
                format!("ext:{}", operand(&list.join(";"), false))
            }
            Field::Item => if self.op == Op::File {
                "file:"
            } else {
                "folder:"
            }
            .to_owned(),
            Field::Dataless => "dataless:".into(),
            Field::Hidden => "hidden:".into(),
            Field::Empty => "empty:".into(),
            Field::Symlink => "symlink:".into(),
            Field::Trashed => "trashed:".into(),
            Field::Duplicate => if self.op == Op::ByName {
                "dup:name"
            } else {
                "dup:size"
            }
            .to_owned(),
            Field::Regex | Field::Word | Field::Typo => {
                if v.is_empty() {
                    return Err(Problem::Missing);
                }
                let key = match self.field {
                    Field::Regex => "regex",
                    Field::Word => "ww",
                    _ => "typo",
                };
                format!("{key}:{}", operand(v, false))
            }
            Field::Raw => {
                if v.trim().is_empty() {
                    return Err(Problem::Missing);
                }
                // A raw alternation must remain one operand of its containing group.
                parser::parse(v).map_err(|_| Problem::Invalid)?;
                format!("({v})")
            }
        };
        parser::parse(&code).map_err(|_| {
            if self.op == Op::Between {
                Problem::Range
            } else {
                Problem::Invalid
            }
        })?;
        Ok(code)
    }
}
