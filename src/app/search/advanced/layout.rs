use super::{Editor, Scope};
use crate::unified::advanced::{Node, Op, Part, Target};
use egui::Context;
use ui_kit::{
    components as c, text,
    theme::{self, Space, TextRole},
};

pub(super) const MIN_HEIGHT: f32 = 392.;
pub(super) const PADDING: f32 = Space::LG;

pub(super) fn field_height(ctx: &Context) -> f32 {
    (text::line_height(ctx, TextRole::Body, false).ceil() + 10.).max(theme::BUTTON)
}

pub(super) fn expression_height(ctx: &Context) -> f32 {
    (text::line_height(ctx, TextRole::Mono, false).ceil() + 2.) * 2.
}

pub(super) fn footer_height(ctx: &Context) -> f32 {
    let row = c::ButtonSpec::default().height(ctx);
    2. * row + expression_height(ctx) + 16. + 3. * Space::MD + 1.
}

pub(super) fn window_height(ctx: &Context, content: f32) -> f32 {
    let look = theme::look(ctx);
    let chrome = look.margin * 2. + look.bar_height() + look.gap;
    chrome + 2. * (PADDING + 1.) + content + Space::SM + footer_height(ctx)
}

struct Metrics {
    field: f32,
    input: f32,
    small: f32,
    token: f32,
}

impl Metrics {
    fn new(ctx: &Context) -> Self {
        let field = field_height(ctx);
        let small = c::ButtonSpec {
            size: c::Size::Sm,
            ..Default::default()
        }
        .height(ctx);
        let token = c::badge_strip_height(ctx);
        Self {
            field,
            input: (text::line_height(ctx, TextRole::Body, false).ceil() + 8.).max(theme::BUTTON),
            small,
            token,
        }
    }

    fn group(&self, node: &Node, nested: bool) -> f32 {
        let mut height = self.field + Space::MD + self.small;
        if nested {
            height += 2. * (Space::MD + 1.);
        }
        for item in node.children() {
            height += Space::MD;
            height += match &item.part {
                Part::Group(..) => self.group(item, true),
                Part::Test(r) if r.op == Op::Between && r.field.date() => {
                    2. * self.input + Space::XS
                }
                Part::Test(_) => self.field,
            };
        }
        height
    }
}

impl Editor {
    pub(super) fn has_base(&self) -> bool {
        let state = &self.draft.state;
        (self.draft.target != Target::Linked && state.filter.is_some())
            || state.extension.is_some()
            || (matches!(self.draft.target, Target::Conditions | Target::Linked)
                && !state.text.is_empty())
    }

    // AppKit needs a size before the first frame. For wrapped and user-resized
    // content the scroll area's measured height takes over after layout.
    fn initial_height(&self, ctx: &Context) -> f32 {
        let m = Metrics::new(ctx);
        let mut height =
            2. * theme::FOCUS_RING_BLEED + m.small.max(theme::BUTTON) + Space::MD + 1. + Space::MD;
        if !self.is_filter() {
            height += m.field + Space::MD;
            if matches!(self.draft.state.scope, Scope::Folder(..)) {
                height += 22. + Space::MD;
            }
            if self.has_base() {
                height += m.token + Space::MD;
            }
        }
        height += m.group(&self.draft.document.root, false);
        window_height(ctx, height)
    }

    pub(super) fn target_height(&self, ctx: &Context) -> f32 {
        let natural = if self.natural > 0. {
            self.natural
        } else {
            self.initial_height(ctx)
        };
        let ceiling = ctx.input(|i| {
            i.viewport()
                .monitor_size
                .map_or(780., |size| (size.y - 96.).min(900.))
        });
        natural.ceil().clamp(MIN_HEIGHT, ceiling.max(MIN_HEIGHT))
    }
}
