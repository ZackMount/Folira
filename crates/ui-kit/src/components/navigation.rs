use egui::{Context, Event, Id, Key, Modifiers, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavDir {
    Up,
    Down,
    Left,
    Right,
}

pub const ARROWS: [(Key, NavDir); 4] = [
    (Key::ArrowUp, NavDir::Up),
    (Key::ArrowDown, NavDir::Down),
    (Key::ArrowLeft, NavDir::Left),
    (Key::ArrowRight, NavDir::Right),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKind {
    Click,
    Segmented,
    Slider,
    TextInput(Id),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKey {
    Esc,
    Tab(bool),
    Adjust(i8),
    Arrow(NavDir),
    Activate,
}

// egui's shortcut matching intentionally accepts extra Shift/Alt. Focus
// traversal must distinguish Shift+Tab even if forward Tab is checked first.
fn consume_exact(
    input: &mut egui::InputState,
    keys: &[Key],
    mods: Modifiers,
    allow_repeat: bool,
) -> bool {
    let mut pressed = false;
    input.events.retain(|event| {
        if let Event::Key {
            key,
            pressed: true,
            repeat,
            modifiers,
            ..
        } = event
            && mods == *modifiers
            && keys.contains(key)
        {
            pressed |= allow_repeat || !repeat;
            false
        } else {
            true
        }
    });
    pressed
}

#[must_use]
pub fn take_tab(input: &mut egui::InputState, reverse: bool) -> bool {
    consume_exact(
        input,
        &[Key::Tab],
        if reverse {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        },
        true,
    )
}

/// A held activation key must not also confirm a just-opened prompt.
#[must_use]
pub fn take_activation(input: &mut egui::InputState, keys: &[Key]) -> bool {
    consume_exact(input, keys, Modifiers::NONE, false)
}

#[must_use]
pub fn control_key(ctx: &Context, kind: ControlKind) -> Option<ControlKey> {
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::Escape) {
            return Some(ControlKey::Esc);
        }
        if take_tab(i, true) {
            return Some(ControlKey::Tab(true));
        }
        if take_tab(i, false) {
            return Some(ControlKey::Tab(false));
        }
        if kind == ControlKind::Slider {
            for (mods, key, adj) in [
                (Modifiers::NONE, Key::Home, i8::MIN),
                (Modifiers::NONE, Key::End, i8::MAX),
                (Modifiers::SHIFT, Key::ArrowLeft, -5),
                (Modifiers::SHIFT, Key::ArrowRight, 5),
                (Modifiers::NONE, Key::ArrowLeft, -1),
                (Modifiers::NONE, Key::ArrowRight, 1),
            ] {
                if i.consume_key(mods, key) {
                    return Some(ControlKey::Adjust(adj));
                }
            }
        } else if kind == ControlKind::Segmented {
            if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                return Some(ControlKey::Adjust(-1));
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                return Some(ControlKey::Adjust(1));
            }
        }
        for (key, dir) in ARROWS {
            if i.consume_key(Modifiers::NONE, key) {
                return Some(ControlKey::Arrow(dir));
            }
        }
        take_activation(i, &[Key::Enter, Key::Space]).then_some(ControlKey::Activate)
    })
}

/// Linear toolbars allow both tabbing and horizontal arrow navigation.
#[must_use]
pub fn toolbar_key(ctx: &Context) -> Option<ControlKey> {
    match control_key(ctx, ControlKind::Click)? {
        ControlKey::Arrow(NavDir::Left) => Some(ControlKey::Tab(true)),
        ControlKey::Arrow(NavDir::Right) => Some(ControlKey::Tab(false)),
        key => Some(key),
    }
}

