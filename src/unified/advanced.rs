//! Advanced search drafts only contain source syntax. Compiled queries and
//! relative calendar boundaries stay in the normal search worker.
mod draft;
mod encode;
mod rule;
pub(crate) use draft::{Draft, Target, Validation};
use fs_query::parser::{self, ParseError, Syntax};
pub(crate) use rule::{Field, Media, Op, Rule, Unit, extensions};
use std::{collections::HashMap, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Join {
    All,
    Any,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Part {
    Group(Join, Vec<Node>),
    Test(Rule),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Node {
    pub id: u64,
    pub negative: bool,
    pub part: Part,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Problem {
    Missing,
    Invalid,
    Range,
    Nesting,
}

impl Problem {
    fn syntax(e: &ParseError) -> Self {
        if e.message == "nesting limit" {
            Self::Nesting
        } else {
            Self::Invalid
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Issue {
    pub id: u64,
    pub problem: Problem,
}

#[derive(Debug, PartialEq, Eq)]
struct Source {
    raw: String,
    error: Option<Problem>,
    root: Node,
    terms: HashMap<u64, (Rule, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Document {
    pub root: Node,
    source: Arc<Source>,
}

impl Node {
    pub fn new(id: u64, part: Part) -> Self {
        Self {
            id,
            negative: false,
            part,
        }
    }
    pub fn group(id: u64) -> Self {
        Self::new(id, Part::Group(Join::All, vec![]))
    }
    pub fn row(id: u64, field: Field) -> Self {
        Self::new(id, Part::Test(Rule::new(field)))
    }

    pub fn children(&self) -> &[Self] {
        match &self.part {
            Part::Group(_, nodes) => nodes,
            Part::Test(_) => &[],
        }
    }
    pub fn find_mut(&mut self, id: u64) -> Option<&mut Self> {
        if self.id == id {
            return Some(self);
        }
        match &mut self.part {
            Part::Group(_, nodes) => nodes.iter_mut().find_map(|n| n.find_mut(id)),
            Part::Test(_) => None,
        }
    }
    pub fn count(&self) -> usize {
        match &self.part {
            Part::Group(_, nodes) => nodes.iter().map(Self::count).sum(),
            Part::Test(_) => 1,
        }
    }
    pub fn remove(&mut self, id: u64) -> bool {
        let Part::Group(_, items) = &mut self.part else {
            return false;
        };
        if let Some(pos) = items.iter().position(|n| n.id == id) {
            items.remove(pos);
            return true;
        }
        items.iter_mut().any(|child| child.remove(id))
    }
    pub fn push(&mut self, child: Self) {
        if let Part::Group(_, items) = &mut self.part {
            items.push(child);
        }
    }
    fn capture(
        syntax: Syntax,
        next: &mut u64,
        spelling: &mut HashMap<u64, (Rule, String)>,
    ) -> Self {
        if let Syntax::Not(inner) = syntax {
            let mut node = Self::capture(*inner, next, spelling);
            if node.negative {
                node = Self::new(*next, Part::Group(Join::All, vec![node]));
                *next += 1;
            }
            node.negative = true;
            return node;
        }
        let id = *next;
        *next += 1;
        let join = if matches!(syntax, Syntax::Any(_)) {
            Join::Any
        } else {
            Join::All
        };
        let part = match syntax {
            Syntax::All(items) | Syntax::Any(items) => Part::Group(
                join,
                items
                    .into_iter()
                    .map(|e| Self::capture(e, next, spelling))
                    .collect(),
            ),
            Syntax::Term {
                raw,
                key,
                value,
                quoted,
            } => {
                let rule = Rule::parse(&key, &value, quoted, &raw);
                spelling.insert(id, (rule.clone(), raw));
                Part::Test(rule)
            }
            Syntax::Not(_) => unreachable!(),
        };
        Self::new(id, part)
    }
}

// Very deep or wide legacy expressions must not expand into thousands of live
// widgets or exhaust the UI thread stack. Their complete source stays editable.
pub(crate) const VISUAL_DEPTH: usize = 8;
fn fits_form(syntax: &Syntax, level: usize, budget: &mut usize) -> bool {
    if level > VISUAL_DEPTH || *budget == 0 {
        return false;
    }
    *budget -= 1;
    match syntax {
        Syntax::Not(inner) => fits_form(inner, level + 1, budget),
        Syntax::Term { .. } => true,
        Syntax::All(children) | Syntax::Any(children) => children
            .iter()
            .all(|child| fits_form(child, level + 1, budget)),
    }
}
impl Document {
    pub fn original(&self) -> &str {
        &self.source.raw
    }
    pub fn untouched(&self) -> bool {
        self.root == self.source.root
    }

    pub fn parse(text: &str, next: &mut u64) -> Result<Self, ParseError> {
        let mut terms = HashMap::new();
        let syntax = parser::syntax(text)?;
        if !fits_form(&syntax, 0, &mut 192) {
            return Ok(Self::raw(text, next, None));
        }
        let mut root = Node::capture(syntax, next, &mut terms);
        if matches!(root.part, Part::Test(_)) {
            root = Node::new(*next, Part::Group(Join::All, vec![root]));
            *next += 1;
        }
        Ok(Self {
            source: Arc::new(Source {
                raw: text.into(),
                error: None,
                root: root.clone(),
                terms,
            }),
            root,
        })
    }
    pub fn from_input(text: &str, next: &mut u64) -> Self {
        Self::parse(text, next).unwrap_or_else(|e| Self::raw(text, next, Some(Problem::syntax(&e))))
    }

    fn raw(text: &str, next: &mut u64, error: Option<Problem>) -> Self {
        let mut root = Node::group(*next);
        root.push(Node::new(*next + 1, Part::Test(Rule::raw(text))));
        *next += 2;
        let source = Arc::new(Source {
            raw: text.into(),
            error,
            root: root.clone(),
            terms: HashMap::new(),
        });
        Self { root, source }
    }

    pub fn expression(&self) -> Result<String, Issue> {
        if self.untouched() {
            return match self.source.error {
                Some(problem) => Err(Issue {
                    id: self.root.id,
                    problem,
                }),
                None => Ok(self.source.raw.clone()),
            };
        }
        self.render(&self.root, true)
    }
    fn render(&self, node: &Node, root: bool) -> Result<String, Issue> {
        let fail = |problem| Issue {
            id: node.id,
            problem,
        };
        let mut clause = match &node.part {
            Part::Group(join, items) => {
                if items.is_empty() {
                    return if root {
                        Ok(String::new())
                    } else {
                        Err(fail(Problem::Missing))
                    };
                }
                let glue = if *join == Join::All { " " } else { " | " };
                let children = items
                    .iter()
                    .map(|item| self.render(item, false))
                    .collect::<Result<Vec<_>, _>>()?;
                let body = children.join(glue);
                if !root || node.negative {
                    format!("({body})")
                } else {
                    body
                }
            }
            Part::Test(rule) => {
                if let Some((initial, raw)) = self.source.terms.get(&node.id)
                    && initial == rule
                {
                    raw.clone()
                } else {
                    rule.encode().map_err(fail)?
                }
            }
        };
        if node.negative {
            clause.insert(0, '!');
        }
        Ok(clause)
    }
}

#[cfg(test)]
mod tests;
