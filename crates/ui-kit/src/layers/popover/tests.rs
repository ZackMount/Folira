use super::*;
use crate::tokens::{Look, Palette};
use egui::{Color32, Event, Key, Modifiers, Pos2, RawInput, RectAlign, Sense, Shape};

#[derive(Clone, Copy)]
enum Step {
    Open,
    Hide,
    Escape,
    Select,
    Unmount,
    Auto,
}

struct Frame {
    marker: Option<(Rect, Rect, u8)>,
    open: bool,
    painted: bool,
    clicked: bool,
}

impl Frame {
    fn alpha(&self) -> u8 {
        self.marker.map_or(0, |(_, _, a)| a)
    }
}

struct Scene {
    ctx: Context,
    width: f32,
    above: bool,
    name: &'static str,
}

impl Scene {
    fn new(above: bool, look: Look) -> Self {
        let ctx = Context::default();
        tokens::apply(&ctx, look, Palette::new(false, look.accent));
        Self {
            ctx,
            width: 510.,
            above,
            name: "trigger",
        }
    }
    fn step(&self, time: f64, step: Step) -> Frame {
        self.input(time, step, vec![])
    }
    fn input(&self, time: f64, step: Step, mut events: Vec<Event>) -> Frame {
        let mut painted = false;
        let mut clicked = false;
        if matches!(step, Step::Escape) {
            events.push(Event::Key {
                key: Key::Escape,
                physical_key: None,
                repeat: false,
                modifiers: Modifiers::NONE,
                pressed: true,
            });
        }
        let anchor = Rect::from_min_size(
            pos2(92., if self.above { 358. } else { 21. }),
            vec2(161., 25.),
        );
        let data = RawInput {
            time: Some(time),
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 420.))),
            ..Default::default()
        };
        let output = self.ctx.run(data, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let response = ui.interact(anchor, Id::new(self.name), Sense::click());
                let id = egui::Popup::default_response_id(&response);
                let under = ui.interact(
                    Rect::from_min_size(pos2(92., 83.), vec2(190., 88.)),
                    Id::new("under"),
                    Sense::click(),
                );
                clicked |= under.clicked();
                let mut body = |ui: &mut Ui| {
                    painted = true;
                    if matches!(step, Step::Select) {
                        ui.close();
                        return;
                    }
                    let (marker, _) = ui.allocate_exact_size(vec2(182., 146.), Sense::click());
                    ui.painter().rect_filled(marker, 0., Color32::GREEN);
                };
                match step {
                    Step::Open => egui::Popup::open_id(ctx, id),
                    Step::Unmount => return,
                    Step::Hide => egui::Popup::close_id(ctx, id),
                    Step::Auto => {
                        popover(ctx, id, anchor, 200., &mut body);
                        return;
                    }
                    Step::Select | Step::Escape => {}
                }
                let align = if self.above {
                    RectAlign::TOP_START
                } else {
                    RectAlign::BOTTOM_START
                };
                show_popup(
                    egui::Popup::menu(&response)
                        .align(align)
                        .align_alternatives(&[]),
                    &mut body,
                );
            });
        });
        let mut marker = None;
        for item in output.shapes {
            if let Shape::Rect(r) = item.shape
                && r.fill.r() == 0
                && r.fill.g() > 0
                && r.fill.b() == 0
            {
                assert!(marker.is_none(), "one menu frame per viewport");
                marker = Some((r.rect, item.clip_rect, r.fill.a()));
            }
        }
        Frame {
            marker,
            clicked,
            open: egui::Popup::is_any_open(&self.ctx),
            painted,
        }
    }
    fn ready(&self) -> Frame {
        self.step(1., Step::Open);
        self.step(1.02, Step::Open);
        let full = self.step(1.4, Step::Open);
        assert_eq!(full.alpha(), 255);
        assert!(full.painted && full.open);
        full
    }
}

