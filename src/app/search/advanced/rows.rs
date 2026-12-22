use super::{
    editor::{Edit, Editor},
    labels,
};
use crate::{
    i18n::Strings,
    unified::advanced::{Field, Issue, Join, Media, Node, Op, Part, Rule, Unit, extensions},
};
use egui::{Align, Id, Layout, Ui, vec2};
use std::collections::HashSet;
use ui_kit::{
    components::{self as c, Icon},
    theme::{self, Space, Tone},
};

struct Rows<'a> {
    s: &'a Strings,
    composing: Option<&'a Edit>,
    issue: Option<Issue>,
    collapsed: &'a HashSet<u64>,
    action: Option<Edit>,
    reveal: Option<u64>,
    animate: bool,
}

pub(super) fn show(ui: &mut Ui, s: &Strings, editor: &mut Editor, animate: bool) -> Option<Edit> {
    let mut rows = Rows {
        s,
        composing: editor.composing.as_ref(),
        issue: editor.preview.as_ref().err().copied(),
        collapsed: &editor.collapsed,
        action: None,
        reveal: editor.reveal.take(),
        animate,
    };
    let root = &editor.draft.document.root;
    c::animated_inline(ui, "source-replace", root.id, |ui| {
        rows.group(ui, root, 0);
    });
    editor.reveal = rows.reveal.filter(|id| *id != root.id);
    rows.action
}
fn small_button(ui: &mut Ui, icon: Icon, label: &str) -> bool {
    let button = c::button(
        ui,
        label,
        c::ButtonSpec {
            variant: c::Variant::Ghost,
            size: c::Size::Sm,
            icon: Some(icon),
            ..Default::default()
        },
    );
    c::field_focus(ui, &button);
    button.clicked()
}

