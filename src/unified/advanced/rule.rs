use crate::file_types::{EXT_ARCHIVE, EXT_AUDIO, EXT_DOCUMENT, EXT_IMAGE, EXT_VIDEO};
use fs_query::parser;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Name,
    Category,
    Ext,
    Size,
    Alloc,
    Modified,
    Created,
    Path,
    Parent,
    Depth,
    Item,
    Hidden,
    Empty,
    Symlink,
    Dataless,
    Trashed,
    Duplicate,
    Regex,
    Case,
    Word,
    Typo,
    Raw,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Contains,
    Phrase,
    Prefix,
    Suffix,
    Glob,
    Equal,
    Greater,
    Less,
    Min,
    Max,
    Between,
    Recent,
    Unknown,
    File,
    Folder,
    ByName,
    BySize,
    Is,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unit {
    Byte,
    Kb,
    Mb,
    Gb,
    Tb,
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Year,
}

impl Unit {
    pub const SIZES: [Self; 5] = [Self::Byte, Self::Kb, Self::Mb, Self::Gb, Self::Tb];
    pub const TIMES: [Self; 6] = [
        Self::Minute,
        Self::Hour,
        Self::Day,
        Self::Week,
        Self::Month,
        Self::Year,
    ];

    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Byte => "b",
            Self::Kb => "kb",
            Self::Mb => "mb",
            Self::Gb => "gb",
            Self::Tb => "tb",
            Self::Minute => "min",
            Self::Hour => "h",
            Self::Day => "d",
            Self::Week => "w",
            Self::Month => "mo",
            Self::Year => "y",
        }
    }
    fn split(raw: &str, time: bool) -> Option<(&str, Self)> {
        let at = raw
            .find(|c: char| !c.is_ascii_digit() && (time || c != '.'))
            .unwrap_or(raw.len());
        let (number, suffix) = raw.split_at(at);
        let unit = match (time, suffix.to_ascii_lowercase().as_str()) {
            (false, "" | "b") => Self::Byte,
            (false, "k" | "kb" | "kib") => Self::Kb,
            (false, "m" | "mb" | "mib") => Self::Mb,
            (false, "g" | "gb" | "gib") => Self::Gb,
            (false, "t" | "tb" | "tib") => Self::Tb,
            (true, "min" | "mins" | "minute" | "minutes") => Self::Minute,
            (true, "h" | "hr" | "hrs" | "hour" | "hours") => Self::Hour,
            (true, "d" | "day" | "days") => Self::Day,
            (true, "w" | "wk" | "wks" | "week" | "weeks") => Self::Week,
            (true, "m" | "mo" | "mos" | "mon" | "month" | "months") => Self::Month,
            (true, "y" | "yr" | "yrs" | "year" | "years") => Self::Year,
            _ => return None,
        };
        (!number.is_empty()).then_some((number, unit))
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Media {
    Video,
    Audio,
    Image,
    Document,
    Archive,
}
impl Media {
    pub const ALL: [Self; 5] = [
        Self::Video,
        Self::Audio,
        Self::Image,
        Self::Document,
        Self::Archive,
    ];
    pub const fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Video => EXT_VIDEO,
            Self::Audio => EXT_AUDIO,
            Self::Image => EXT_IMAGE,
            Self::Document => EXT_DOCUMENT,
            Self::Archive => EXT_ARCHIVE,
        }
    }
    pub fn expand(selected: &[Self]) -> String {
        let mut seen = HashSet::new();
        Self::ALL
            .into_iter()
            .filter(|c| selected.contains(c))
            .flat_map(Self::extensions)
            .copied()
            .filter(|x| seen.insert(*x))
            .collect::<Vec<_>>()
            .join(";")
    }
    fn recognize(value: &str) -> Vec<Self> {
        let parts: HashSet<_> = value.split(';').collect();
        let groups: Vec<_> = Self::ALL
            .into_iter()
            .filter(|g| g.extensions().iter().all(|e| parts.contains(e)))
            .collect();
        if !groups.is_empty() && Self::expand(&groups) == value {
            groups
        } else {
            Vec::new()
        }
    }
}

