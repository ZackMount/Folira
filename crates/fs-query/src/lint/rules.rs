use super::{
    ALL_MODIFIERS, Diagnostic, DiagnosticKind, QuickFix, Severity, VALUE_MODIFIERS,
    ZERO_ARG_MODIFIERS, scanner::Linter,
};
use crate::parser::{Field, dates, size};
use std::ops::Range;

impl Linter<'_> {
    pub(super) fn validate_modifier(
        &mut self,
        full_span: Range<usize>,
        key_span: Range<usize>,
        val_span: Range<usize>,
        raw_key: &str,
        value: &str,
    ) {
        let lower = raw_key.to_ascii_lowercase();
        let k = lower.as_str();
        if ZERO_ARG_MODIFIERS.contains(&k) {
            self.validate_zero_arg(full_span, val_span, k, value);
            return;
        }
        if !VALUE_MODIFIERS.contains(&k) {
            let suggestion = suggest_modifier(k);
            let fix = suggestion.map(|sug| {
                let raw_val = &self.input[val_span.clone()];
                let replacement = if raw_val.is_empty() {
                    format!("{sug}:")
                } else if ZERO_ARG_MODIFIERS.contains(&sug) {
                    format!("{sug}: {raw_val}")
                } else {
                    format!("{sug}:{raw_val}")
                };
                QuickFix::ReplaceText {
                    span: full_span.clone(),
                    replacement,
                }
            });
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: key_span,
                kind: DiagnosticKind::UnknownModifier {
                    modifier: raw_key.to_owned(),
                    suggestion,
                },
                fix,
            });
            return;
        }
        if value.is_empty() {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: full_span,
                kind: DiagnosticKind::MissingValue {
                    modifier: raw_key.to_owned(),
                },
                fix: None,
            });
            return;
        }
        self.validate_value_modifier(full_span, val_span, k, value);
    }

    fn validate_zero_arg(
        &mut self,
        full_span: Range<usize>,
        val_span: Range<usize>,
        k: &str,
        value: &str,
    ) {
        if !value.is_empty() {
            let raw_val = &self.input[val_span];
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: full_span.clone(),
                kind: DiagnosticKind::UnknownModifier {
                    modifier: format!("{k}:{raw_val}"),
                    suggestion: None,
                },
                fix: Some(QuickFix::ReplaceText {
                    span: full_span,
                    replacement: format!("{k}: {raw_val}"),
                }),
            });
            return;
        }
        if matches!(k, "folder" | "dir") && self.options.directories == Some(false) {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Warning,
                span: full_span,
                kind: DiagnosticKind::ConflictsWithFilesPill,
                fix: Some(QuickFix::ClearTypePill),
            });
        } else if k == "file" && self.options.directories == Some(true) {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Warning,
                span: full_span,
                kind: DiagnosticKind::ConflictsWithFoldersPill,
                fix: Some(QuickFix::ClearTypePill),
            });
        }
    }

    fn validate_value_modifier(
        &mut self,
        full_span: Range<usize>,
        val_span: Range<usize>,
        k: &str,
        value: &str,
    ) {
        match k {
            "ext" | "type" => {
                let parts: Vec<&str> = value
                    .split([';', ','])
                    .map(|s| s.trim_start_matches('.'))
                    .collect();
                if parts.iter().any(|p| p.is_empty()) {
                    let cleaned: Vec<&str> = parts.into_iter().filter(|p| !p.is_empty()).collect();
                    let fix = (!cleaned.is_empty()).then(|| QuickFix::ReplaceText {
                        span: full_span,
                        replacement: format!(
                            "{k}:{}",
                            crate::parser::operand(&cleaned.join(";"), false)
                        ),
                    });
                    self.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        span: val_span,
                        kind: DiagnosticKind::EmptyExtension,
                        fix,
                    });
                }
            }
            "size" | "alloc" | "disk" => self.validate_numeric_range(Field::Size, val_span, value),
            "dm" | "modified" | "date" | "mtime" => {
                self.validate_numeric_range(Field::Modified, val_span, value);
            }
            "dc" | "created" | "birthtime" => {
                if !value.eq_ignore_ascii_case("unknown") {
                    self.validate_numeric_range(Field::Created, val_span, value);
                }
            }
            "depth" => self.validate_numeric_range(Field::Depth, val_span, value),
            "dup" if !value.eq_ignore_ascii_case("name") && !value.eq_ignore_ascii_case("size") => {
                let target = if value.to_ascii_lowercase().starts_with('n') {
                    "dup:name"
                } else {
                    "dup:size"
                };
                self.diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    span: val_span,
                    kind: DiagnosticKind::InvalidDupMode,
                    fix: Some(QuickFix::ReplaceText {
                        span: full_span,
                        replacement: target.to_owned(),
                    }),
                });
            }
            "regex" if regex::bytes::Regex::new(&format!("(?i){value}")).is_err() => {
                self.diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    span: val_span,
                    kind: DiagnosticKind::InvalidRegex,
                    fix: None,
                });
            }
            _ => {}
        }
    }

    fn validate_numeric_range(&mut self, field: Field, val_span: Range<usize>, value: &str) {
        let invalid_kind = match field {
            Field::Size | Field::Alloc => DiagnosticKind::InvalidSize,
            Field::Modified | Field::Created => DiagnosticKind::InvalidDate,
            Field::Depth => DiagnosticKind::InvalidDepth,
        };
        let parse_atom = |x: &str| -> Option<(i128, i128)> {
            match field {
                Field::Modified | Field::Created => dates(x),
                Field::Depth => x
                    .parse::<u16>()
                    .ok()
                    .map(|n| (i128::from(n), i128::from(n))),
                Field::Size | Field::Alloc => size(x).map(|n| (i128::from(n), i128::from(n))),
            }
        };
        if let Some((a, b)) = value.split_once("..") {
            match (parse_atom(a), parse_atom(b)) {
                (Some((l, _)), Some((_, h))) if l <= h => {}
                (Some(_), Some(_)) => {
                    self.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        span: val_span.clone(),
                        kind: DiagnosticKind::InvalidRangeOrder,
                        fix: Some(QuickFix::SwapRange {
                            span: val_span,
                            replacement: format!("{b}..{a}"),
                        }),
                    });
                }
                _ => {
                    self.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        span: val_span,
                        kind: invalid_kind,
                        fix: None,
                    });
                }
            }
            return;
        }
        let body = [">=", "<=", ">", "<", "==", "="]
            .into_iter()
            .find_map(|op| value.strip_prefix(op))
            .unwrap_or(value);
        if parse_atom(body).is_none() {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: val_span,
                kind: invalid_kind,
                fix: None,
            });
        }
    }
}