/// 2D spatial navigation over a panel's rendered control rects.
/// - `Left` / `Right` prefer neighbors sharing the same visual row, wrapping linearly across rows.
/// - `Up` / `Down` step to the nearest visual row above or below, choosing the closest horizontal match.
#[must_use]
pub fn pick_control_neighbor(rects: &[Rect], cur: usize, dir: NavDir) -> Option<usize> {
    let n = rects.len();
    if n <= 1 || cur >= n {
        return None;
    }
    let r = rects[cur];
    let c = r.center();
    match dir {
        NavDir::Right | NavDir::Left => {
            let right = dir == NavDir::Right;
            let sign = if right { 1. } else { -1. };
            let same_row = rects
                .iter()
                .enumerate()
                .filter(|&(i, cand)| {
                    i != cur
                        && overlap(r.top(), r.bottom(), cand.top(), cand.bottom()) > 2.0
                        && (cand.center().x - c.x) * sign > 1.0
                })
                .min_by(|(_, a), (_, b)| (a.center().x * sign).total_cmp(&(b.center().x * sign)))
                .map(|(i, _)| i);
            Some(same_row.unwrap_or(if right {
                (cur + 1) % n
            } else {
                (cur + n - 1) % n
            }))
        }
        NavDir::Down => pick_vertical_neighbor(rects, cur, true),
        NavDir::Up => pick_vertical_neighbor(rects, cur, false),
    }
}

fn pick_vertical_neighbor(rects: &[Rect], cur: usize, down: bool) -> Option<usize> {
    const ROW_BAND: f32 = 14.0;
    let r = rects[cur];
    let c = r.center();
    let candidates = rects.iter().enumerate().filter_map(|(i, &cand)| {
        if i == cur {
            return None;
        }
        let same_row = overlap(r.top(), r.bottom(), cand.top(), cand.bottom()) > 2.0;
        if same_row {
            return None;
        }
        let dy = if down {
            if cand.center().y <= c.y + 1.0 {
                return None;
            }
            (cand.top() - r.bottom()).max(0.0)
        } else {
            if cand.center().y >= c.y - 1.0 {
                return None;
            }
            (r.top() - cand.bottom()).max(0.0)
        };
        Some((i, cand, dy))
    });
    let min_dy = candidates
        .clone()
        .map(|(_, _, dy)| dy)
        .fold(f32::INFINITY, f32::min);
    if !min_dy.is_finite() {
        return None;
    }
    candidates
        .filter(|(_, _, dy)| *dy <= min_dy + ROW_BAND)
        .min_by(|(_, a, dy_a), (_, b, dy_b)| {
            let ov_a = if overlap(r.left(), r.right(), a.left(), a.right()) > 1.0 {
                0.0
            } else {
                1.0
            };
            let ov_b = if overlap(r.left(), r.right(), b.left(), b.right()) > 1.0 {
                0.0
            } else {
                1.0
            };
            let dx_a = (a.center().x - c.x).abs();
            let dx_b = (b.center().x - c.x).abs();
            (ov_a, dx_a, *dy_a)
                .partial_cmp(&(ov_b, dx_b, *dy_b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _, _)| i)
}

fn overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::RawInput;

    fn read(kind: ControlKind, key: Key, modifiers: Modifiers, repeat: bool) -> Option<ControlKey> {
        let ctx = Context::default();
        let mut observed = None;
        let input = RawInput {
            events: vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                modifiers,
                repeat,
            }],
            ..RawInput::default()
        };
        // egui computes repeat from the preceding pass's held keys.
        if repeat {
            drop(ctx.run(input.clone(), |_| {}));
        }
        drop(ctx.run(input, |ctx| {
            observed = control_key(ctx, kind);
            assert_eq!(control_key(ctx, kind), None);
        }));
        observed
    }

    #[test]
    fn repeat_navigates_but_does_not_confirm() {
        for key in [Key::Enter, Key::Space] {
            assert_eq!(read(ControlKind::Click, key, Modifiers::NONE, true), None);
            assert_eq!(
                read(ControlKind::Click, key, Modifiers::NONE, false),
                Some(ControlKey::Activate)
            );
        }
        for (key, dir) in ARROWS {
            assert_eq!(
                read(ControlKind::Click, key, Modifiers::NONE, true),
                Some(ControlKey::Arrow(dir))
            );
        }
        assert_eq!(
            read(ControlKind::Click, Key::Tab, Modifiers::SHIFT, false),
            Some(ControlKey::Tab(true))
        );
        assert_eq!(
            read(
                ControlKind::Segmented,
                Key::ArrowRight,
                Modifiers::NONE,
                false
            ),
            Some(ControlKey::Adjust(1))
        );
        assert_eq!(
            read(ControlKind::Slider, Key::ArrowLeft, Modifiers::SHIFT, true),
            Some(ControlKey::Adjust(-5))
        );
    }
}
