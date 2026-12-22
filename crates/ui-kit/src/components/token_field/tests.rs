use super::*;
use egui::{Event, Pos2, RawInput};

struct Harness {
    ctx: Context,
    width: f32,
    field: Id,
    values: Vec<String>,
    input: String,
    clock: f64,
    dt: f64,
    last: std::collections::HashMap<Id, Rect>,
}

impl Harness {
    fn new(w: f32, size: f32, reduced: bool) -> Self {
        let ctx = Context::default();
        let look = tokens::Look {
            text_size: size,
            reduce_motion: reduced,
            ..Default::default()
        };
        tokens::apply(&ctx, look, tokens::Palette::new(false, look.accent));
        Self {
            ctx,
            width: w,
            field: Id::NULL,
            values: ["mp4", "mov", "mkv"].map(str::to_owned).into(),
            input: String::new(),
            clock: 0.,
            dt: 1. / 120.,
            last: std::collections::HashMap::new(),
        }
    }
    fn pass(&mut self, events: Vec<Event>) -> Option<usize> {
        let Harness {
            width,
            field,
            ctx,
            values,
            input,
            clock,
            dt,
            last,
        } = self;
        *clock += *dt;
        let mut action = None;
        drop(ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(*width + 16., 350.))),
                events,
                time: Some(*clock),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(*width);
                    let id = Id::new("test-entry");
                    *field = ui.make_persistent_id(id.with("field"));
                    let (edit, remove) = token_input(ui, id, values, input, "Add value");
                    let border =
                        crate::components::text_input_frame_rect(ctx, edit.id).expect("text input");
                    assert!(
                        ui.clip_rect()
                            .contains_rect(border.expand(tokens::FOCUS_RING_BLEED))
                    );
                    assert!(
                        border.contains_rect(edit.rect.shrink(0.51)),
                        "{border:?} vs {:?}",
                        edit.rect
                    );
                    // read_response falls back to the previous pass outside Context::run.
                    // Capture positions while the new layout is still current.
                    last.clear();
                    let tokens = values.iter().map(|value| value_id(*field, value));
                    for id in tokens.chain([field.with("input"), field.with("more")]) {
                        if let Some(r) = ctx.read_response(id) {
                            last.insert(id, r.rect);
                        }
                    }
                    action = remove;
                });
            },
        ));
        action
    }
    fn rect(&self, key: &str) -> Rect {
        self.last[&value_id(self.field, key)]
    }
    fn input_rect(&self) -> Rect {
        self.last[&self.field.with("input")]
    }
    fn click(&mut self, pos: Pos2) -> Option<usize> {
        let b = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(self.pass(vec![Event::PointerMoved(pos), b(true)]), None);
        self.pass(vec![b(false)])
    }
}
fn tap(key: Key) -> Vec<Event> {
    [true, false]
        .into_iter()
        .map(|pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        })
        .collect()
}

#[test]
fn tag_centres_align_with_the_caret_and_remaining_width_is_editable() {
    for text_size in [11., 13., 18.] {
        for width in [165., 196., 280., 406., 684.] {
            let mut field = Harness::new(width, text_size, true);
            field.pass(vec![]);
            field.pass(vec![]);
            let edit = field.input_rect();
            let border =
                crate::components::text_input_frame_rect(&field.ctx, field.field.with("input"))
                    .unwrap();
            assert!(
                edit.width() >= 36. && (edit.center().y - border.center().y).abs() <= 0.51,
                "{width} {text_size} {edit:?}"
            );
            let tag = field.rect("mp4");
            assert!((tag.center().y - border.center().y).abs() <= 0.51);
            assert!(tag.right() < edit.left());
            assert_eq!(field.click(edit.center()), None);
            field.pass(vec![Event::Text("new".into())]);
            assert_eq!(field.input, "new");
        }
    }
}
#[test]
fn label_click_never_deletes_and_only_the_targeted_close_removes() {
    let mut w = Harness::new(280., 13., true);
    w.pass(vec![]);
    let first = w.rect("mp4");
    assert_eq!(w.click(first.left_center() + vec2(10., 0.)), None);
    assert_eq!(w.click(first.right_center() - vec2(9., 0.)), Some(0));
    assert_eq!(
        w.click(w.rect("mkv").right_center() - vec2(9., 0.)),
        Some(2)
    );
}

