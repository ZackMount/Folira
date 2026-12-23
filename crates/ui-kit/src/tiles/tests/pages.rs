//! Check the final clipped paint from both hosts, including the workspace's
//! local card transforms. Sharing an easing constant alone isn't sufficient.
use super::{Context, Icon, Labels, Look, Node, Palette, Tiles, theme};
use crate::components::{self as c, PageAxis};
use egui::{Color32, Id, Pos2, RawInput, Rect, Shape, Ui, UiBuilder, pos2, vec2};

struct Pair {
    ctx: Context,
    tiles: Tiles<usize>,
    width: f32,
}

type Sample = [Option<(f32, u8)>; 3];

fn marker(ui: &Ui, page: usize) {
    let rect = Rect::from_center_size(ui.max_rect().center(), vec2(37. + page as f32, 13.5));
    ui.painter().rect_filled(rect, 0., Color32::WHITE);
}

fn compare(actual: Sample, expected: Sample) {
    for (a, e) in actual.into_iter().zip(expected) {
        match (a, e) {
            (Some((x, alpha)), Some((y, beta))) if (x - y).abs() <= 0.02 && alpha == beta => (),
            (None, None) => (),
            _ => panic!("paint mismatch: {actual:?} vs {expected:?}"),
        }
    }
}

impl Pair {
    fn new(look: Look) -> Self {
        let ctx = Context::default();
        theme::apply(&ctx, look, Palette::new(true, look.accent));
        Self {
            ctx,
            tiles: Tiles::new((0..3).map(|p| (Node::tile(p), p))),
            width: 800.,
        }
    }

    fn draw(&mut self, time: f64, page: usize) -> Sample {
        self.tiles.switch(page);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1200., 880.));
        let stage = Rect::from_min_size(pos2(60., 32.), vec2(self.width, 320.));
        let raw = RawInput {
            time: Some(time),
            screen_rect: Some(screen),
            ..RawInput::default()
        };
        let out = self.ctx.run(raw, |ctx| {
            let mut workspace = Ui::new(
                ctx.clone(),
                Id::new("workspace"),
                UiBuilder::new().max_rect(stage),
            );
            let labels = Labels {
                application: "app",
                maximize: "maximize",
                restore: "restore",
                detach: "detach",
                dock: "dock",
                close: "close",
                empty: "empty",
            };
            let intents = self.tiles.show(
                &mut workspace,
                labels,
                |_| ("test", Icon::Grid),
                |_| crate::tokens::TilePadding::Flush,
                |current, ui| {
                    assert_eq!(current, page);
                    marker(ui, current);
                },
            );
            assert_eq!(intents, Vec::new());
            let stage = stage.translate(vec2(0., 400.));
            let mut form = Ui::new(
                ctx.clone(),
                Id::new("form"),
                UiBuilder::new().max_rect(stage),
            );
            c::animated_page_switch(
                &mut form,
                Id::new("switch"),
                page,
                PageAxis::Horizontal,
                stage,
                |ui| marker(ui, page),
            );
        });
        let mut samples = [[None; 3]; 2];
        for s in out.shapes {
            if let Shape::Rect(r) = s.shape
                && (r.rect.height() - 13.5).abs() < 0.01
                && r.fill.a() > 0
                && r.rect.intersects(s.clip_rect)
            {
                let index = (r.rect.width() - 37.).round() as usize;
                let host = usize::from(r.rect.center().y > 400.);
                let sample = (r.rect.center().x - stage.center().x, r.fill.a());
                assert!(
                    samples[host][index].replace(sample).is_none(),
                    "duplicate page {index}"
                );
            }
        }
        compare(samples[0], samples[1]);
        let energy: u16 = samples[0].iter().flatten().map(|p| u16::from(p.1)).sum();
        assert!((254..=256).contains(&energy), "frame {time} {samples:?}");
        samples[0]
    }
}

