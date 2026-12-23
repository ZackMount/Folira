//! Fault-tolerant search query linter, syntax highlighter, and quick-fix generator.
//!
//! Produces exact UTF-8 byte spans for inline editor highlights/underlines and structured
//! diagnostics covering every error and semantic warning in a single pass.

mod rules;
mod scanner;

use crate::parser::{Options, parse_with};
use std::ops::Range;

const ZERO_ARG_MODIFIERS: &[&str] = &[
    "file", "folder", "dir", "dataless", "empty", "hidden", "symlink", "link", "trashed",
];
const VALUE_MODIFIERS: &[&str] = &[
    "ext",
    "type",
    "size",
    "alloc",
    "disk",
    "dm",
    "modified",
    "date",
    "mtime",
    "dc",
    "created",
    "birthtime",
    "depth",
    "dup",
    "regex",
    "ww",
    "case",
    "path",
    "parent",
    "typo",
];
const ALL_MODIFIERS: &[&str] = &[
    "file",
    "folder",
    "dir",
    "dataless",
    "empty",
    "hidden",
    "symlink",
    "link",
    "trashed",
    "ext",
    "type",
    "size",
    "alloc",
    "disk",
    "dm",
    "modified",
    "date",
    "mtime",
    "dc",
    "created",
    "birthtime",
    "depth",
    "dup",
    "regex",
    "ww",
    "case",
    "path",
    "parent",
    "typo",
];
const MAX_NESTING: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Modifier,
    Operator,
    Value,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HighlightSpan {
    pub span: Range<usize>,
    pub kind: TokenKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuickFix {
    ReplaceText {
        span: Range<usize>,
        replacement: String,
    },
    SwapRange {
        span: Range<usize>,
        replacement: String,
    },
    Insert {
        offset: usize,
        text: String,
    },
    Remove {
        span: Range<usize>,
    },
    DisableRawMode,
    ClearTypePill,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiagnosticKind {
    MissingValue {
        modifier: String,
    },
    UnknownModifier {
        modifier: String,
        suggestion: Option<&'static str>,
    },
    InvalidSize,
    InvalidDate,
    InvalidDepth,
    InvalidRangeOrder,
    InvalidDupMode,
    EmptyExtension,
    UnterminatedQuote,
    UnclosedParen,
    UnexpectedCloseParen,
    EmptyGroup,
    DanglingOperator {
        op: &'static str,
    },
    InvalidRegex,
    NestingLimit,
    IgnoredInRawMode {
        modifier: String,
        mode: &'static str,
    },
    ConflictsWithFilesPill,
    ConflictsWithFoldersPill,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub span: Range<usize>,
    pub kind: DiagnosticKind,
    pub fix: Option<QuickFix>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LintReport {
    pub diagnostics: Vec<Diagnostic>,
    pub tokens: Vec<HighlightSpan>,
}

impl LintReport {
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }

    #[must_use]
    pub fn has_warnings(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Warning)
    }
}

/// Apply a text-based quick fix to `input`, returning the patched query text if applicable.
#[must_use]
pub fn apply_text_fix(input: &str, fix: &QuickFix) -> Option<String> {
    match fix {
        QuickFix::ReplaceText { span, replacement } | QuickFix::SwapRange { span, replacement } => {
            if span.start <= span.end
                && span.end <= input.len()
                && input.is_char_boundary(span.start)
                && input.is_char_boundary(span.end)
            {
                let mut out = String::with_capacity(input.len() + replacement.len());
                out.push_str(&input[..span.start]);
                out.push_str(replacement);
                out.push_str(&input[span.end..]);
                Some(out)
            } else {
                None
            }
        }
        QuickFix::Insert { offset, text } => {
            if *offset <= input.len() && input.is_char_boundary(*offset) {
                let mut out = String::with_capacity(input.len() + text.len());
                out.push_str(&input[..*offset]);
                out.push_str(text);
                out.push_str(&input[*offset..]);
                Some(out)
            } else {
                None
            }
        }
        QuickFix::Remove { span } => {
            if span.start <= span.end
                && span.end <= input.len()
                && input.is_char_boundary(span.start)
                && input.is_char_boundary(span.end)
            {
                let mut out = String::with_capacity(input.len());
                out.push_str(&input[..span.start]);
                out.push_str(&input[span.end..]);
                Some(out.trim().to_owned())
            } else {
                None
            }
        }
        QuickFix::DisableRawMode | QuickFix::ClearTypePill => None,
    }
}

/// Lint a search query string together with active toolbar options (`Aa`, `.*`, Files/Folders).
#[must_use]
pub fn lint(input: &str, options: Options) -> LintReport {
    if input.trim().is_empty() {
        return LintReport::default();
    }
    if options.regex || options.case {
        return lint_raw_mode(input, options);
    }
    let (raw_tokens, mut diagnostics) = scanner::scan(input, options);
    if let Err(err) = parse_with(input, options)
        && !diagnostics.iter().any(|d| d.severity == Severity::Error)
    {
        let start = err.offset.min(input.len());
        let span = if start < input.len() {
            start..input.len()
        } else {
            0..input.len()
        };
        diagnostics.push(Diagnostic {
            severity: Severity::Error,
            span,
            kind: DiagnosticKind::DanglingOperator { op: "|" },
            fix: None,
        });
    }
    let tokens = merge_highlights(input.len(), &raw_tokens, &diagnostics);
    LintReport {
        diagnostics,
        tokens,
    }
}

fn lint_raw_mode(input: &str, options: Options) -> LintReport {
    let mut diagnostics = Vec::new();
    if options.regex {
        let pattern = format!("{}{input}", if options.case { "(?-i)" } else { "(?i)" });
        if regex::bytes::Regex::new(&pattern).is_err() {
            diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: 0..input.len(),
                kind: DiagnosticKind::InvalidRegex,
                fix: None,
            });
            return LintReport {
                tokens: vec![HighlightSpan {
                    span: 0..input.len(),
                    kind: TokenKind::Error,
                }],
                diagnostics,
            };
        }
    }
    let mode = if options.regex { ".*" } else { "Aa" };
    if let Some((span, modifier)) = find_raw_modifier_hint(input) {
        diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            span: span.clone(),
            kind: DiagnosticKind::IgnoredInRawMode { modifier, mode },
            fix: Some(QuickFix::DisableRawMode),
        });
        return LintReport {
            tokens: vec![HighlightSpan {
                span,
                kind: TokenKind::Warning,
            }],
            diagnostics,
        };
    }
    LintReport::default()
}