impl Rows<'_> {
    fn group(&mut self, ui: &mut Ui, node: &Node, depth: u8) {
        let id = node.id;
        let Part::Group(join, items) = &node.part else {
            unreachable!()
        };
        let s = self.s;
        let collapse = depth > 0 && self.collapsed.contains(&id);
        self.group_heading(ui, node, *join, depth, collapse);
        let animate = self.animate;
        let mut children = |ui: &mut Ui| {
            c::animated_rows(
                ui,
                ("clauses", id),
                items.iter().map(|node| node.id),
                animate,
                |ui, index| {
                    let item = &items[index];
                    if let Part::Test(rule) = &item.part {
                        self.row(ui, item, rule);
                    } else {
                        let inset = if depth < 3 { Space::MD } else { 0. };
                        c::surface(ui, c::SurfaceKind::Inset, inset, |ui| {
                            ui.set_width(ui.available_width());
                            self.group(ui, item, depth + 1);
                        });
                    }
                    if self.reveal == Some(item.id) {
                        ui.scroll_to_rect(ui.min_rect(), Some(Align::Center));
                        if ui.is_enabled() {
                            self.reveal = None;
                        }
                    }
                },
            );
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = Space::XS;
                if small_button(ui, Icon::Plus, s.adv_add) {
                    self.action = Some(Edit::Add(id, Some(Field::Name)));
                }
                if usize::from(depth) < crate::unified::advanced::VISUAL_DEPTH
                    && small_button(ui, Icon::Stack, s.adv_group)
                {
                    self.action = Some(Edit::Add(id, None));
                }
            });
        };
        if depth == 0 {
            children(ui);
        } else {
            c::animated_section(ui, ("group", id), !collapse, animate, children);
        }
    }
    fn group_heading(&mut self, ui: &mut Ui, node: &Node, join: Join, depth: u8, collapse: bool) {
        let s = self.s;
        let id = node.id;
        let items = node.children();
        let choices = [
            (Join::All, false),
            (Join::Any, false),
            (Join::Any, true),
            (Join::All, true),
        ]
        .map(|pair| (pair, labels::group(pair.0, pair.1, s)));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = Space::SM;
            if depth > 0 {
                let label = if collapse {
                    s.adv_expand
                } else {
                    s.adv_collapse
                };
                let toggle = c::disclosure_button(ui, !collapse, label);
                c::field_focus(ui, &toggle);
                if toggle.clicked() {
                    self.action = Some(Edit::Collapse(id));
                }
            }
            let max = ui.available_width() - 100.;
            let width = choices
                .iter()
                .map(|(_, text)| {
                    ui_kit::text::measure_line(ui.ctx(), text, theme::TextRole::Body, false)
                        .width_pt
                        + 44.
                })
                .fold(135., f32::max)
                .min(max);
            if let Some((j, neg)) = c::choice_focused(
                ui,
                width,
                (join, node.negative),
                &choices,
                self.reveal == Some(id),
            ) {
                self.action = Some(Edit::Join(id, j, neg));
            }
            let count = node.count();
            c::animated_inline(ui, "count", count, |ui| {
                if !items.is_empty() {
                    c::badge(ui, count.to_string(), Tone::Neutral);
                }
            });
            if depth > 0 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.remove(ui, id);
                });
            }
        });
    }
    fn remove(&mut self, ui: &mut Ui, id: u64) {
        let res = c::icon_button(ui, Icon::Minus, self.s.delete_item, false);
        c::field_focus(ui, &res);
        if res.clicked() {
            self.action = Some(Edit::Remove(id));
        }
    }

    fn row(&mut self, ui: &mut Ui, node: &Node, original: &Rule) {
        let rendered = match self.composing {
            Some(Edit::Rule(id, draft, _)) if *id == node.id => draft,
            _ => original,
        };
        let mut r = rendered.clone();
        let mut negative = node.negative;
        let s = self.s;
        let id = node.id;
        let animate = self.animate;
        let invalid = self
            .issue
            .is_some_and(|issue| issue.id == id && issue.problem != super::Problem::Missing);
        let row = |ui: &mut Ui| {
            let gap = Space::SM;
            let available = ui.available_width();
            let text_size = theme::look(ui.ctx()).text_size;
            let room = available - theme::BUTTON - gap * 3.;
            let wrapped = room < 412. || (text_size > 15. && room < 529.);
            let field_w = if wrapped {
                (room + gap) * 0.52
            } else {
                (room * 0.29).clamp(118., 196.)
            };
            let op_w = if wrapped {
                room + gap - field_w
            } else {
                (room * if text_size > 15. { 0.28 } else { 0.25 }).clamp(112., 190.)
            };
            let remainder = room - field_w - op_w;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                let fields = Field::ALL.map(|f| (f, labels::field(f, s)));
                if let Some(field) =
                    c::choice_focused(ui, field_w, r.field, &fields, self.reveal == Some(id))
                    && r.field != field
                {
                    r = Rule::new(field);
                    negative = false;
                }
                let no_value = labels::flag(r.field) || r.op == Op::Unknown;
                let operator_width = if no_value && !wrapped {
                    op_w + remainder + gap
                } else {
                    op_w
                };
                operators(ui, s, &mut r, &mut negative, operator_width);
                if !wrapped && !no_value {
                    value_area(ui, s, &mut r, remainder, node.id, invalid);
                }
                self.remove(ui, id);
            });
            if wrapped && !labels::flag(r.field) && r.op != Op::Unknown {
                value_area(
                    ui,
                    s,
                    &mut r,
                    (available - theme::BUTTON - gap).max(80.),
                    node.id,
                    invalid,
                );
            }
        };
        c::animated_flow_height(ui, ui.make_persistent_id("rule-height"), animate, row);
        if ui.is_enabled() && self.action.is_none() && (*original != r || node.negative != negative)
        {
            self.action = Some(Edit::Rule(id, r, negative));
        }
    }
}
fn operators(ui: &mut Ui, s: &Strings, r: &mut Rule, negative: &mut bool, width: f32) {
    if labels::flag(r.field) {
        if let Some(changed) = c::choice(
            ui,
            width,
            *negative,
            &[(false, s.adv_yes), (true, s.adv_no)],
        ) {
            *negative = changed;
        }
        return;
    }
    let op_list = if matches!(r.field, Field::Item | Field::Duplicate) {
        &[Op::Is][..]
    } else {
        r.field.ops()
    };
    let current = if matches!(r.field, Field::Item | Field::Duplicate) {
        Op::Is
    } else {
        r.op
    };
    let choices: Vec<_> = [false, true]
        .into_iter()
        .flat_map(|neg| op_list.iter().map(move |&op| (op, neg)))
        .map(|(op, neg)| {
            let label = labels::operation(op, r.field, s);
            let text = match (neg, op) {
                (false, _) => label.to_string(),
                (true, Op::Contains) => s.adv_excludes.to_owned(),
                (true, Op::Is) if matches!(r.field, Field::Category | Field::Ext) => {
                    s.adv_not_in.to_owned()
                }
                (true, Op::Is) => s.adv_not.to_owned(),
                _ => format!("{} · {label}", s.adv_not),
            };
            ((op, neg), text)
        })
        .collect();
    let choices: Vec<_> = choices
        .iter()
        .map(|(k, label)| (*k, label.as_str()))
        .collect();
    if let Some((op, neg)) = c::choice(ui, width, (current, *negative), &choices) {
        if !matches!(r.field, Field::Item | Field::Duplicate) {
            r.change_op(op);
        }
        *negative = neg;
    }
}

