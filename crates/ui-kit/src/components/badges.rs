//! A compact, keyed strip of removable values. Logical order always follows
//! the current model, even while earlier controls are sliding out.
use super::{
    BADGE_CLOSE_HIT, BADGE_TRAILING, Icon, animated_section, badge_button, badge_size, icon_button,
    tooltip,
};
use crate::{
    motion::{Presence, ScalarTrack, Spring},
    tokens::{self, Space, Tone},
};
use egui::{Align, Context, Id, Layout, Rect, Response, Ui, UiBuilder, Vec2, pos2, vec2};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum BadgeItem<'a> {
    Caption(&'a str),
    Removable(&'a str),
    More(&'a str),
    Clear(&'a str),
}

impl<'a> BadgeItem<'a> {
    fn label(self) -> &'a str {
        match self {
            Self::Caption(s) | Self::Removable(s) | Self::More(s) | Self::Clear(s) => s,
        }
    }
    fn size(self, ctx: &Context) -> Vec2 {
        match self {
            Self::Caption(s) => {
                let size = crate::text::measure_line(ctx, s, tokens::TextRole::Caption, false);
                vec2(size.width_pt.ceil(), size.height_pt.ceil())
            }
            Self::Removable(s) => badge_size(ctx, s) + vec2(BADGE_TRAILING, 0.),
            Self::More(s) => badge_size(ctx, s),
            Self::Clear(_) => Vec2::splat(tokens::BUTTON),
        }
    }
}

#[derive(Clone)]
struct Slot {
    key: Id,
    index: Option<usize>,
    label: String,
    kind: Kind,
    width: f32,
    abbreviated: bool,
}

impl Slot {
    fn forget(&self, ctx: &Context) {
        ScalarTrack::forget(ctx, self.key.with("width"));
        Presence::forget(ctx, self.key.with("presence"));
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Caption,
    Tag,
    More,
    Clear,
}

#[derive(Clone, Default)]
struct Strip {
    bounds: Vec2,
    contents: Option<Id>,
    slots: Vec<Slot>,
}

impl Strip {
    fn sync(&mut self, ctx: &Context, id: Id, items: &[BadgeItem<'_>], width: f32) -> bool {
        let height = badge_strip_height(ctx);
        let size = vec2(width, height);
        let stable = self.bounds == size;
        self.bounds = size;
        let fingerprint = Id::new((
            items,
            tokens::look(ctx).text_size.to_bits(),
            tokens::look(ctx).system_font,
            ctx.pixels_per_point().to_bits(),
        ));
        if stable && self.contents == Some(fingerprint) {
            return true;
        }
        self.contents = Some(fingerprint);
        let mut slots = Vec::with_capacity(items.len());
        let mut budget = width - Space::XS * items.len().saturating_sub(1) as f32;
        let mut tags = Vec::new();
        for (i, item) in items.iter().enumerate() {
            // Parser ids are reassigned on deletion. Identify a visible
            // value by its label and occurrence without losing duplicates.
            let number = items[..i].iter().filter(|v| *v == item).count();
            let width = item.size(ctx).x;
            let kind = match item {
                BadgeItem::Caption(_) => Kind::Caption,
                BadgeItem::Removable(_) => {
                    tags.push(i);
                    Kind::Tag
                }
                BadgeItem::More(_) => Kind::More,
                BadgeItem::Clear(_) => Kind::Clear,
            };
            if !matches!(kind, Kind::Tag) {
                budget -= width;
            }
            slots.push(Slot {
                key: id.with((item, number)),
                index: Some(i),
                label: item.label().to_owned(),
                kind,
                width,
                abbreviated: false,
            });
        }
        // Share space left by short labels with longer siblings. The count
        // and clear control must remain reachable even with very long paths.
        tags.sort_unstable_by(|&i, &j| slots[i].width.total_cmp(&slots[j].width));
        for (i, &index) in tags.iter().enumerate() {
            let share = budget.max(0.) / (tags.len() - i) as f32;
            let tag = &mut slots[index];
            tag.abbreviated = tag.width > share;
            tag.width = tag.width.min(share);
            budget -= tag.width;
        }
        let continuing = stable && self.slots.iter().any(|s| s.index.is_some());
        if stable {
            super::slots::keep_exits(
                &mut slots,
                std::mem::take(&mut self.slots),
                |s| s.key,
                |s| s.index = None,
            );
        } else {
            for old in self.slots.drain(..) {
                old.forget(ctx);
            }
        }
        self.slots = slots;
        continuing
    }
}

#[must_use]
pub fn badge_strip_height(ctx: &Context) -> f32 {
    badge_size(ctx, "0").y.max(tokens::BUTTON)
}

fn control(ui: &mut Ui, slot: &Slot) -> Response {
    match slot.kind {
        Kind::Caption => super::small(ui, &slot.label),
        Kind::Clear => icon_button(ui, Icon::Close, &slot.label, false),
        Kind::More => badge_button(ui, &slot.label, None, Tone::Neutral),
        Kind::Tag => {
            let button = badge_button(ui, &slot.label, Some(Icon::Close), Tone::Info);
            if slot.abbreviated {
                tooltip(button, &slot.label)
            } else {
                button
            }
        }
    }
}

/// The callback receives the live item index, response and whether its
/// trailing close glyph was clicked. Departing items never dispatch events.
pub fn badge_strip(
    ui: &mut Ui,
    salt: impl std::hash::Hash,
    items: &[BadgeItem<'_>],
    animate: bool,
    mut interact: impl FnMut(&Ui, usize, &Response, bool),
) {
    let ctx = ui.ctx().clone();
    let id = ui.make_persistent_id(salt);
    let mut state = ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Strip>(id)));
    let visible = !items.is_empty();
    if !visible && state.slots.is_empty() {
        return;
    }
    let width = ui.available_width().max(0.);
    let continuous =
        animate && (state.slots.is_empty() || state.bounds.x.to_bits() == width.to_bits());
    let mut individual = continuous;
    if visible {
        individual &= state.sync(&ctx, id, items, width);
    }
    let alive = animated_section(ui, id, visible, continuous, |ui| {
        render(ui, &mut state, visible, individual, &mut interact);
    });
    if alive {
        ctx.data_mut(|d| d.insert_temp(id, state));
    } else {
        for slot in state.slots {
            slot.forget(&ctx);
        }
        ctx.data_mut(|d| d.remove::<Strip>(id));
    }
}

fn render(
    ui: &mut Ui,
    state: &mut Strip,
    visible: bool,
    individual: bool,
    interact: &mut impl FnMut(&Ui, usize, &Response, bool),
) {
    let ctx = ui.ctx().clone();
    let width = ui.available_width();
    let look = tokens::look(&ctx);
    let height = state.bounds.y;
    let (row, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    let mut left = row.left();
    state.slots.retain(|s| {
        let frame = Presence::section(&ctx, s.key.with("presence"), s.index.is_some(), individual);
        if !frame.alive {
            s.forget(&ctx);
            return false;
        }
        let (w, _) = ScalarTrack::spring_tracked_if(
            &ctx,
            s.key.with("width"),
            s.width,
            s.width,
            Spring::ListSelection,
            individual && look.motion.pages.reveals,
        );
        let occupied = w * frame.progress;
        let start = left;
        left += (w + Space::XS) * frame.progress;
        if occupied < 0.5 || start >= row.right() {
            return true;
        }
        let center = pos2(start + occupied * 0.5, row.center().y);
        let bounds = Rect::from_center_size(center, vec2(w, height));
        let mut cell = ui.new_child(
            UiBuilder::new()
                .id_salt(s.key)
                .max_rect(bounds)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let moving = frame.progress < 0.999;
        if !visible || s.index.is_none() || moving {
            crate::layers::freeze(&mut cell);
        }
        let slot = Rect::from_center_size(
            center,
            vec2(occupied, height + 2. * tokens::FOCUS_RING_BLEED),
        );
        let res = super::slots::tag(&mut cell, slot, frame, |ui| control(ui, s));
        if cell.is_enabled()
            && !matches!(s.kind, Kind::Caption)
            && let Some(index) = s.index
        {
            let close = matches!(s.kind, Kind::Tag)
                && res.clicked()
                && res
                    .interact_pointer_pos()
                    .is_some_and(|pos| pos.x > res.rect.right() - BADGE_CLOSE_HIT);
            interact(&cell, index, &res, close);
        }
        true
    });
}

#[cfg(test)]
mod tests;
