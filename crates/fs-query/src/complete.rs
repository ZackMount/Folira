//! Context-aware search syntax autocomplete for modifiers and predicate values.

use crate::parser::Options;
use std::ops::Range;

const MAX_ITEMS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Modifier,
    Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DescKey {
    Ext,
    Dm,
    Dc,
    Size,
    Alloc,
    Path,
    Parent,
    File,
    Folder,
    Empty,
    Dataless,
    Hidden,
    Symlink,
    Trashed,
    Depth,
    Dup,
    Regex,
    Case,
    WholeWord,
    Typo,
    DateToday,
    DateYesterday,
    DateLast24h,
    DateLast7d,
    DateLast30d,
    DateThisWeek,
    DateThisMonth,
    DateThisYear,
    DateRange,
    DateUnknown,
    SizeGt100mb,
    SizeGt1gb,
    SizeGt10mb,
    SizeLt1mb,
    SizeRange,
    SizeEmpty,
    SizeUnit,
    DupName,
    DupSize,
    DepthLevel,
    Extension,
    PathExample,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionItem {
    pub insert: String,
    pub label: String,
    pub kind: CompletionKind,
    pub desc: DescKey,
    pub append_space: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionMenu {
    pub replace_range: Range<usize>,
    pub items: Vec<CompletionItem>,
}

struct ModSpec {
    name: &'static str,
    aliases: &'static [&'static str],
    desc: DescKey,
    zero_arg: bool,
}

const MODIFIERS: &[ModSpec] = &[
    ModSpec {
        name: "ext",
        aliases: &["type", "extension"],
        desc: DescKey::Ext,
        zero_arg: false,
    },
    ModSpec {
        name: "dm",
        aliases: &["modified", "date", "mtime"],
        desc: DescKey::Dm,
        zero_arg: false,
    },
    ModSpec {
        name: "dc",
        aliases: &["created", "birthtime"],
        desc: DescKey::Dc,
        zero_arg: false,
    },
    ModSpec {
        name: "size",
        aliases: &["sz"],
        desc: DescKey::Size,
        zero_arg: false,
    },
    ModSpec {
        name: "alloc",
        aliases: &["disk", "allocated"],
        desc: DescKey::Alloc,
        zero_arg: false,
    },
    ModSpec {
        name: "path",
        aliases: &[],
        desc: DescKey::Path,
        zero_arg: false,
    },
    ModSpec {
        name: "parent",
        aliases: &[],
        desc: DescKey::Parent,
        zero_arg: false,
    },
    ModSpec {
        name: "file",
        aliases: &[],
        desc: DescKey::File,
        zero_arg: true,
    },
    ModSpec {
        name: "folder",
        aliases: &["dir"],
        desc: DescKey::Folder,
        zero_arg: true,
    },
    ModSpec {
        name: "empty",
        aliases: &[],
        desc: DescKey::Empty,
        zero_arg: true,
    },
    ModSpec {
        name: "dataless",
        aliases: &["cloud", "icloud"],
        desc: DescKey::Dataless,
        zero_arg: true,
    },
    ModSpec {
        name: "hidden",
        aliases: &["dotfile"],
        desc: DescKey::Hidden,
        zero_arg: true,
    },
    ModSpec {
        name: "symlink",
        aliases: &["link"],
        desc: DescKey::Symlink,
        zero_arg: true,
    },
    ModSpec {
        name: "trashed",
        aliases: &["trash"],
        desc: DescKey::Trashed,
        zero_arg: true,
    },
    ModSpec {
        name: "depth",
        aliases: &["level"],
        desc: DescKey::Depth,
        zero_arg: false,
    },
    ModSpec {
        name: "dup",
        aliases: &["duplicate"],
        desc: DescKey::Dup,
        zero_arg: false,
    },
    ModSpec {
        name: "regex",
        aliases: &["regexp"],
        desc: DescKey::Regex,
        zero_arg: false,
    },
    ModSpec {
        name: "case",
        aliases: &[],
        desc: DescKey::Case,
        zero_arg: false,
    },
    ModSpec {
        name: "ww",
        aliases: &["word"],
        desc: DescKey::WholeWord,
        zero_arg: false,
    },
    ModSpec {
        name: "typo",
        aliases: &["fuzzy"],
        desc: DescKey::Typo,
        zero_arg: false,
    },
];

const CURATED_EXTS: &[&str] = &[
    "zip", "dmg", "pdf", "mp4", "mov", "png", "jpg", "jpeg", "webp", "rs", "py", "ts", "js",
    "json", "md", "txt", "app", "pkg", "gguf", "iso", "tar", "gz", "7z", "mp3", "flac",
];

// A completion replaces one unquoted operand. Use the same escape rule
// as the parser and never replace half of a quoted value after a cursor move.
fn token_at(input: &str, cursor: usize) -> Option<Range<usize>> {
    let mut start = 0;
    let mut quoted = false;
    let mut saw_quote = false;
    let mut chars = input.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '"' {
            quoted = !quoted;
            saw_quote = true;
        } else if quoted && c == '\\' {
            chars.next_if(|&(_, next)| next == '"');
        } else if !quoted
            && (c.is_whitespace() || matches!(c, '(' | ')' | '|') || (c == '!' && i == start))
        {
            if i >= cursor {
                return (!saw_quote).then_some(start..i);
            }
            start = i + c.len_utf8();
            saw_quote = false;
        }
    }
    (!saw_quote).then_some(start..input.len())
}