impl Field {
    pub const ALL: [Self; 22] = [
        Self::Name,
        Self::Category,
        Self::Ext,
        Self::Size,
        Self::Alloc,
        Self::Modified,
        Self::Created,
        Self::Path,
        Self::Parent,
        Self::Depth,
        Self::Item,
        Self::Hidden,
        Self::Empty,
        Self::Symlink,
        Self::Dataless,
        Self::Trashed,
        Self::Duplicate,
        Self::Regex,
        Self::Case,
        Self::Word,
        Self::Typo,
        Self::Raw,
    ];
    pub const fn date(self) -> bool {
        matches!(self, Self::Modified | Self::Created)
    }
    pub const fn sized(self) -> bool {
        matches!(self, Self::Size | Self::Alloc)
    }
    pub const fn ops(self) -> &'static [Op] {
        match self {
            Self::Name => &[Op::Contains, Op::Phrase, Op::Prefix, Op::Suffix, Op::Glob],
            Self::Path | Self::Parent | Self::Case => &[Op::Contains, Op::Glob],
            Self::Size | Self::Alloc | Self::Depth => &[
                Op::Greater,
                Op::Min,
                Op::Equal,
                Op::Max,
                Op::Less,
                Op::Between,
            ],
            Self::Modified => &[
                Op::Recent,
                Op::Equal,
                Op::Greater,
                Op::Less,
                Op::Min,
                Op::Max,
                Op::Between,
            ],
            Self::Created => &[
                Op::Recent,
                Op::Equal,
                Op::Greater,
                Op::Less,
                Op::Min,
                Op::Max,
                Op::Between,
                Op::Unknown,
            ],
            Self::Item => &[Op::File, Op::Folder],
            Self::Duplicate => &[Op::ByName, Op::BySize],
            _ => &[Op::Is],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub field: Field,
    pub op: Op,
    pub value: String,
    pub end: String,
    pub unit: Unit,
    pub end_unit: Unit,
    pub media: Vec<Media>,
}

impl Rule {
    pub fn new(field: Field) -> Self {
        let mut r = Self {
            field,
            op: field.ops()[0],
            value: String::new(),
            end: String::new(),
            unit: Unit::Mb,
            end_unit: Unit::Mb,
            media: Vec::new(),
        };
        if field.date() {
            r.value = "7".into();
            r.unit = Unit::Day;
        } else if field == Field::Category {
            r.media.push(Media::Video);
        }
        r
    }

    pub fn change_op(&mut self, op: Op) {
        if self.field.date() && op != self.op {
            if op == Op::Recent {
                "7".clone_into(&mut self.value);
                self.unit = Unit::Day;
            } else if matches!(self.op, Op::Recent | Op::Unknown) {
                self.value.clear();
            }
        }
        if op == Op::Between && self.op != op {
            self.end_unit = self.unit;
        }
        self.op = op;
    }

