/// Styled inline run parsed from lightweight Markdown (e.g. GitHub release notes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkdownSpan {
    Text(String),
    Bold(String),
    Italic(String),
    Code(String),
    Link { label: String, url: String },
}

/// Top-level block parsed from lightweight Markdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkdownBlock {
    Heading {
        level: u8,
        spans: Vec<MarkdownSpan>,
    },
    Bullet(Vec<MarkdownSpan>),
    Numbered {
        marker: String,
        spans: Vec<MarkdownSpan>,
    },
    Paragraph(Vec<MarkdownSpan>),
}

/// Parse lightweight GitHub-flavored release notes into structured Markdown blocks.
#[must_use]
pub fn parse_markdown(raw: &str) -> Vec<MarkdownBlock> {
    let mut blocks = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("**Full Changelog**")
            || trimmed.starts_with("Full Changelog:")
            || trimmed.starts_with("<!--")
            || is_horizontal_rule(trimmed)
        {
            continue;
        }
        if let Some((level, rest)) = strip_heading(trimmed) {
            let spans = parse_inline(rest);
            if !spans.is_empty() {
                blocks.push(MarkdownBlock::Heading { level, spans });
            }
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("• "))
        {
            let spans = parse_inline(rest.trim());
            if !spans.is_empty() {
                blocks.push(MarkdownBlock::Bullet(spans));
            }
            continue;
        }
        if let Some((marker, rest)) = strip_numbered(trimmed) {
            let spans = parse_inline(rest);
            if !spans.is_empty() {
                blocks.push(MarkdownBlock::Numbered {
                    marker: marker.to_owned(),
                    spans,
                });
            }
            continue;
        }
        let spans = parse_inline(trimmed);
        if !spans.is_empty() {
            blocks.push(MarkdownBlock::Paragraph(spans));
        }
    }
    blocks
}

fn is_horizontal_rule(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 3
        && matches!(bytes[0], b'-' | b'*' | b'_')
        && bytes.iter().all(|&b| b == bytes[0] || b == b' ')
}

fn strip_heading(s: &str) -> Option<(u8, &str)> {
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && s.as_bytes().get(hashes) == Some(&b' ') {
        Some((hashes as u8, s[hashes + 1..].trim()))
    } else {
        None
    }
}

fn strip_numbered(s: &str) -> Option<(&str, &str)> {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && digits <= 3 && s[digits..].starts_with(". ") {
        Some((&s[..=digits], s[digits + 2..].trim()))
    } else {
        None
    }
}

fn push_text(out: &mut Vec<MarkdownSpan>, s: &str) {
    if s.is_empty() {
        return;
    }
    if let Some(MarkdownSpan::Text(last)) = out.last_mut() {
        last.push_str(s);
    } else {
        out.push(MarkdownSpan::Text(s.to_owned()));
    }
}

fn parse_inline(input: &str) -> Vec<MarkdownSpan> {
    let mut out = Vec::new();
    let mut i = 0;
    let bytes = input.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'`'
            && let Some(rel) = input[i + 1..].find('`')
        {
            let content = &input[i + 1..i + 1 + rel];
            if !content.is_empty() {
                out.push(MarkdownSpan::Code(content.to_owned()));
                i += rel + 2;
                continue;
            }
        }
        if (input[i..].starts_with("**") || input[i..].starts_with("__"))
            && let Some((content, consumed)) = parse_delimited(&input[i..], &input[i..i + 2])
        {
            out.push(MarkdownSpan::Bold(content.to_owned()));
            i += consumed;
            continue;
        }
        if bytes[i] == b'['
            && let Some((label, url, consumed)) = parse_link(&input[i..])
        {
            out.push(MarkdownSpan::Link {
                label: label.to_owned(),
                url: url.to_owned(),
            });
            i += consumed;
            continue;
        }
        if bytes[i] == b'*'
            && !input[i..].starts_with("**")
            && let Some((content, consumed)) = parse_italic(&input[i..])
        {
            out.push(MarkdownSpan::Italic(content.to_owned()));
            i += consumed;
            continue;
        }
        let next = next_special(&input[i..]);
        push_text(&mut out, &input[i..i + next]);
        i += next;
    }
    out
}

fn parse_delimited<'a>(s: &'a str, delim: &str) -> Option<(&'a str, usize)> {
    let rest = s.strip_prefix(delim)?;
    let end = rest.find(delim)?;
    let content = &rest[..end];
    if content.is_empty() || content.starts_with(' ') || content.ends_with(' ') {
        return None;
    }
    Some((content, delim.len() * 2 + end))
}

fn parse_italic(s: &str) -> Option<(&str, usize)> {
    let rest = s.strip_prefix('*')?;
    if rest.starts_with(' ') {
        return None;
    }
    let end = rest.find('*')?;
    let content = &rest[..end];
    if content.is_empty() || content.ends_with(' ') {
        return None;
    }
    Some((content, end + 2))
}

fn parse_link(s: &str) -> Option<(&str, &str, usize)> {
    let rest = s.strip_prefix('[')?;
    let close_bracket = rest.find("](")?;
    let label = &rest[..close_bracket];
    let after = &rest[close_bracket + 2..];
    let close_paren = after.find(')')?;
    let url = &after[..close_paren];
    if label.is_empty() || url.is_empty() {
        return None;
    }
    Some((label, url, close_bracket + close_paren + 4))
}

fn next_special(s: &str) -> usize {
    for (idx, ch) in s.char_indices().skip(1) {
        if matches!(ch, '`' | '*' | '_' | '[') {
            return idx;
        }
    }
    s.len()
}