fn value_item(text: impl Into<String>, desc: DescKey, append_space: bool) -> CompletionItem {
    let s = text.into();
    CompletionItem {
        label: s.clone(),
        insert: s,
        kind: CompletionKind::Value,
        desc,
        append_space,
    }
}

fn complete_dates(
    val_prefix: &str,
    replace_range: Range<usize>,
    include_unknown: bool,
) -> Option<CompletionMenu> {
    let lower = val_prefix.to_ascii_lowercase();
    let mut items = Vec::new();
    let body = lower
        .strip_prefix("last")
        .or_else(|| lower.strip_prefix("past"));
    if let Some(rest) = body
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
    {
        let head = &lower[..lower.len() - rest.len()];
        for (unit, desc) in [
            ("d", DescKey::DateLast7d),
            ("h", DescKey::DateLast24h),
            ("w", DescKey::DateThisWeek),
            ("m", DescKey::DateThisMonth),
        ] {
            items.push(value_item(format!("{head}{rest}{unit}"), desc, true));
        }
    } else if !lower.is_empty() && lower.bytes().all(|b| b.is_ascii_digit()) && lower.len() <= 3 {
        for (unit, desc) in [
            ("d", DescKey::DateLast7d),
            ("h", DescKey::DateLast24h),
            ("w", DescKey::DateThisWeek),
            ("m", DescKey::DateThisMonth),
        ] {
            items.push(value_item(format!("{lower}{unit}"), desc, true));
        }
    }
    let presets = [
        ("today", DescKey::DateToday),
        ("yesterday", DescKey::DateYesterday),
        ("24h", DescKey::DateLast24h),
        ("7d", DescKey::DateLast7d),
        ("30d", DescKey::DateLast30d),
        ("last7d", DescKey::DateLast7d),
        ("last30d", DescKey::DateLast30d),
        ("thisweek", DescKey::DateThisWeek),
        ("thismonth", DescKey::DateThisMonth),
        ("thisyear", DescKey::DateThisYear),
        ("2026-01-01..2026-12-31", DescKey::DateRange),
    ];
    for (cand, desc) in presets {
        if (lower.is_empty() || cand.starts_with(&lower))
            && !items.iter().any(|i| i.insert == cand)
            && items.len() < MAX_ITEMS
        {
            items.push(value_item(cand, desc, true));
        }
    }
    if include_unknown
        && (lower.is_empty() || "unknown".starts_with(&lower))
        && !items.iter().any(|i| i.insert == "unknown")
        && items.len() < MAX_ITEMS
    {
        items.push(value_item("unknown", DescKey::DateUnknown, true));
    }
    (!items.is_empty()).then_some(CompletionMenu {
        replace_range,
        items,
    })
}

