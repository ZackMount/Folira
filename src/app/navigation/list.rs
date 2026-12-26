use crate::app::{Command, Context, Panel};
use egui::{Event, Id, Key};

const ACCEL_KEY: &str = "folira-list-key-accel";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AccelDir {
    Up,
    Down,
    Left,
    Right,
}

impl AccelDir {
    fn key(self) -> Key {
        match self {
            Self::Up => Key::ArrowUp,
            Self::Down => Key::ArrowDown,
            Self::Left => Key::ArrowLeft,
            Self::Right => Key::ArrowRight,
        }
    }
}

type ListAccel = KeyHold<(Panel, AccelDir, bool)>;

/// Counts keyboard repeat events independently of the display refresh rate.
/// A different panel, key, or modifier starts a fresh hold.
#[derive(Clone, Copy, Debug)]
pub(crate) struct KeyHold<K> {
    pub key: K,
    start: Option<f64>,
    last: f64,
    repeats: u32,
}

impl<K: Copy + PartialEq> KeyHold<K> {
    pub fn active(&self, now: f64) -> bool {
        (0.0..=1.2).contains(&(now - self.last))
    }

    pub fn advance(state: &mut Option<Self>, key: K, repeat: bool, now: f64) -> (f64, u32) {
        let mut next = state
            .filter(|s| repeat && s.key == key && s.active(now))
            .unwrap_or(Self {
                key,
                start: None,
                last: now,
                repeats: 0,
            });
        next.last = now;
        if repeat {
            next.start.get_or_insert(now);
            next.repeats = next.repeats.saturating_add(1);
        }
        *state = Some(next);
        (next.start.map_or(0., |start| now - start), next.repeats)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct VerticalMove {
    pub shift: bool,
    pub repeat: bool,
    pub events: u32,
    pub ramp_secs: f64,
    pub repeats: u32,
}

impl VerticalMove {
    #[must_use]
    pub(super) fn step(self, page: usize, len: usize) -> usize {
        let per_event = accel_step(self.ramp_secs, self.repeats, self.shift, page, len);
        per_event.saturating_mul(self.events.max(1) as usize).max(1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ListNav {
    Up(VerticalMove),
    Down(VerticalMove),
    PageUp(bool),
    PageDown(bool),
    Home(bool),
    End(bool),
    Horiz(f32),
    Escape,
}

impl ListNav {
    pub(super) fn after_removal(self, row: usize, len: usize) -> Option<usize> {
        let row = row.min(len);
        match self {
            Self::Up(_) | Self::PageUp(_) => Some(row),
            Self::Down(_) | Self::PageDown(_) => row.checked_sub(1),
            _ => None,
        }
    }

    /// Continue in the requested direction if an identity expired before input delivery.
    pub(super) fn live_target(
        self,
        current: Option<usize>,
        page: usize,
        len: usize,
        valid: impl Fn(usize) -> bool,
    ) -> Option<(usize, bool, bool)> {
        let (row, shift, fast) = self.target(current, page, len, 0)?;
        let backwards = matches!(self, Self::End(_))
            || current.is_some() && matches!(self, Self::Up(_) | Self::PageUp(_));
        let live = if backwards {
            (0..=row).rev().find(|&i| valid(i))
        } else {
            (row..len).find(|&i| valid(i))
        }?;
        Some((live, shift, fast))
    }

    /// Return destination, range selection, and whether to defer slow previews.
    /// With no cursor, Up starts at the newest event or the first file.
    pub(super) fn target(
        self,
        current: Option<usize>,
        page: usize,
        len: usize,
        first_up: usize,
    ) -> Option<(usize, bool, bool)> {
        let last = len.checked_sub(1)?;
        let up = |step: usize, start| current.map_or(start, |i| i.saturating_sub(step));
        let down = |step: usize| current.map_or(0, |i| i.saturating_add(step).min(last));
        Some(match self {
            Self::Up(mv) | Self::Down(mv) => {
                let step = mv.step(page, len);
                let target = if matches!(self, Self::Up(_)) {
                    up(step, first_up)
                } else {
                    down(step)
                };
                (target, mv.shift, mv.repeat && step > 1)
            }
            Self::PageUp(shift) => (up(page, 0), shift, false),
            Self::PageDown(shift) => (down(page), shift, false),
            Self::Home(shift) => (0, shift, false),
            Self::End(shift) => (last, shift, false),
            Self::Escape | Self::Horiz(_) => return None,
        })
    }
}

/// Progressive, smooth row-step acceleration for sustained `ArrowUp`/`ArrowDown` holds.
///
/// - Initial press (`repeats == 0`) and the first ~200 ms of repeat stay 1-by-1 for precision.
/// - Sustained holds ramp smoothly up to a viewport- and list-length-bounded cruise speed
///   so short lists never overshoot while multi-million-row lists fly smoothly.
#[must_use]
pub(crate) fn accel_step(
    ramp_secs: f64,
    repeats: u32,
    shift: bool,
    page: usize,
    len: usize,
) -> usize {
    if repeats == 0 || len <= 24 {
        return 1;
    }
    let effective = ramp_secs.max(f64::from(repeats) * 0.033);
    if repeats <= 3 && effective < 0.20 {
        return 1;
    }
    let t = (effective - 0.20).max(0.0);
    let raw = (1.0 + 3.0 * t + 5.0 * t * t + 1.4 * t * t * t).floor() as usize;
    let by_len = (len / 24).max(1);
    let by_view = if shift {
        page.max(8)
    } else {
        (page * 8).clamp(60, 200)
    };
    raw.clamp(1, by_len.min(by_view).max(1))
}

fn horiz_step(ramp_secs: f64, repeats: u32) -> f32 {
    if repeats == 0 {
        return 80.0;
    }
    let effective = ramp_secs.max(f64::from(repeats) * 0.033);
    let t = (effective - 0.20).max(0.0) as f32;
    (80.0 + 110.0 * t + 40.0 * t * t).min(260.0)
}

/// Clear active arrow-hold acceleration when the held key is released or focus changes.
/// Returns `true` when an active hold just ended (allowing deferred Quick Look sync).
pub(super) fn sync_list_accel_release(ctx: &Context, active_panel: Option<Panel>) -> bool {
    let id = Id::new(ACCEL_KEY);
    let Some(state) = ctx.data(|d| d.get_temp::<Option<ListAccel>>(id).flatten()) else {
        return false;
    };
    let (panel, dir, _) = state.key;
    let released = ctx.input(|i| {
        let key = dir.key();
        let saw_release = i.events.iter().any(|ev| {
            matches!(
                ev,
                Event::Key {
                    key: k,
                    pressed: false,
                    ..
                } if *k == key
            )
        });
        let still_down = i.key_down(key);
        saw_release || !still_down || !state.active(i.time)
    });
    if released || active_panel != Some(panel) {
        ctx.data_mut(|d| d.insert_temp::<Option<ListAccel>>(id, None));
        return true;
    }
    false
}

pub(super) fn clear_list_accel(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp::<Option<ListAccel>>(Id::new(ACCEL_KEY), None));
}

fn advance_accel(
    ctx: &Context,
    panel: Panel,
    dir: AccelDir,
    shift: bool,
    repeat: bool,
    now: f64,
) -> (f64, u32) {
    ctx.data_mut(|d| {
        KeyHold::advance(
            d.get_temp_mut_or::<Option<ListAccel>>(Id::new(ACCEL_KEY), None),
            (panel, dir, shift),
            repeat,
            now,
        )
    })
}

enum RawNav {
    Vertical {
        dir: AccelDir,
        shift: bool,
        repeat: bool,
        events: u32,
    },
    Horiz {
        dir: AccelDir,
        repeat: bool,
        events: u32,
    },
    Fixed(ListNav),
}

fn coalesce_raw(
    existing: &mut RawNav,
    key: Key,
    modifiers: egui::Modifiers,
    repeat: bool,
    allow_horiz: bool,
) -> bool {
    let plain = !modifiers.command && !modifiers.ctrl && !modifiers.alt;
    let shift = modifiers.shift;
    match existing {
        RawNav::Vertical {
            dir,
            shift: s,
            repeat: r,
            events,
        } if plain && *s == shift && key == dir.key() => {
            *r |= repeat;
            *events = events.saturating_add(1);
            true
        }
        RawNav::Horiz {
            dir,
            repeat: r,
            events,
        } if allow_horiz && plain && !shift && key == dir.key() => {
            *r |= repeat;
            *events = events.saturating_add(1);
            true
        }
        _ => false,
    }
}

fn classify_raw_key(
    key: Key,
    modifiers: egui::Modifiers,
    repeat: bool,
    allow_horiz: bool,
    jump_top: Option<crate::commands::Binding>,
    jump_bottom: Option<crate::commands::Binding>,
) -> Option<RawNav> {
    if let Some(b) = jump_top
        && let Some(extra_shift) = b.matches_with_extra_shift(key, modifiers)
    {
        return Some(RawNav::Fixed(ListNav::Home(extra_shift)));
    }
    if let Some(b) = jump_bottom
        && let Some(extra_shift) = b.matches_with_extra_shift(key, modifiers)
    {
        return Some(RawNav::Fixed(ListNav::End(extra_shift)));
    }
    let plain = !modifiers.command && !modifiers.ctrl && !modifiers.alt;
    let shift = modifiers.shift;
    match key {
        Key::ArrowUp if plain => Some(RawNav::Vertical {
            dir: AccelDir::Up,
            shift,
            repeat,
            events: 1,
        }),
        Key::ArrowDown if plain => Some(RawNav::Vertical {
            dir: AccelDir::Down,
            shift,
            repeat,
            events: 1,
        }),
        Key::PageUp if plain => Some(RawNav::Fixed(ListNav::PageUp(shift))),
        Key::PageDown if plain => Some(RawNav::Fixed(ListNav::PageDown(shift))),
        Key::Home if plain => Some(RawNav::Fixed(ListNav::Home(shift))),
        Key::End if plain => Some(RawNav::Fixed(ListNav::End(shift))),
        Key::ArrowLeft if allow_horiz && plain && !shift => Some(RawNav::Horiz {
            dir: AccelDir::Left,
            repeat,
            events: 1,
        }),
        Key::ArrowRight if allow_horiz && plain && !shift => Some(RawNav::Horiz {
            dir: AccelDir::Right,
            repeat,
            events: 1,
        }),
        Key::Escape if plain && !shift => Some(RawNav::Fixed(ListNav::Escape)),
        _ => None,
    }
}

pub(super) fn consume_list_key(
    ctx: &Context,
    table: &[crate::commands::Spec],
    panel: Panel,
    allow_horiz: bool,
    allow_jump_top: bool,
) -> Option<ListNav> {
    let jump_top = allow_jump_top
        .then(|| crate::commands::spec_for(table, Command::JumpTop).and_then(|s| s.binding))
        .flatten();
    let jump_bottom = crate::commands::spec_for(table, Command::JumpBottom).and_then(|s| s.binding);
    let now = ctx.input(|i| i.time);

    let raw = ctx.input_mut(|i| {
        let mut found: Option<RawNav> = None;
        i.events.retain(|ev| {
            let Event::Key {
                key,
                modifiers,
                pressed: true,
                repeat,
                ..
            } = ev
            else {
                return true;
            };
            if let Some(existing) = &mut found {
                return !coalesce_raw(existing, *key, *modifiers, *repeat, allow_horiz);
            }
            let nav = classify_raw_key(
                *key,
                *modifiers,
                *repeat,
                allow_horiz,
                jump_top,
                jump_bottom,
            );
            if nav.is_some() {
                found = nav;
                false
            } else {
                true
            }
        });
        found
    })?;

    match raw {
        RawNav::Vertical {
            dir,
            shift,
            repeat,
            events,
        } => {
            let mut last = (0.0, 0);
            for idx in 0..events {
                // Only the very first event in a non-repeat press starts fresh; extra coalesced
                // events in the same frame advance the repeat ramp cleanly.
                let is_rep = repeat || idx > 0;
                last = advance_accel(ctx, panel, dir, shift, is_rep, now);
            }
            let mv = VerticalMove {
                shift,
                repeat,
                events,
                ramp_secs: last.0,
                repeats: last.1,
            };
            Some(if dir == AccelDir::Up {
                ListNav::Up(mv)
            } else {
                ListNav::Down(mv)
            })
        }
        RawNav::Horiz {
            dir,
            repeat,
            events,
        } => {
            let mut last = (0.0, 0);
            for idx in 0..events {
                let is_rep = repeat || idx > 0;
                last = advance_accel(ctx, panel, dir, false, is_rep, now);
            }
            let mag = horiz_step(last.0, last.1) * events as f32;
            Some(ListNav::Horiz(if dir == AccelDir::Left {
                -mag
            } else {
                mag
            }))
        }
        RawNav::Fixed(nav) => {
            clear_list_accel(ctx);
            Some(nav)
        }
    }
}