#[test]
fn backspace_selects_before_removing_and_never_deletes_pending_text_as_a_tag() {
    let mut w = Harness::new(280., 13., true);
    w.pass(vec![]);
    w.click(w.input_rect().center());
    w.pass(vec![Event::Text("x".into())]);
    assert_eq!(w.pass(tap(Key::Backspace)), None);
    assert_eq!(w.input, "");
    assert_eq!(w.pass(tap(Key::Backspace)), None);
    w.pass(vec![]);
    assert!(w.ctx.memory(|m| m.has_focus(value_id(w.field, "mkv"))));
    assert_eq!(w.pass(tap(Key::Backspace)), Some(2));
}

#[test]
fn long_values_and_single_letter_values_stay_reachable() {
    let mut w = Harness::new(190., 18., true);
    w.values = vec!["m".into(), "h".into(), "c".into()];
    w.pass(vec![]);
    assert!(w.rect("m").width() >= MIN_TOKEN);
    w.values = (0..40)
        .map(|i| format!("an-extremely-long-value-{i}"))
        .collect();
    w.pass(vec![]);
    w.pass(vec![]);
    let first = w.rect("an-extremely-long-value-0");
    let more = w.last[&w.field.with("more")];
    let input = w.input_rect();
    assert!(first.right() < input.left() && input.right() < more.left());
    assert_eq!(w.click(more.center()), None);
    w.pass(vec![]);
    assert!(Popup::is_any_open(&w.ctx));
    w.pass(tap(Key::ArrowDown));
    assert_eq!(w.pass(tap(Key::Enter)), Some(2));
}

#[test]
fn stable_values_slide_without_reversal_and_resize_is_immediate() {
    for rate in [60, 120, 160, 300] {
        for reduced in [true, false] {
            let mut w = Harness::new(280., 13., reduced);
            w.dt = 1. / f64::from(rate);
            w.pass(vec![]);
            let first = w.rect("mp4").left();
            let original = w.rect("mov").left();
            let mut x = original;
            let mut moving = 0;
            w.values.remove(0);
            for _ in 0..rate {
                w.pass(vec![]);
                let next = w.rect("mov").left();
                assert!(next <= x + 0.25 && next >= first - 0.25);
                if next > first + 0.5 && next < original - 0.5 {
                    moving += 1;
                }
                x = next;
            }
            assert!((x - first).abs() < 0.51);
            if reduced {
                assert_eq!(moving, 0);
            } else {
                assert!(moving > 3);
            }
            w.values.insert(0, "mp4".into());
            w.pass(vec![]);
            w.width = 360.;
            w.pass(vec![]);
            assert!((w.rect("mov").left() - original).abs() < 0.51);
        }
    }
}

#[test]
fn extension_names_cannot_capture_input_or_overflow_controls() {
    let mut w = Harness::new(277., 13., true);
    w.values = ["input", "more", "focus", "query", "mov", "mkv"]
        .map(str::to_owned)
        .into();
    w.pass(vec![]);
    let editor = w.input_rect();
    let more = w.last[&w.field.with("more")];
    assert!(w.rect("input").right() < w.rect("more").left());
    assert!(w.rect("more").right() < editor.left() && editor.right() < more.left());
    assert_eq!(w.click(editor.center()), None);
    w.pass(vec![Event::Text("file".into())]);
    assert_eq!(w.input, "file");
    assert_eq!(w.click(more.center()), None);
    w.pass(vec![]);
    assert!(Popup::is_any_open(&w.ctx));
}

#[test]
fn overflow_and_caret_do_not_paint_over_labels_during_paste_and_undo() {
    for width in [
        196., 214., 215., 216., 217., 218., 219., 220., 224., 230., 280., 323.,
    ] {
        let mut w = Harness::new(width, 13., false);
        w.pass(vec![]);
        let three = w.values.clone();
        let extended: Vec<_> = three
            .iter()
            .cloned()
            .chain(["webm", "avi", "gif", "m4v"].map(str::to_owned))
            .collect();
        for additions in [true, false, true, false] {
            w.values
                .clone_from(if additions { &extended } else { &three });
            for _ in 0..20 {
                w.pass(vec![]);
                let input = w.input_rect();
                let border =
                    crate::components::text_input_frame_rect(&w.ctx, w.field.with("input"))
                        .unwrap();
                assert!(input.width() >= 36., "{width} {additions} {input:?}");
                // read_response also returns the previous button just after overflow ends.
                if Plan::for_field(&w.ctx, border, &w.values).live.more_width > 0. {
                    let more = w.last[&w.field.with("more")];
                    assert!(
                        input.right() < more.left(),
                        "{width} {additions} input {input:?} more {more:?}"
                    );
                }
                for (id, rect) in &w.last {
                    if *id != w.field.with("input") && *id != w.field.with("more") {
                        assert!(
                            rect.right() <= input.left() + 0.5,
                            "{width} {rect:?} {input:?}"
                        );
                    }
                }
            }
        }
    }
}