fn complete_sizes(val_prefix: &str, replace_range: Range<usize>) -> Option<CompletionMenu> {
    let lower = val_prefix.to_ascii_lowercase();
    let mut items = Vec::new();
    let op_len = [">=", "<=", ">", "<", "==", "="]
        .into_iter()
        .find_map(|op| lower.starts_with(op).then_some(op.len()))
        .unwrap_or(0);
    let num = &lower[op_len..];
    if !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && num.bytes().any(|b| b.is_ascii_digit())
    {
        for unit in ["mb", "gb", "kb"] {
            items.push(value_item(
                format!("{lower}{unit}"),
                DescKey::SizeUnit,
                true,
            ));
        }
    }
    let presets = [
        (">100mb", DescKey::SizeGt100mb),
        (">1gb", DescKey::SizeGt1gb),
        (">10mb", DescKey::SizeGt10mb),
        ("<1mb", DescKey::SizeLt1mb),
        ("10mb..100mb", DescKey::SizeRange),
        ("empty", DescKey::SizeEmpty),
    ];
    for (cand, desc) in presets {
        if (lower.is_empty() || cand.starts_with(&lower))
            && !items.iter().any(|i| i.insert == cand)
            && items.len() < MAX_ITEMS
        {
            items.push(value_item(cand, desc, true));
        }
    }
    (!items.is_empty()).then_some(CompletionMenu {
        replace_range,
        items,
    })
}

