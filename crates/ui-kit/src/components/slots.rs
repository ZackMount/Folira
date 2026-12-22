//! Keyed controls keep their old slot until it has collapsed. A key restored
//! mid-exit takes its old spring back, even if neighbouring keys also changed.
use crate::{layers::PaintRange, motion::PresenceFrame};
use egui::{Id, Rect, Ui, vec2};
use rustc_hash::FxHashSet;

/// The input is in model order. Merge disappearing items at their previous
/// display indices without sorting keys or repeatedly shifting siblings.
pub(super) fn keep_exits<T>(
    items: &mut Vec<T>,
    previous: Vec<T>,
    key: impl Fn(&T) -> Id,
    deactivate: impl Fn(&mut T),
) {
    if previous.is_empty() || previous.iter().map(&key).eq(items.iter().map(&key)) {
        return;
    }
    let active: FxHashSet<_> = items.iter().map(&key).collect();
    let mut incoming = std::mem::take(items).into_iter();
    items.reserve(previous.len().max(incoming.len()));
    for (index, mut item) in previous.into_iter().enumerate() {
        if !active.contains(&key(&item)) {
            items.extend(incoming.by_ref().take(index - items.len()));
            deactivate(&mut item);
            items.push(item);
        }
    }
    items.extend(incoming);
}

/// Width and wrapping belong to the parent so a field can reserve its caret.
pub(super) fn tag<R>(
    ui: &mut Ui,
    slot: Rect,
    frame: PresenceFrame,
    draw: impl FnOnce(&mut Ui) -> R,
) -> R {
    let range = (frame.progress < 0.999).then(|| PaintRange::begin(ui));
    let result = draw(ui);
    if let Some(range) = range {
        range.present(
            ui.ctx(),
            slot.intersect(ui.clip_rect()),
            frame,
            slot.center(),
            vec2(0., -frame.slide_y),
        );
    }
    result
}

#[test]
fn reordering_revival_and_multiple_removals_preserve_the_live_order() {
    let mut old = Vec::new();
    let mut step = |keys: &[u8]| {
        let mut live: Vec<_> = keys.iter().map(|&k| (k, true)).collect();
        keep_exits(
            &mut live,
            std::mem::take(&mut old),
            |item| Id::new(item.0),
            |item| item.1 = false,
        );
        assert_eq!(
            live.iter()
                .filter_map(|&(k, on)| on.then_some(k))
                .collect::<Vec<_>>(),
            keys
        );
        assert_eq!(
            live.iter().map(|s| s.0).collect::<FxHashSet<_>>().len(),
            live.len()
        );
        old = live;
        old.clone()
    };
    step(&[1, 2, 3, 4]);
    assert_eq!(
        step(&[2, 4]),
        [(1, false), (2, true), (3, false), (4, true)]
    );
    assert_eq!(
        step(&[4, 1, 2]),
        [(4, true), (1, true), (3, false), (2, true)]
    );
    assert_eq!(step(&[]).len(), 4);
    assert_eq!(step(&[1, 2, 3, 4]).len(), 4);
}
