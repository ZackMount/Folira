use crate::{
    i18n::Strings,
    unified::{
        SearchState,
        advanced::{Draft, Field, Join, Media, Node, Op, Part, Rule, Unit, extensions},
    },
};
use std::{cell::RefCell, collections::VecDeque, sync::Arc};

pub(crate) fn field(f: Field, s: &Strings) -> &'static str {
    match f {
        Field::Name => s.adv_name,
        Field::Category => s.adv_type,
        Field::Ext => s.extension,
        Field::Size => s.adv_size,
        Field::Alloc => s.allocated,
        Field::Modified => s.modified,
        Field::Created => s.created,
        Field::Path => s.path,
        Field::Parent => s.adv_parent,
        Field::Depth => s.adv_depth,
        Field::Item => s.adv_item,
        Field::Hidden => s.hidden,
        Field::Empty => s.adv_empty,
        Field::Symlink => s.symlink,
        Field::Dataless => s.adv_cloud,
        Field::Trashed => s.trashed,
        Field::Duplicate => s.adv_dup,
        Field::Regex => s.regex,
        Field::Case => s.case_sensitive,
        Field::Word => s.adv_word,
        Field::Typo => s.adv_typo,
        Field::Raw => s.adv_raw,
    }
}
pub(crate) fn operation(op: Op, field: Field, s: &Strings) -> &'static str {
    match op {
        Op::Contains => s.adv_contains,
        Op::Phrase => s.adv_phrase,
        Op::Prefix => s.adv_starts,
        Op::Suffix => s.adv_ends,
        Op::Glob => s.adv_glob,
        Op::Equal if field.date() => s.adv_on,
        Op::Min if field.date() => s.adv_since,
        Op::Max if field.date() => s.adv_until,
        Op::Greater if field.date() => s.adv_after,
        Op::Less if field.date() => s.adv_before,
        Op::Greater => s.adv_greater,
        Op::Less => s.adv_less,
        Op::Equal => s.adv_equal,
        Op::Min => s.adv_min,
        Op::Max => s.adv_max,
        Op::Between => s.adv_between,
        Op::Recent => s.adv_recent,
        Op::Unknown => s.unknown,
        Op::File => s.files,
        Op::Folder => s.folders,
        Op::ByName => s.adv_same_name,
        Op::BySize => s.adv_same_size,
        Op::Is if matches!(field, Field::Ext | Field::Category) => s.adv_in,
        Op::Is => s.adv_matches,
    }
}
pub(crate) fn unit(value: Unit, s: &Strings) -> &'static str {
    match value {
        Unit::Minute => s.adv_minutes,
        Unit::Hour => s.adv_hours,
        Unit::Day => s.adv_days,
        Unit::Week => s.adv_weeks,
        Unit::Month => s.adv_months,
        Unit::Year => s.adv_years,
        Unit::Byte => "B",
        Unit::Kb => "KB",
        Unit::Mb => "MB",
        Unit::Gb => "GB",
        Unit::Tb => "TB",
    }
}

pub(crate) fn category(kind: Media, s: &Strings) -> &'static str {
    match kind {
        Media::Video => s.video,
        Media::Image => s.images,
        Media::Audio => s.audio,
        Media::Document => s.perm_folder_documents,
        Media::Archive => s.archives,
    }
}
pub(crate) fn categories(rule: &Rule, s: &Strings) -> String {
    rule.media
        .iter()
        .map(|&kind| category(kind, s))
        .collect::<Vec<_>>()
        .join(", ")
}
pub(crate) fn group(join: Join, negative: bool, s: &Strings) -> &'static str {
    match (join, negative) {
        (Join::All, false) => s.adv_all,
        (Join::Any, false) => s.adv_any,
        (Join::All, true) => s.adv_not_all,
        (Join::Any, true) => s.adv_none,
    }
}
pub(crate) fn flag(f: Field) -> bool {
    matches!(
        f,
        Field::Hidden | Field::Symlink | Field::Trashed | Field::Empty | Field::Dataless
    )
}
fn summary(node: &Node, s: &Strings) -> String {
    let Part::Test(r) = &node.part else {
        let Part::Group(join, items) = &node.part else {
            unreachable!()
        };
        let parts = items
            .iter()
            .take(2)
            .map(|item| summary(item, s))
            .collect::<Vec<_>>();
        let mut words = parts.join(if *join == Join::All { " + " } else { " | " });
        if items.len() > 2 {
            words.push_str(" …");
        }
        return format!("{} ({words})", group(*join, node.negative, s));
    };
    let op = match r.op {
        Op::Greater => ">",
        Op::Less => "<",
        Op::Min => "≥",
        Op::Max => "≤",
        Op::Equal => "=",
        Op::Between | Op::Is | Op::Contains => "",
        _ => operation(r.op, r.field, s),
    };
    let name = field(r.field, s);
    let val = if r.field.sized() || r.op == Op::Recent {
        format!("{} {}", r.value, unit(r.unit, s))
    } else {
        r.value.clone()
    };
    let value = if r.op == Op::Between {
        let tail = if r.field.sized() {
            unit(r.end_unit, s)
        } else {
            ""
        };
        if tail.is_empty() {
            format!("{val} – {}", r.end)
        } else {
            format!("{val} – {} {tail}", r.end)
        }
    } else {
        val
    };
    let label = match r.field {
        Field::Category => categories(r, s),
        Field::Ext => extensions(&r.value).join(", "),
        Field::Item | Field::Duplicate => op.to_owned(),
        f if flag(f) => name.to_owned(),
        _ => [name, op, &value]
            .into_iter()
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    };
    if node.negative {
        format!("{} · {label}", s.adv_not)
    } else {
        label
    }
}

pub(crate) struct Chips {
    pub expression: String,
    language: &'static str,
    pub count: usize,
    pub items: Vec<(u64, String)>,
    pub title: String,
}

// History, the toolbar and extension statistics can all re-paint the same
// expression on every frame. Only retain small display strings, never queries.
pub(crate) fn chips(state: &SearchState, s: &Strings) -> Arc<Chips> {
    thread_local! {
        static LABELS: RefCell<VecDeque<Arc<Chips>>> = const { RefCell::new(VecDeque::new()) };
    }
    LABELS.with_borrow_mut(|entries| {
        let language = s.advanced_search;
        let expression = state.conditions();
        if let Some(cached) = entries
            .iter()
            .find(|item| item.expression == expression && item.language == language)
        {
            return cached.clone();
        }
        let draft = Draft::filter(expression, &mut 1);
        let items: Vec<_> = draft
            .chips()
            .iter()
            .map(|n| {
                let mut label = summary(n, s);
                if let Some((offset, _)) = label.char_indices().nth(160) {
                    label.truncate(offset);
                    label.push('…');
                }
                (n.id, label)
            })
            .collect();
        let mut title = items
            .iter()
            .take(3)
            .map(|(_, l)| l.as_str())
            .collect::<Vec<_>>()
            .join(" · ");
        if items.len() > 3 {
            use std::fmt::Write;
            write!(title, " · +{}", items.len() - 3).expect("writing to a String");
        }
        if let Some((offset, _)) = title.char_indices().nth(88) {
            title.truncate(offset);
            title.push('…');
        }
        let value = Arc::new(Chips {
            expression: expression.to_owned(),
            language,
            count: draft.document.root.count(),
            title,
            items,
        });
        if expression.len() <= 8192 {
            if entries.len() == 32 {
                entries.pop_front();
            }
            entries.push_back(value.clone());
        }
        value
    })
}