fn complete_extensions<'a>(
    input: &str,
    val_start: usize,
    cursor_byte: usize,
    tok_end: usize,
    top_extensions: impl Iterator<Item = &'a str>,
) -> Option<CompletionMenu> {
    let val_before = &input[val_start..cursor_byte];
    let seg_offset = val_before.rfind([';', ',']).map_or(0, |i| i + 1);
    let seg_start = val_start + seg_offset;
    let seg_end = input[cursor_byte..tok_end]
        .find([';', ','])
        .map_or(tok_end, |i| cursor_byte + i);
    let seg_prefix = input[seg_start..cursor_byte]
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let already: Vec<String> = input[val_start..seg_start]
        .split([';', ','])
        .chain(input[seg_end..tok_end].split([';', ',']))
        .map(|s| s.trim_start_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let mut items = Vec::new();
    for ext in top_extensions.chain(CURATED_EXTS.iter().copied()) {
        let lower = ext.trim_start_matches('.').to_ascii_lowercase();
        if lower.is_empty()
            || lower.contains([',', ';', '/'])
            || already.contains(&lower)
            || (!seg_prefix.is_empty() && !lower.starts_with(&seg_prefix))
            || items.iter().any(|i: &CompletionItem| i.label == lower)
        {
            continue;
        }
        let insert = crate::parser::operand(&lower, false);
        items.push(CompletionItem {
            insert,
            label: lower,
            desc: DescKey::Extension,
            kind: CompletionKind::Value,
            append_space: false,
        });
        if items.len() == MAX_ITEMS {
            break;
        }
    }
    (!items.is_empty()).then_some(CompletionMenu {
        replace_range: seg_start..seg_end,
        items,
    })
}

fn complete_modifiers(prefix: &str, replace_range: Range<usize>) -> Option<CompletionMenu> {
    if prefix.len() < 2 || !prefix.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let lower = prefix.to_ascii_lowercase();
    let mut items = Vec::new();
    for spec in MODIFIERS {
        let matches = spec.name.starts_with(&lower)
            || spec.aliases.iter().any(|alias| alias.starts_with(&lower));
        if !matches {
            continue;
        }
        let insert = format!("{}:", spec.name);
        items.push(CompletionItem {
            label: insert.clone(),
            insert,
            kind: CompletionKind::Modifier,
            desc: spec.desc,
            append_space: spec.zero_arg,
        });
        if items.len() == MAX_ITEMS {
            break;
        }
    }
    (!items.is_empty()).then_some(CompletionMenu {
        replace_range,
        items,
    })
}

/// Produce syntax or value completions for the token under `cursor_byte`.
#[must_use]
pub fn complete(
    input: &str,
    cursor_byte: usize,
    options: Options,
    top_extensions: &[&str],
) -> Option<CompletionMenu> {
    complete_with(input, cursor_byte, options, || {
        top_extensions.iter().copied()
    })
}

/// Read indexed extensions only when the caret is editing an extension value.
#[must_use]
pub fn complete_with<'a, I: Iterator<Item = &'a str>>(
    input: &str,
    cursor_byte: usize,
    options: Options,
    top_extensions: impl FnOnce() -> I,
) -> Option<CompletionMenu> {
    if options.regex || options.case || input.is_empty() {
        return None;
    }
    let cursor = input.floor_char_boundary(cursor_byte);
    let Range {
        start: tok_start,
        end: tok_end,
    } = token_at(input, cursor)?;
    let prefix = &input[tok_start..cursor];
    if prefix.is_empty() {
        return None;
    }

    if let Some(colon) = prefix.find(':') {
        let key = prefix[..colon].to_ascii_lowercase();
        let val_start = tok_start + colon + 1;
        let val_prefix = &prefix[colon + 1..];
        let val_range = val_start..tok_end;
        return match key.as_str() {
            "dm" | "modified" | "date" | "mtime" => complete_dates(val_prefix, val_range, false),
            "dc" | "created" | "birthtime" => complete_dates(val_prefix, val_range, true),
            "size" | "alloc" | "disk" => complete_sizes(val_prefix, val_range),
            "ext" | "type" => {
                complete_extensions(input, val_start, cursor, tok_end, top_extensions())
            }
            "dup" => {
                let lower = val_prefix.to_ascii_lowercase();
                let items: Vec<_> = [("name", DescKey::DupName), ("size", DescKey::DupSize)]
                    .into_iter()
                    .filter(|(c, _)| lower.is_empty() || c.starts_with(&lower))
                    .map(|(c, d)| value_item(c, d, true))
                    .collect();
                (!items.is_empty()).then_some(CompletionMenu {
                    replace_range: val_range,
                    items,
                })
            }
            "depth" => {
                let lower = val_prefix.to_ascii_lowercase();
                let items: Vec<_> = ["0", "1", "<=2", ">=3"]
                    .into_iter()
                    .filter(|c| lower.is_empty() || c.starts_with(&lower))
                    .map(|c| value_item(c, DescKey::DepthLevel, true))
                    .collect();
                (!items.is_empty()).then_some(CompletionMenu {
                    replace_range: val_range,
                    items,
                })
            }
            "path" | "parent" => {
                let lower = val_prefix.to_ascii_lowercase();
                let items: Vec<_> = [
                    "/Users/",
                    "/Applications/",
                    "/Library/",
                    "Desktop/",
                    "Downloads/",
                ]
                .into_iter()
                .filter(|c| lower.is_empty() || c.to_ascii_lowercase().starts_with(&lower))
                .map(|c| value_item(c, DescKey::PathExample, false))
                .collect();
                (!items.is_empty()).then_some(CompletionMenu {
                    replace_range: val_range,
                    items,
                })
            }
            _ => None,
        };
    }

    complete_modifiers(prefix, tok_start..tok_end)
}

/// Apply `item` onto `input` at `replace_range`, returning `(updated_text, new_cursor_byte)`.
#[must_use]
pub fn apply_completion(
    input: &str,
    replace_range: Range<usize>,
    item: &CompletionItem,
) -> (String, usize) {
    let start = replace_range.start.min(input.len());
    let end = replace_range.end.min(input.len());
    let need_space =
        item.append_space && !input[end..].chars().next().is_some_and(char::is_whitespace);
    let mut out = String::with_capacity(input.len() + item.insert.len() + 1);
    out.push_str(&input[..start]);
    out.push_str(&item.insert);
    if need_space {
        out.push(' ');
    }
    let cursor = out.len();
    out.push_str(&input[end..]);
    (out, cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_modifiers_and_chains_into_values() {
        let opts = Options::default();
        let m = complete("mo", 2, opts, &[]).expect("modifier menu");
        assert_eq!(m.items[0].insert, "dm:");
        assert!(!m.items[0].append_space);
        let (next, cur) = apply_completion("mo", m.replace_range, &m.items[0]);
        assert_eq!((next.as_str(), cur), ("dm:", 3));

        let vals = complete(&next, cur, opts, &[]).expect("date value menu");
        assert!(vals.items.iter().any(|i| i.insert == "today"));
        assert!(vals.items.iter().any(|i| i.insert == "7d"));

        let last = complete("dm:last7", 8, opts, &[]).expect("relative date completion");
        assert_eq!(last.items[0].insert, "last7d");
    }

    #[test]
    fn completes_chained_extensions_and_dynamic_size_units() {
        let opts = Options::default();
        let ext = complete("ext:zip;d", 9, opts, &["dmg", "dat"]).expect("ext menu");
        assert_eq!(ext.replace_range, 8..9);
        assert_eq!(ext.items[0].insert, "dmg");
        let (patched, cur) = apply_completion("ext:zip;d", ext.replace_range, &ext.items[0]);
        assert_eq!((patched.as_str(), cur), ("ext:zip;dmg", 11));

        let sz = complete("alloc:>500", 10, opts, &[]).expect("size unit menu");
        assert_eq!(sz.items[0].insert, ">500mb");
        assert_eq!(sz.items[1].insert, ">500gb");

        // Plain non-modifier words stay quiet.
        assert!(complete("report", 6, opts, &[]).is_none());
        assert!(complete("a", 1, opts, &[]).is_none());
    }

    #[test]
    fn values_around_the_caret_and_quoted_text_are_left_intact() {
        let opts = Options::default();
        let q = "文档　!ext:zip;p;PDF size:>1mb";
        let cursor = q.find(";PDF").unwrap();
        let menu = complete(q, cursor, opts, &["pdf", "png", "zip"]).unwrap();
        assert_eq!(menu.items[0].insert, "png");
        assert!(!menu.items.iter().any(|i| i.insert == "pdf"));
        let (text, at) = apply_completion(q, menu.replace_range, &menu.items[0]);
        assert_eq!(text, "文档　!ext:zip;png;PDF size:>1mb");
        assert_eq!(&text[at..], ";PDF size:>1mb");
        let quoted = r#"ext:"a b" size:>10mb"#;
        assert!(complete(quoted, 4, opts, &[]).is_none());
        let menu = complete("ext:", 4, opts, &["a|b", "a b", "a;b", "q\"x"]).unwrap();
        for item in menu.items.iter().take(3) {
            let (text, _) = apply_completion("ext:", menu.replace_range.clone(), item);
            let crate::parser::Syntax::Term { key, value, .. } =
                crate::parser::syntax(&text).unwrap()
            else {
                panic!("{text}")
            };
            assert_eq!(key, "ext");
            assert_eq!(value, item.label);
        }
    }

    #[test]
    fn extension_provider_is_lazy_and_cursor_offsets_are_utf8_safe() {
        for q in [
            "",
            "报告",
            "ext:zip dm:today",
            r#"path:"ext:*.txt""#,
            "next:p",
            "文件!ex",
        ] {
            let menu = complete_with(
                q,
                q.len(),
                Options::default(),
                || -> std::iter::Empty<&str> { panic!("unexpected index read for {q}") },
            );
            if q == "文件!ex" {
                assert!(menu.is_none());
            }
        }
        let q = "项目 (ext:图片|size:>12mb)";
        for offset in 0..=q.len() + 1 {
            if let Some(menu) = complete(q, offset, Options::default(), &["图片"]) {
                assert!(q.get(menu.replace_range).is_some());
            }
        }
    }
}
