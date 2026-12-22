//! Source-level shape recorded only on demand. The execution tree has already
//! folded names, compiled patterns and resolved relative dates to timestamps.
use super::{ParseError, parse_recording};
use crate::time::LocalTimeSource;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Syntax {
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
    Term {
        raw: String,
        key: String,
        value: String,
        quoted: bool,
    },
}

/// Read a query in the standard expression language, preserving original tokens.
/// Whole-input case or regular expression modes are handled by the caller.
///
/// # Errors
/// Returns exactly the regular parser's errors and byte offsets.
pub fn syntax(text: &str) -> Result<Syntax, ParseError> {
    let mut stack = Vec::new();
    parse_recording(text, false, false, &LocalTimeSource, Some(&mut stack))?;
    Ok(stack.pop().unwrap_or_else(|| Syntax::All(Vec::new())))
}

/// Encode one operand for the existing grammar. Backslashes are literal except
/// immediately before a quote inside a quoted segment. Keep a trailing run
/// outside the closing quote so that the quote cannot become part of the value.
#[must_use]
pub fn operand(value: &str, force_quotes: bool) -> String {
    if !force_quotes
        && !value.starts_with('!')
        && !value
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '|' | '"' | ':'))
    {
        return value.to_owned();
    }
    let head = value.trim_end_matches('\\');
    format!("\"{}\"{}", head.replace('"', "\\\""), &value[head.len()..])
}

#[cfg(test)]
mod tests {
    use super::{Syntax, operand, syntax};
    use crate::parser::parse;

    #[test]
    fn operands_are_exactly_one_token_including_quotes_and_backslashes() {
        for value in [
            "a",
            "a b",
            "!name",
            "a|b",
            r#"C:\"report""#,
            r"a\",
            r#"\""#,
            "中文\" 项目|报告 (v2)",
            "ext:pdf",
            "😺",
            "\\",
            "\t\n",
            "(x)\\\\",
        ] {
            for force in [false, true] {
                let raw = operand(value, force);
                let Syntax::Term {
                    value: actual, key, ..
                } = syntax(&raw).unwrap()
                else {
                    panic!("{raw}")
                };
                assert_eq!(actual, value, "{raw}");
                assert_eq!(key, "");
            }
        }
    }

    #[test]
    fn operator_precedence_and_bad_input_are_shared_with_execution() {
        let Syntax::Any(xs) = syntax(r#"!((a b) | "c d") | e path:"x(y)""#).unwrap() else {
            panic!()
        };
        assert!(matches!(&xs[..], [Syntax::Not(_), Syntax::All(_)]));
        for bad in [
            "(",
            "|",
            "a(b)",
            "abc |",
            r#""text"#,
            "size:4..2",
            "dm:last0d",
            "无效:项目",
            &"!".repeat(65),
        ] {
            assert_eq!(syntax(bad).unwrap_err(), parse(bad).unwrap_err());
        }
    }
}