    pub fn parse(key: &str, value: &str, quoted: bool, raw: &str) -> Self {
        let mut r = Self::new(Field::Name);
        let key = key.to_ascii_lowercase();
        let (field, op) = match key.as_str() {
            "" | "case" | "path" | "parent" => {
                let field = match key.as_str() {
                    "case" => Field::Case,
                    "path" => Field::Path,
                    "parent" => Field::Parent,
                    _ if value.contains('/') => Field::Path,
                    _ => Field::Name,
                };
                let mut op = if quoted && field == Field::Name {
                    Op::Phrase
                } else {
                    Op::Contains
                };
                if parser::is_glob(value) {
                    op = Op::Glob;
                    if let Some((kind, literal)) =
                        super::encode::literal_pattern(field, value, quoted)
                    {
                        r.field = field;
                        r.op = kind;
                        r.value = literal;
                        return r;
                    }
                }
                (field, op)
            }
            "ext" | "type" => {
                r.media = Media::recognize(value);
                if !r.media.is_empty() {
                    r.field = Field::Category;
                    r.op = Op::Is;
                    return r;
                }
                if value.contains(['，', '；', '/'])
                    || value
                        .split([';', ','])
                        .any(|e| e.trim() != e || e.contains(['\n', '\r']))
                {
                    return Self::raw(raw);
                }
                (Field::Ext, Op::Is)
            }
            "file" => (Field::Item, Op::File),
            "dir" | "folder" => (Field::Item, Op::Folder),
            "dataless" => (Field::Dataless, Op::Is),
            "hidden" => (Field::Hidden, Op::Is),
            "link" | "symlink" => (Field::Symlink, Op::Is),
            "trashed" => (Field::Trashed, Op::Is),
            "empty" => (Field::Empty, Op::Is),
            "dup" => (
                Field::Duplicate,
                if value.eq_ignore_ascii_case("name") {
                    Op::ByName
                } else {
                    Op::BySize
                },
            ),
            "regex" => (Field::Regex, Op::Is),
            "ww" => (Field::Word, Op::Is),
            "typo" => (Field::Typo, Op::Is),
            "size" | "alloc" | "disk" | "dm" | "modified" | "date" | "mtime" | "dc" | "created"
            | "birthtime" | "depth" => {
                let field = match key.as_str() {
                    "size" => Field::Size,
                    "alloc" | "disk" => Field::Alloc,
                    "depth" => Field::Depth,
                    "dc" | "created" | "birthtime" => Field::Created,
                    _ => Field::Modified,
                };
                return Self::parse_comparison(field, value).unwrap_or_else(|| Self::raw(raw));
            }
            _ => return Self::raw(raw),
        };
        r.field = field;
        r.op = op;
        if field == Field::Ext {
            r.value = extensions(value).join(";");
            r.value.push(';');
        } else if !matches!(field, Field::Duplicate) {
            r.value = value.into();
        }
        r
    }

    pub fn raw(text: &str) -> Self {
        let mut r = Self::new(Field::Raw);
        text.clone_into(&mut r.value);
        r
    }

    fn parse_comparison(field: Field, value: &str) -> Option<Self> {
        let mut r = Self::new(field);
        r.value.clear();
        if field == Field::Created && value.eq_ignore_ascii_case("unknown") {
            r.op = Op::Unknown;
            return Some(r);
        }
        let lower = value.to_ascii_lowercase();
        if field.date()
            && let Some((number, unit)) = Unit::split(
                lower
                    .strip_prefix("last")
                    .or_else(|| lower.strip_prefix("past"))
                    .unwrap_or(&lower),
                true,
            )
        {
            r.value = number.into();
            r.unit = unit;
            return Some(r);
        }
        let (first, second) = if let Some((l, h)) = value.split_once("..") {
            r.op = Op::Between;
            (l, Some(h))
        } else {
            let (op, v) = [
                (">=", Op::Min),
                ("<=", Op::Max),
                ("==", Op::Equal),
                (">", Op::Greater),
                ("<", Op::Less),
                ("=", Op::Equal),
            ]
            .into_iter()
            .find_map(|(prefix, op)| value.strip_prefix(prefix).map(|v| (op, v)))
            .unwrap_or((Op::Equal, value));
            r.op = op;
            (v, None)
        };
        if field.sized() {
            let (v, u) = Unit::split(first, false)?;
            r.value = v.into();
            r.unit = u;
            if let Some(second) = second {
                let (v, u) = Unit::split(second, false)?;
                r.end = v.into();
                r.end_unit = u;
            }
        } else {
            r.value = first.into();
            if let Some(end) = second {
                r.end = end.into();
            }
        }
        Some(r)
    }
}

pub fn extensions(raw: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    raw.split([';', ',', '，', '；', '\n', '\r'])
        .map(|x| x.trim().trim_start_matches('.'))
        .filter(|x| !x.is_empty() && seen.insert(fs_index::fold(x.as_bytes())))
        .map(str::to_owned)
        .collect()
}