fn suggest_modifier(input: &str) -> Option<&'static str> {
    match input {
        "dirs" | "directory" | "folders" => return Some("folder"),
        "files" => return Some("file"),
        "sz" | "bytes" => return Some("size"),
        "allocated" => return Some("alloc"),
        "mod" => return Some("dm"),
        "birth" | "create" | "ctime" => return Some("dc"),
        "trash" => return Some("trashed"),
        "dot" | "hide" => return Some("hidden"),
        "sym" | "links" => return Some("symlink"),
        "fuzzy" => return Some("typo"),
        "extension" | "exts" => return Some("ext"),
        "re" | "rx" | "regexp" => return Some("regex"),
        "duplicate" | "dups" | "dupe" => return Some("dup"),
        "cloud" | "icloud" => return Some("dataless"),
        "word" => return Some("ww"),
        "level" | "lvl" => return Some("depth"),
        _ => {}
    }
    if input.is_empty() || input.len() > 14 {
        return None;
    }
    let mut best: Option<(&'static str, usize)> = None;
    for &candidate in ALL_MODIFIERS {
        let dist = levenshtein(input.as_bytes(), candidate.as_bytes());
        let max_dist = if candidate.len() <= 3 { 1 } else { 2 };
        if dist <= max_dist && best.is_none_or(|(_, d)| dist < d) {
            best = Some((candidate, dist));
        }
    }
    best.map(|(cand, _)| cand)
}

fn levenshtein(a: &[u8], b: &[u8]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, &ac) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, &bc) in b.iter().enumerate() {
            let cost = usize::from(ac != bc);
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}