fn find_raw_modifier_hint(input: &str) -> Option<(Range<usize>, String)> {
    let mut pos = 0;
    while pos < input.len() {
        while let Some(c) = input[pos..].chars().next() {
            if c.is_whitespace() {
                pos += c.len_utf8();
            } else {
                break;
            }
        }
        let start = pos;
        while let Some(c) = input[pos..].chars().next() {
            if c.is_whitespace() {
                break;
            }
            pos += c.len_utf8();
        }
        let slice = &input[start..pos];
        if let Some((raw_key, _)) = slice.split_once(':') {
            let lower = raw_key.to_ascii_lowercase();
            if ALL_MODIFIERS.contains(&lower.as_str()) {
                return Some((start..start + raw_key.len() + 1, raw_key.to_owned()));
            }
        }
    }
    None
}

fn merge_highlights(
    len: usize,
    tokens: &[HighlightSpan],
    diagnostics: &[Diagnostic],
) -> Vec<HighlightSpan> {
    if len == 0 {
        return Vec::new();
    }
    let mut kind_per_byte = vec![TokenKind::Plain; len];
    for tok in tokens {
        let s = tok.span.start.min(len);
        let e = tok.span.end.min(len);
        for slot in &mut kind_per_byte[s..e] {
            *slot = tok.kind;
        }
    }
    // Warnings override base syntax tokens; Errors override everything.
    for sev in [Severity::Warning, Severity::Error] {
        let target = if sev == Severity::Error {
            TokenKind::Error
        } else {
            TokenKind::Warning
        };
        for d in diagnostics.iter().filter(|d| d.severity == sev) {
            let s = d.span.start.min(len);
            let e = d.span.end.min(len);
            for slot in &mut kind_per_byte[s..e] {
                *slot = target;
            }
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < len {
        let k = kind_per_byte[i];
        let mut j = i + 1;
        while j < len && kind_per_byte[j] == k {
            j += 1;
        }
        if k != TokenKind::Plain {
            out.push(HighlightSpan {
                span: i..j,
                kind: k,
            });
        }
        i = j;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_modifier_keeps_the_original_utf8_value_and_error_offset() {
        let bad = r#"文档 ""项目:报告"#;
        let error = crate::parser::parse(bad).unwrap_err();
        assert_eq!(error.offset, bad.find('报').unwrap());
        assert_eq!(crate::parser::syntax(bad).unwrap_err(), error);
        for raw in [r#""file":"项目 报告""#, r#"fi"le":"项目 报告""#] {
            let report = lint(raw, Options::default());
            let fix = report.diagnostics[0].fix.as_ref().unwrap();
            let patched = apply_text_fix(raw, fix).unwrap();
            assert_eq!(patched, r#"file: "项目 报告""#);
            assert!(!lint(&patched, Options::default()).has_errors());
        }
        let raw = r#"ext:"a b;;x|y""#;
        let report = lint(raw, Options::default());
        let patched = apply_text_fix(raw, report.diagnostics[0].fix.as_ref().unwrap()).unwrap();
        assert_eq!(patched, r#"ext:"a b;x|y""#);
    }

    #[test]
    fn reports_multiple_errors_and_typo_suggestion_for_broken_query() {
        let report = lint("1file: size:>mb", Options::default());
        assert!(report.has_errors());
        assert_eq!(report.diagnostics.len(), 2);
        assert_eq!(
            report.diagnostics[0].kind,
            DiagnosticKind::UnknownModifier {
                modifier: "1file".into(),
                suggestion: Some("file"),
            }
        );
        let fix = report.diagnostics[0].fix.as_ref().expect("typo quick fix");
        assert_eq!(
            apply_text_fix("1file: size:>mb", fix).as_deref(),
            Some("file: size:>mb")
        );
        assert_eq!(report.diagnostics[1].kind, DiagnosticKind::InvalidSize);
        assert_eq!(report.diagnostics[1].span, 12..15);
    }

    #[test]
    fn validates_reversed_ranges_and_swaps_bounds() {
        let report = lint(
            "size:500mb..10mb dm:2025-12-01..2025-01-01 depth:5..2",
            Options::default(),
        );
        assert_eq!(report.diagnostics.len(), 3);
        for d in &report.diagnostics {
            assert_eq!(d.kind, DiagnosticKind::InvalidRangeOrder);
            assert!(matches!(d.fix, Some(QuickFix::SwapRange { .. })));
        }
        let patched = apply_text_fix(
            "size:500mb..10mb",
            lint("size:500mb..10mb", Options::default()).diagnostics[0]
                .fix
                .as_ref()
                .unwrap(),
        );
        assert_eq!(patched.as_deref(), Some("size:10mb..500mb"));
    }

    #[test]
    fn detects_structural_errors_and_raw_or_pill_warnings() {
        let q = r#"("hello | !"#;
        let report = lint(q, Options::default());
        assert!(report.has_errors());
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.kind == DiagnosticKind::UnterminatedQuote)
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.kind == DiagnosticKind::UnclosedParen)
        );

        let raw_warn = lint(
            "size:>100mb",
            Options {
                regex: true,
                ..Options::default()
            },
        );
        assert!(!raw_warn.has_errors());
        assert!(raw_warn.has_warnings());
        assert_eq!(raw_warn.diagnostics[0].fix, Some(QuickFix::DisableRawMode));

        let pill_warn = lint(
            "file: *.rs",
            Options {
                directories: Some(true),
                ..Options::default()
            },
        );
        assert!(!pill_warn.has_errors());
        assert!(pill_warn.has_warnings());
        assert_eq!(
            pill_warn.diagnostics[0].kind,
            DiagnosticKind::ConflictsWithFoldersPill
        );
        assert_eq!(pill_warn.diagnostics[0].fix, Some(QuickFix::ClearTypePill));
    }

    #[test]
    fn valid_queries_produce_syntax_highlights_and_zero_diagnostics() {
        let report = lint(
            "file: ext:mp4;mov size:>100mb dm:last7days (foo | !bar)",
            Options::default(),
        );
        assert_eq!(report.diagnostics, Vec::new());
        assert!(report.tokens.iter().any(|t| t.kind == TokenKind::Modifier));
        assert!(report.tokens.iter().any(|t| t.kind == TokenKind::Operator));

        let natural = lint(
            "ext:zip;dmg alloc:>500m dm:last7d modified:7d date:24h size:>1.5gb dm:2025/01/15 dm:thisweek type:pdf empty:",
            Options::default(),
        );
        assert_eq!(natural.diagnostics, Vec::new());
    }

    #[test]
    fn lint_handles_empty_ext_dup_mode_dangling_ops_and_multibyte_utf8() {
        let ext_rep = lint("ext:png;", Options::default());
        assert_eq!(ext_rep.diagnostics.len(), 1);
        assert_eq!(ext_rep.diagnostics[0].kind, DiagnosticKind::EmptyExtension);
        assert_eq!(
            apply_text_fix("ext:png;", ext_rep.diagnostics[0].fix.as_ref().unwrap()).as_deref(),
            Some("ext:png")
        );

        let dup_rep = lint("dup:hash", Options::default());
        assert_eq!(dup_rep.diagnostics[0].kind, DiagnosticKind::InvalidDupMode);

        let dangling = lint("中文 |", Options::default());
        assert_eq!(
            dangling.diagnostics[0].kind,
            DiagnosticKind::DanglingOperator { op: "|" }
        );
        assert_eq!(
            apply_text_fix("中文 |", dangling.diagnostics[0].fix.as_ref().unwrap()).as_deref(),
            Some("中文")
        );

        let close_paren = lint("foo)", Options::default());
        assert_eq!(
            close_paren.diagnostics[0].kind,
            DiagnosticKind::UnexpectedCloseParen
        );
        assert_eq!(
            apply_text_fix("foo)", close_paren.diagnostics[0].fix.as_ref().unwrap()).as_deref(),
            Some("foo")
        );
    }
}
