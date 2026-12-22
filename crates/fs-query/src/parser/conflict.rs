use super::{Expr, Field, Query};
use std::collections::HashSet;

#[derive(Default)]
struct Constraints<'a> {
    allowed_ext: Option<HashSet<&'a [u8]>>,
    excluded_ext: HashSet<&'a [u8]>,
    dir: Option<bool>,
    ranges: [Option<(i128, i128)>; 5],
    flags: u16,
    excluded: u16,
}
impl<'a> Constraints<'a> {
    fn contradicts(&mut self, expr: &'a Expr, negative: bool) -> bool {
        let flag = match expr {
            Expr::Not(inner) => return self.contradicts(inner, !negative),
            Expr::All(xs) if !negative => return xs.iter().any(|e| self.contradicts(e, false)),
            Expr::Any(xs) if negative => return xs.iter().any(|e| self.contradicts(e, true)),
            Expr::Dir(dir) => {
                return self
                    .dir
                    .replace(*dir != negative)
                    .is_some_and(|prev| prev != (*dir != negative));
            }
            Expr::Ext(values) => {
                if negative {
                    self.excluded_ext.extend(values.iter().map(Vec::as_slice));
                    if let Some(allowed) = self.allowed_ext.as_mut() {
                        allowed.retain(|ext| !self.excluded_ext.contains(*ext));
                    }
                } else {
                    let allowed = values
                        .iter()
                        .map(Vec::as_slice)
                        .filter(|ext| {
                            !self.excluded_ext.contains(*ext)
                                && self
                                    .allowed_ext
                                    .as_ref()
                                    .is_none_or(|prior| prior.contains(*ext))
                        })
                        .collect();
                    self.allowed_ext = Some(allowed);
                }
                return self.allowed_ext.as_ref().is_some_and(HashSet::is_empty);
            }
            Expr::Number(f, lo, hi) if !negative => {
                let index = match f {
                    Field::Size => 0,
                    Field::Alloc => 1,
                    Field::Modified => 2,
                    Field::Created => 3,
                    Field::Depth => 4,
                };
                let default = match f {
                    Field::Alloc | Field::Size => (0, i128::from(u64::MAX)),
                    Field::Depth => (0, i128::from(u16::MAX)),
                    _ => (i128::MIN, i128::MAX),
                };
                let (a, b) = self.ranges[index].get_or_insert(default);
                *a = (*a).max(*lo);
                *b = (*b).min(*hi);
                return *a > *b || (*f == Field::Created && self.flags & 4 != 0);
            }
            Expr::Trashed => 1,
            Expr::Dataless => 2,
            Expr::CreatedUnknown if !negative && self.ranges[3].is_some() => return true,
            Expr::CreatedUnknown => 4,
            Expr::Flag(flag) if *flag == fs_index::EntryFlags::IS_HIDDEN => 8,
            Expr::Flag(_) => 16,
            // An alternative can be satisfiable even if one branch conflicts.
            _ => return false,
        };
        if negative {
            self.excluded |= flag;
        } else {
            self.flags |= flag;
        }
        self.flags & self.excluded != 0
    }
}
impl Query {
    /// Only report demonstrable contradictions in conjunctive constraints.
    /// A warning never changes execution, including for legacy saved searches.
    #[must_use]
    pub fn contradiction(&self) -> bool {
        Constraints::default().contradicts(&self.expr, false)
    }
}

/// Restrict by explicit file/folder predicates only. Other terms may match
/// either kind, including a quoted filename that looks like a modifier.
fn accepts_kind(expr: &Expr, folder: bool, negated: bool) -> bool {
    match expr {
        Expr::Not(inner) => accepts_kind(inner, folder, !negated),
        Expr::Dir(dir) => (*dir == folder) != negated,
        Expr::All(items) | Expr::Any(items) => {
            let accepts = |item| accepts_kind(item, folder, negated);
            if matches!(expr, Expr::All(_)) == negated {
                items.iter().any(accepts)
            } else {
                items.iter().all(accepts)
            }
        }
        _ => true,
    }
}

impl Query {
    #[must_use]
    pub fn required_directory(&self) -> Option<bool> {
        match (
            accepts_kind(&self.expr, false, false),
            accepts_kind(&self.expr, true, false),
        ) {
            (true, false) => Some(false),
            (false, true) => Some(true),
            _ => None,
        }
    }
}

#[test]
fn explicit_kind_is_preserved_under_groups_negation_and_literal_text() {
    for (expr, expected) in [
        ("folder: *.app", Some(true)),
        ("dir: | folder: !hidden:", Some(true)),
        ("!file:", Some(true)),
        ("!(folder: | hidden:)", Some(false)),
        ("file: size:>100mb", Some(false)),
        ("folder: | file:", None),
        ("folder: | report", None),
        ("file: folder:", None),
        ("case:\"folder:\"", None),
    ] {
        assert_eq!(
            super::parse(expr).unwrap().required_directory(),
            expected,
            "{expr}"
        );
    }
}
