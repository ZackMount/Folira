//! Small variable-height collections. File tables use the virtual row host.
use super::{captures, flow::measured_section};
use crate::{
    layers::{BlurSpec, PaintSnapshot},
    tokens::look,
};
use egui::{Id, Ui, emath::TSTransform, vec2};
use std::hash::Hash;

#[derive(Clone)]
struct Row {
    key: Id,
    index: Option<usize>,
    last: Option<(PaintSnapshot, f32)>,
}

#[derive(Clone, Default)]
pub(super) struct Rows {
    width: Option<f32>,
    entries: Vec<Row>,
}

impl Rows {
    fn sync(&mut self, keys: impl Iterator<Item = Id> + Clone) {
        if self
            .entries
            .iter()
            .filter(|r| r.index.is_some())
            .map(|r| r.key)
            .eq(keys.clone())
        {
            return;
        }
        let old = std::mem::take(&mut self.entries);
        self.entries = keys
            .enumerate()
            .map(|(index, key)| Row {
                key,
                index: Some(index),
                last: None,
            })
            .collect();
        super::super::slots::keep_exits(
            &mut self.entries,
            old,
            |row| row.key,
            |row| row.index = None,
        );
    }
}

/// Each key must be stable and unique within the collection. Only current
/// rows invoke the callback. Old paint never retains a model or input handler.
/// Returns the number of layout slots, including rows finishing their exit.
pub fn animated_rows<K: Hash>(
    ui: &mut Ui,
    salt: impl Hash,
    keys: impl Iterator<Item = K> + Clone,
    animate: bool,
    mut draw: impl FnMut(&mut Ui, usize),
) -> usize {
    let ctx = ui.ctx().clone();
    let id = ui.make_persistent_id((ctx.viewport_id(), salt));
    let mut rows = captures::take::<Rows>(&ctx, id);
    let width = ui.available_width();
    let resize = rows
        .width
        .replace(width)
        .is_some_and(|w| (w - width).abs() > 0.5);
    let l = look(&ctx);
    let remember = !l.reduce_motion && l.motion.pages.reveals;
    rows.sync(keys.map(|key| id.with(key)));
    rows.entries.retain_mut(|row| {
        let live = row.index.is_some();
        let replay = !live
            && row
                .last
                .as_ref()
                .is_some_and(|(paint, _)| paint.compatible(&ctx));
        measured_section(
            ui,
            row.key,
            live,
            animate && !resize && (live || replay),
            row.last.as_ref().map(|(_, height)| *height),
            |ui| {
                let origin = ui.cursor().min;
                if let Some(i) = row.index {
                    let layer = ui.layer_id();
                    // Do not touch the paint list for rows below the scroll window.
                    let start = (remember && origin.y < ui.clip_rect().bottom())
                        .then(|| ctx.graphics_mut(|g| g.entry(layer).next_idx()));
                    draw(ui, i);
                    let rect = ui.min_rect();
                    row.last = start.filter(|_| ui.is_rect_visible(rect)).map(|start| {
                        let (_, paint) =
                            PaintSnapshot::capture(&ctx, layer, start, origin, ui.clip_rect());
                        (paint, rect.height())
                    });
                } else if let Some((paint, height)) = &row.last {
                    paint.replay(
                        ui,
                        BlurSpec::new(ui.clip_rect(), 0., 1.)
                            .with_transform(TSTransform::from_translation(origin - paint.origin)),
                    );
                    ui.allocate_space(vec2(width, *height));
                }
            },
        )
    });
    let count = rows.entries.len();
    if count == 0 {
        captures::clear::<Rows>(&ctx, id);
    } else {
        captures::save(&ctx, id, rows);
    }
    count
}