#[test]
fn workspace_and_form_paint_the_same_frames_in_both_directions() {
    for hz in [60, 120, 160, 300] {
        let mut pair = Pair::new(Look::default());
        let home = pair.draw(0., 0);
        for (at, dest) in [(1., 1), (2., 0)] {
            for n in 0..=hz / 2 {
                let frame = pair.draw(at + f64::from(n) / f64::from(hz), dest);
                if n == 1 {
                    let (x, alpha) = frame[dest].expect("incoming marker");
                    assert!(if dest == 1 { x > 0. } else { x < 0. });
                    assert!((1..255).contains(&alpha));
                }
            }
        }
        compare(pair.draw(3., 0), home);
    }
}

#[test]
fn reversing_mid_slide_preserves_both_pictures_and_coalesces_shortcuts() {
    for dt in [0.02, 0.08, 0.14, 0.23] {
        let mut pair = Pair::new(Look::default());
        let home = pair.draw(0., 0);
        pair.draw(1., 1);
        let mid = pair.draw(1. + dt, 1);
        compare(pair.draw(1. + dt, 0), mid);
        compare(pair.draw(1. + 2. * dt + 0.001, 0), home);
        pair.draw(2., 1);
        let third = pair.draw(2.01, 2);
        assert!(third[0].is_some() && third[1].is_none() && third[2].is_some());
    }
}

#[test]
fn returning_before_settle_uses_the_normal_arrival_curve() {
    for speed in [0.5, 1., 2.] {
        let look = Look {
            motion_speed: speed,
            ..Look::default()
        };
        for (start, next) in [(0, 1), (1, 0)] {
            let mut pair = Pair::new(look);
            let home = pair.draw(0., start);
            let span = f64::from(crate::motion::DurationPreset::Normal.seconds(look));
            let elapsed = 0.8 * span;
            pair.draw(1., next);
            let at = 1. + elapsed;
            let mid = pair.draw(at, next);
            compare(pair.draw(at, start), mid);
            let (x, alpha) = pair.draw(at + elapsed * 0.5, start)[start].expect("returning page");
            let (before, initial) = mid[start].unwrap();
            let coverage = f32::from(alpha - initial) / f32::from(255 - initial);
            assert!(
                (coverage - 0.75).abs() < 0.02 && x.abs() < before.abs() * 0.1,
                "speed={speed} returning to {start}: {initial}->{alpha} at halfway, offset {before}->{x}"
            );
            compare(pair.draw(at + elapsed + 0.001, start), home);
        }
    }
}

#[test]
fn resize_cancels_without_losing_next_switch_and_settings_apply_to_both_hosts() {
    for instant in [true, false] {
        let mut look = Look {
            reduce_motion: instant,
            ..Look::default()
        };
        look.motion.pages.page_travel = 0.;
        let mut pair = Pair::new(look);
        let home = pair.draw(0., 0);
        pair.draw(1., 1);
        let mid = pair.draw(1.08, 1);
        assert_eq!(mid[0].is_none(), instant);
        assert!(mid.iter().flatten().all(|(x, _)| x.abs() < 0.01));
        pair.width = 710.;
        compare(pair.draw(1.09, 1), [None, home[0], None]);
        assert_eq!(pair.draw(1.1, 0)[1].is_none(), instant);
        compare(pair.draw(2., 0), home);
    }
}

#[test]
fn page_speed_disable_and_live_display_changes_never_replay_obsolete_frames() {
    for speed in [0.5, 1., 2.] {
        let mut look = Look {
            motion_speed: speed,
            ..Look::default()
        };
        let mut pair = Pair::new(look);
        let home = pair.draw(0., 0);
        pair.draw(1., 1);
        let midway = pair.draw(1. + 0.11 / f64::from(speed), 1);
        let (_, alpha) = midway[1].expect("live destination at half the duration");
        assert!((190..=192).contains(&alpha));
        look.motion.pages.page_transitions = false;
        theme::apply(&pair.ctx, look, Palette::new(true, look.accent));
        compare(pair.draw(1.36, 0), home);
        look.motion.pages.page_transitions = true;
        theme::apply(&pair.ctx, look, Palette::new(true, look.accent));
        pair.draw(2., 0);
        pair.draw(2.01, 1);
        theme::apply(&pair.ctx, look, Palette::new(false, look.accent));
        compare(pair.draw(2.02, 1), [None, home[0], None]);
    }
}