fn value_area(ui: &mut Ui, s: &Strings, r: &mut Rule, width: f32, id: u64, invalid: bool) {
    let area = ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = Space::XS;
        c::animated_inline(ui, "value-type", (r.field, r.op), |ui| {
            ui.push_id((id, r.field), |ui| {
                input(ui, s, r, id, invalid.then_some(Tone::Danger));
            });
        });
    });
    if matches!(r.field, Field::Ext | Field::Category) || (r.field.date() && r.op != Op::Recent) {
        c::field_issue(ui, &area.response, invalid);
    }
    if area.response.has_focus() {
        area.response.scroll_to_me(None);
    }
}
fn input(ui: &mut Ui, s: &Strings, r: &mut Rule, id: u64, border_tone: Option<Tone>) {
    match r.field {
        Field::Item | Field::Duplicate => {
            let choices: Vec<_> = r
                .field
                .ops()
                .iter()
                .map(|&op| (op, labels::operation(op, r.field, s)))
                .collect();
            if let Some(next) = c::choice(ui, ui.available_width(), r.op, &choices) {
                r.op = next;
            }
        }
        Field::Category => {
            let label = if r.media.is_empty() {
                s.adv_pick_media.to_owned()
            } else {
                labels::categories(r, s)
            };
            let button = c::field_button(ui, ui.available_width(), None, &label);
            let options = Media::ALL.map(|category| {
                (
                    category,
                    labels::category(category, s),
                    Some(r.media.contains(&category)),
                )
            });
            if let Some(kind) = c::choice_popup(ui, &button, &options, true) {
                if let Some(index) = r.media.iter().position(|&m| m == kind) {
                    r.media.remove(index);
                } else {
                    r.media.push(kind);
                }
            }
        }
        Field::Ext => extension_input(ui, s, id, &mut r.value),
        Field::Size | Field::Alloc | Field::Depth | Field::Created | Field::Modified => {
            numeric(ui, s, r, id, border_tone);
        }
        _ => {
            let hint = match r.field {
                Field::Regex => r"^IMG_\d+",
                Field::Raw => "ext:pdf | ext:md",
                Field::Path | Field::Parent => "Downloads",
                _ if r.op == Op::Glob => "*.pdf",
                _ => labels::field(r.field, s),
            };
            c::text_input(
                ui,
                &mut r.value,
                c::TextInputSpec {
                    placeholder: hint,
                    border_tone,
                    monospace: matches!(r.field, Field::Regex | Field::Raw),
                    clearable: true,
                    ..c::TextInputSpec::new(("value", id))
                },
            );
        }
    }
}
fn numeric(ui: &mut Ui, s: &Strings, r: &mut Rule, id: u64, border_tone: Option<Tone>) {
    let date = r.field.date() && r.op != Op::Recent;
    let both = r.op == Op::Between;
    let width = ui.available_width();
    let split = both
        && width
            >= if date {
                332.
            } else if r.field == Field::Depth {
                148.
            } else {
                254.
            };
    let part = if split {
        (width - Space::XS * 2. - 14.) * 0.5
    } else {
        width
    };
    let op = r.op;
    let field = r.field;
    let raw = |ui: &mut Ui, end: bool, value: &mut String, unit: &mut Unit| {
        let key = Id::new((id, end));
        ui.allocate_ui_with_layout(vec2(part, 0.), Layout::top_down(Align::Min), |ui| {
            ui.set_width(part);
            if date {
                c::date_input(
                    ui,
                    key,
                    value,
                    chrono::Local::now().date_naive(),
                    s.adv_weekdays,
                    s.adv_today,
                    s.adv_pick_date,
                );
            } else if field == Field::Depth {
                c::text_input(
                    ui,
                    value,
                    c::TextInputSpec {
                        placeholder: "1",
                        border_tone,
                        ..c::TextInputSpec::new(key)
                    },
                );
            } else {
                let units: &[Unit] = if op == Op::Recent {
                    &Unit::TIMES
                } else {
                    &Unit::SIZES
                };
                let unit_w = if op == Op::Recent {
                    (part * 0.49).clamp(74., 145.)
                } else {
                    68.
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = Space::XS;
                    c::text_input(
                        ui,
                        value,
                        c::TextInputSpec {
                            width: (part - unit_w - Space::XS).max(38.),
                            placeholder: "0",
                            border_tone,
                            ..c::TextInputSpec::new(key)
                        },
                    );
                    let options: Vec<_> = units.iter().map(|&u| (u, labels::unit(u, s))).collect();
                    if let Some(next) = c::choice(ui, unit_w, *unit, &options) {
                        *unit = next;
                    }
                });
            }
        });
    };
    if split {
        // A centered horizontal layout progressively offsets zero-height
        // subforms as their real heights become known.
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = Space::XS;
            raw(ui, false, &mut r.value, &mut r.unit);
            let h = super::layout::field_height(ui.ctx());
            ui.allocate_ui_with_layout(
                vec2(14., h),
                Layout::centered_and_justified(egui::Direction::LeftToRight),
                |ui| {
                    c::muted(ui, "–");
                },
            );
            raw(ui, true, &mut r.end, &mut r.end_unit);
        });
    } else {
        raw(ui, false, &mut r.value, &mut r.unit);
        if both {
            raw(ui, true, &mut r.end, &mut r.end_unit);
        }
    }
}
fn extension_input(ui: &mut Ui, s: &Strings, id: u64, value: &mut String) {
    let (existing, pending) = value.rsplit_once(';').unwrap_or(("", value.as_str()));
    let mut tokens = extensions(existing);
    let mut input = pending.to_owned();
    let (res, remove) = c::token_input(
        ui,
        Id::new(("ext", id)),
        &tokens,
        &mut input,
        if tokens.is_empty() {
            "mp4, mov, mkv"
        } else {
            s.adv_more_ext
        },
    );
    if let Some(i) = remove {
        tokens.remove(i);
    }
    let commit = res.lost_focus()
        || input.contains([',', ';', '，', '；', '\n', '\r'])
        || (res.changed()
            && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)))));
    if res.changed() || remove.is_some() || (commit && !input.is_empty()) {
        let mut raw = tokens.join(";");
        if !raw.is_empty() {
            raw.push(';');
        }
        raw.push_str(&input);
        if commit {
            raw = extensions(&raw).join(";");
            if !raw.is_empty() {
                raw.push(';');
            }
        }
        *value = raw;
    }
}