#[test]
fn a_menu_unfolds_from_its_trigger_and_closes_as_inert_paint_in_both_directions() {
    for above in [false, true] {
        let s = Scene::new(above, Look::default());
        s.step(1., Step::Open);
        s.step(1.02, Step::Open);
        let mid = s.step(1.045, Step::Open);
        let full = s.step(1.4, Step::Open);
        assert!(mid.alpha() > 0 && mid.alpha() < 255);
        let (before, _, _) = full.marker.unwrap();
        let (opening, clip, _) = mid.marker.unwrap();
        assert!(opening.width() < before.width());
        assert!(opening.intersect(clip).height() < before.height());
        let exit = s.step(1.5, Step::Escape);
        assert!(!exit.open);
        let half = s.step(1.56, Step::Unmount);
        let (closing, mask, alpha) = half.marker.unwrap();
        assert!(!half.painted && !half.open && (95..160).contains(&alpha));
        assert!(closing.width() < before.width());
        if above {
            assert!(mask.top() > closing.top() && closing.bottom() > before.bottom());
        } else {
            assert!(mask.bottom() < closing.bottom() && closing.top() < before.top());
        }
        let gone = s.step(1.74, Step::Unmount);
        assert!(gone.marker.is_none());
        assert!(s.ctx.plugin::<Popups>().lock().0.is_empty());
    }
}

#[test]
fn missing_owner_and_early_return_on_selection_keep_the_painted_rows() {
    for event in [Step::Select, Step::Hide, Step::Unmount] {
        let s = Scene::new(false, Look::default());
        s.ready();
        let last = s.step(1.5, event);
        assert_eq!(last.alpha(), 255);
        let half = s.step(1.55, Step::Unmount);
        assert!(half.alpha() > 0 && half.alpha() < 255 && !half.painted);
        let event = |pressed| Event::PointerButton {
            pos: pos2(133., 117.),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        s.input(
            1.56,
            Step::Unmount,
            vec![Event::PointerMoved(pos2(133., 117.)), event(true)],
        );
        assert!(s.input(1.57, Step::Unmount, vec![event(false)]).clicked);
        assert!(s.step(1.8, Step::Unmount).marker.is_none());
    }
}

#[test]
fn rapid_reopen_reverses_without_two_copies_or_flash_and_resize_tracks_immediately() {
    let mut s = Scene::new(false, Look::default());
    s.ready();
    s.step(1.5, Step::Hide);
    let fading = s.step(1.545, Step::Unmount);
    let start = s.step(1.554, Step::Open);
    let rising = s.step(1.6, Step::Open);
    assert!(start.alpha() > 0 && start.alpha() <= fading.alpha() && rising.alpha() > start.alpha());
    s.width = 416.;
    assert_eq!(s.step(1.61, Step::Open).alpha(), 255);
    s.width = 425.;
    assert_eq!(s.step(1.62, Step::Open).alpha(), 255);
    s.step(1.7, Step::Hide);
    s.width = 405.;
    assert!(s.step(1.72, Step::Unmount).marker.is_none());
}

#[test]
fn reduced_motion_and_disabled_overlays_never_replay_a_departure() {
    for reduced in [false, true] {
        let mut look = Look {
            reduce_motion: reduced,
            ..Default::default()
        };
        look.motion.overlays.overlays = reduced;
        let s = Scene::new(false, look);
        s.step(1., Step::Open);
        assert_eq!(s.step(1.01, Step::Open).alpha(), 255);
        assert_eq!(s.step(1.02, Step::Hide).alpha(), 0);
        assert_eq!(s.step(1.04, Step::Unmount).alpha(), 0);
    }
}

#[test]
fn search_suggestions_reverse_and_cannot_obscure_the_next_popup() {
    let mut s = Scene::new(true, Look::default());
    s.step(1., Step::Auto);
    s.step(1.02, Step::Auto);
    let menu = s.step(1.4, Step::Auto);
    assert!(menu.marker.unwrap().0.bottom() < 358.);
    s.step(1.44, Step::Unmount);
    let closing = s.step(1.5, Step::Unmount);
    assert!(closing.alpha() > 0 && closing.alpha() < 255 && !closing.painted);
    s.above = false;
    s.name = "new";
    s.step(1.53, Step::Open);
    s.step(1.54, Step::Open);
    let new = s.step(1.595, Step::Open);
    assert!(new.marker.unwrap().0.top() < 96.);
    assert_eq!(s.ctx.plugin::<Popups>().lock().0.len(), 1);
    clear_popups(&s.ctx);
    assert!(s.step(1.6, Step::Unmount).marker.is_none());
}
