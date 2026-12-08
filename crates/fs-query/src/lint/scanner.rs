use super::{
    Diagnostic, DiagnosticKind, HighlightSpan, MAX_NESTING, QuickFix, Severity, TokenKind,
};
use crate::parser::Options;
use std::ops::Range;

pub(super) struct Linter<'a> {
    pub(super) input: &'a str,
    pub(super) options: Options,
    pos: usize,
    tokens: Vec<HighlightSpan>,
    pub(super) diagnostics: Vec<Diagnostic>,
    open_parens: Vec<(usize, bool)>,
    expect_term: bool,
    pending_or: Option<Range<usize>>,
    pending_not: Option<Range<usize>>,
}

pub(super) fn scan(input: &str, options: Options) -> (Vec<HighlightSpan>, Vec<Diagnostic>) {
    let mut state = Linter::new(input, options);
    state.scan_all();
    state.finish();
    (state.tokens, state.diagnostics)
}

impl<'a> Linter<'a> {
    fn new(input: &'a str, options: Options) -> Self {
        Self {
            input,
            options,
            pos: 0,
            tokens: Vec::new(),
            diagnostics: Vec::new(),
            open_parens: Vec::new(),
            expect_term: true,
            pending_or: None,
            pending_not: None,
        }
    }

    fn peek(&self) -> Option<char> {
        self.input[self.pos..].chars().next()
    }

    fn skip_space(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_whitespace() {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
    }

    fn scan_all(&mut self) {
        while self.pos < self.input.len() {
            self.skip_space();
            let Some(c) = self.peek() else {
                break;
            };
            match c {
                '(' => self.scan_open_paren(),
                ')' => self.scan_close_paren(),
                '|' => self.scan_or(),
                '!' => self.scan_not(),
                _ => self.scan_term(),
            }
        }
    }

    fn scan_open_paren(&mut self) {
        let start = self.pos;
        self.pos += 1;
        self.tokens.push(HighlightSpan {
            span: start..self.pos,
            kind: TokenKind::Operator,
        });
        if self.open_parens.len() >= MAX_NESTING {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: start..self.pos,
                kind: DiagnosticKind::NestingLimit,
                fix: None,
            });
        }
        self.open_parens.push((start, false));
        self.pending_or = None;
        self.pending_not = None;
        self.expect_term = true;
    }

    fn scan_close_paren(&mut self) {
        let start = self.pos;
        self.pos += 1;
        self.flush_dangling_before_delimiter();
        if let Some((open_pos, has_term)) = self.open_parens.pop() {
            self.tokens.push(HighlightSpan {
                span: start..self.pos,
                kind: TokenKind::Operator,
            });
            if !has_term {
                self.diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    span: open_pos..self.pos,
                    kind: DiagnosticKind::EmptyGroup,
                    fix: Some(QuickFix::Remove {
                        span: open_pos..self.pos,
                    }),
                });
            } else if let Some(parent) = self.open_parens.last_mut() {
                parent.1 = true;
            }
            self.expect_term = false;
        } else {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: start..self.pos,
                kind: DiagnosticKind::UnexpectedCloseParen,
                fix: Some(QuickFix::Remove {
                    span: start..self.pos,
                }),
            });
        }
    }

    fn scan_or(&mut self) {
        let start = self.pos;
        self.pos += 1;
        let span = start..self.pos;
        self.tokens.push(HighlightSpan {
            span: span.clone(),
            kind: TokenKind::Operator,
        });
        if let Some(not_span) = self.pending_not.take() {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: not_span.clone(),
                kind: DiagnosticKind::DanglingOperator { op: "!" },
                fix: Some(QuickFix::Remove { span: not_span }),
            });
        }
        if self.expect_term || self.pending_or.is_some() {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: span.clone(),
                kind: DiagnosticKind::DanglingOperator { op: "|" },
                fix: Some(QuickFix::Remove { span }),
            });
        } else {
            self.pending_or = Some(span);
            self.expect_term = true;
        }
    }

    fn scan_not(&mut self) {
        let start = self.pos;
        self.pos += 1;
        let span = start..self.pos;
        self.tokens.push(HighlightSpan {
            span: span.clone(),
            kind: TokenKind::Operator,
        });
        self.pending_or = None;
        self.pending_not = Some(span);
        self.expect_term = true;
    }

    fn scan_term(&mut self) {
        let start = self.pos;
        let mut decoded = String::new();
        let mut quoted = false;
        let mut quote_start = start;
        let mut colon_decoded = None;
        let mut colon_raw = None;
        while let Some(c) = self.peek() {
            if !quoted && (c.is_whitespace() || "()|".contains(c)) {
                break;
            }
            let ch_start = self.pos;
            self.pos += c.len_utf8();
            if c == '"' {
                if !quoted {
                    quote_start = ch_start;
                }
                quoted = !quoted;
                continue;
            }
            if quoted && c == '\\' && self.peek() == Some('"') {
                self.pos += 1;
                decoded.push('"');
                continue;
            }
            if !quoted && c == ':' && colon_decoded.is_none() {
                colon_decoded = Some(decoded.len());
                colon_raw = Some(ch_start);
            }
            decoded.push(c);
        }
        let end = self.pos;
        self.mark_term_consumed();
        if quoted {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: quote_start..end,
                kind: DiagnosticKind::UnterminatedQuote,
                fix: Some(QuickFix::Insert {
                    offset: end,
                    text: "\"".into(),
                }),
            });
            return;
        }
        if decoded.is_empty() {
            // `""` empty quoted term — parser rejects as expected term.
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: start..end,
                kind: DiagnosticKind::EmptyGroup,
                fix: Some(QuickFix::Remove { span: start..end }),
            });
            return;
        }
        let (Some(c_dec), Some(c_raw)) = (colon_decoded, colon_raw) else {
            self.tokens.push(HighlightSpan {
                span: start..end,
                kind: TokenKind::Plain,
            });
            return;
        };
        let raw_key = &decoded[..c_dec];
        let value = &decoded[c_dec + 1..];
        let key_span = start..c_raw + 1;
        let val_span = c_raw + 1..end;
        self.tokens.push(HighlightSpan {
            span: key_span.clone(),
            kind: TokenKind::Modifier,
        });
        if !val_span.is_empty() {
            self.tokens.push(HighlightSpan {
                span: val_span.clone(),
                kind: TokenKind::Value,
            });
        }
        self.validate_modifier(start..end, key_span, val_span, raw_key, value);
    }

    fn mark_term_consumed(&mut self) {
        self.pending_or = None;
        self.pending_not = None;
        self.expect_term = false;
        if let Some(frame) = self.open_parens.last_mut() {
            frame.1 = true;
        }
    }

    fn flush_dangling_before_delimiter(&mut self) {
        if let Some(span) = self.pending_or.take() {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: span.clone(),
                kind: DiagnosticKind::DanglingOperator { op: "|" },
                fix: Some(QuickFix::Remove { span }),
            });
        }
        if let Some(span) = self.pending_not.take() {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: span.clone(),
                kind: DiagnosticKind::DanglingOperator { op: "!" },
                fix: Some(QuickFix::Remove { span }),
            });
        }
    }

    fn finish(&mut self) {
        self.flush_dangling_before_delimiter();
        let end = self.input.len();
        for (open_pos, _) in std::mem::take(&mut self.open_parens) {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                span: open_pos..open_pos + 1,
                kind: DiagnosticKind::UnclosedParen,
                fix: Some(QuickFix::Insert {
                    offset: end,
                    text: ")".into(),
                }),
            });
        }
    }
}
