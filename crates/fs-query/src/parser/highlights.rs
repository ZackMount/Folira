use super::{Expr, Query, Target};

enum HighlightRule {
    Regex(regex::bytes::Regex),
    Text {
        needle: Vec<u8>,
        case_sensitive: bool,
    },
    Glob {
        re: regex::bytes::Regex,
        case_sensitive: bool,
    },
    Fuzzy {
        needle: Vec<u8>,
        allow_fuzzy: bool,
        allow_typo: bool,
    },
}

#[derive(Default)]
pub struct Highlights(Vec<(bool, HighlightRule)>);

impl Query {
    /// # Errors
    /// Reports regular expression size limits when compiling literal display matches.
    pub fn highlights(&self) -> Result<Highlights, regex::Error> {
        let mut out = vec![];
        let mut stack = vec![(&self.expr, false)];
        while let Some((expr, negative)) = stack.pop() {
            match expr {
                Expr::All(xs) | Expr::Any(xs) => stack.extend(xs.iter().map(|x| (x, negative))),
                Expr::Not(x) => stack.push((x, !negative)),
                Expr::Regex(r) if !negative => {
                    out.push((false, HighlightRule::Regex(r.0.clone())));
                }
                Expr::Glob(target, glob) if !negative => {
                    let case_sensitive = matches!(target, Target::Case | Target::CasePath);
                    if let Some(re) = glob.highlight_regex(case_sensitive)? {
                        out.push((
                            matches!(target, Target::Path | Target::CasePath | Target::Parent),
                            HighlightRule::Glob { re, case_sensitive },
                        ));
                    }
                }
                Expr::Text(target, text) if !negative => {
                    if matches!(
                        target,
                        Target::FuzzyName | Target::TypoName | Target::FuzzyTypoName
                    ) {
                        out.push((
                            false,
                            HighlightRule::Fuzzy {
                                needle: text.clone(),
                                allow_fuzzy: matches!(
                                    target,
                                    Target::FuzzyName | Target::FuzzyTypoName
                                ),
                                allow_typo: matches!(
                                    target,
                                    Target::TypoName | Target::FuzzyTypoName
                                ),
                            },
                        ));
                    } else {
                        out.push((
                            matches!(target, Target::Path | Target::CasePath | Target::Parent),
                            HighlightRule::Text {
                                needle: text.clone(),
                                case_sensitive: matches!(target, Target::Case | Target::CasePath),
                            },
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
                HighlightRule::Regex(re) => {
                    for m in re.find_iter(bytes) {
                        ranges.push(m.range());
                    }
                }
                HighlightRule::Text {
                    needle,
                    case_sensitive,
                } => {
                    crate::unicode::highlight_text(text, needle, *case_sensitive, &mut ranges);
                }
                HighlightRule::Glob { re, case_sensitive } => {
                    crate::unicode::highlight_glob(text, re, *case_sensitive, &mut ranges);
                }
                HighlightRule::Fuzzy {
                    needle,
                    allow_fuzzy,
                    allow_typo,
                } => {
                    let before = ranges.len();
                    crate::unicode::highlight_text(text, needle, false, &mut ranges);
                    if ranges.len() == before {
                        if *allow_fuzzy && crate::pinyin::has_cjk(bytes) {
                            crate::pinyin::highlight_ranges(text, needle, &mut ranges);
                        }
                        if *allow_fuzzy && ranges.len() == before {
                            crate::fuzzy::highlight_ranges(text, needle, &mut ranges);
                        }
                        if *allow_typo && ranges.len() == before {
                            crate::typo::highlight_ranges(text, needle, &mut ranges);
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
