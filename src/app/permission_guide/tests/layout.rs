use super::{GuideAction, GuideReason, GuideTestRig, Locale, PermissionMode, ui};
use crate::{
    app::permission_guide::{
        GUIDE_WIDTH, GuideContext,
        flow::{Feedback, Stage},
    },
    commands::Command,
};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};
use ui_kit::theme::{self, Look, Palette};

fn measure_page(rig: &mut GuideTestRig, locale: Locale, granted: bool, height: f32) -> f32 {
    paint_page(rig, locale, granted, height, Vec::new()).0
}

fn paint_page(
    rig: &mut GuideTestRig,
    locale: Locale,
    granted: bool,
    height: f32,
    events: Vec<Event>,
) -> (f32, egui::FullOutput) {
    let mut measured = 0.;
    rig.time += 0.5;
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(GUIDE_WIDTH, height))),
        time: Some(rig.time),
        events,
        ..RawInput::default()
    };
    let frame = rig.ctx.run(input, |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let g = GuideContext {
                    s: locale.strings(),
                    granted,
                    home: rig.tmp.path(),
                    bundle: None,
                };
                let (actions, h) = ui::body(ui, &g, &mut rig.perms, &mut rig.guide);
                assert!(actions.is_empty());
                measured = h;
            });
    });
    assert_ne!(frame.shapes.len(), 0);
    (measured, frame)
}

#[test]
fn first_window_height_equals_the_final_layout_for_each_access_state() {
    use GuideReason::{AfterRestart, FdaRevoked, FirstLaunch, Normal, UpdatedReauth};
    for &locale in Locale::ALL {
        for (font, system_font) in [(11., true), (13., true), (18., true), (18., false)] {
            let mut rig = GuideTestRig::new();
            let look = Look {
                text_size: font,
                system_font,
                ..Look::default()
            };
            theme::apply(&rig.ctx, look, Palette::new(font > 16., look.accent));
            for (reason, feedback, granted) in [
                (FirstLaunch, None, false),
                (Normal, None, false),
                (UpdatedReauth, None, false),
                (AfterRestart, None, false),
                (FdaRevoked, None, false),
                (Normal, Some(Feedback::Waiting), false),
                (Normal, Some(Feedback::CheckFailed), false),
                (Normal, Some(Feedback::OpenFailed), false),
                (Normal, None, true),
            ] {
                rig.guide
                    .open_for(reason, PermissionMode::FullDisk, granted);
                rig.guide.disk.feedback = feedback;
                let expected = ui::initial_height(&rig.ctx, locale.strings(), &rig.guide, granted);
                let proposed = rig.guide.desired_window_height(
                    &rig.ctx,
                    locale.strings(),
                    granted,
                    rig.tmp.path(),
                );
                let actual = measure_page(&mut rig, locale, granted, proposed);
                let card = rig.guide.disk.source.expect("full disk option");
                rig.guide.measured_body_height = actual;
                let final_height = rig.guide.desired_window_height(
                    &rig.ctx,
                    locale.strings(),
                    granted,
                    rig.tmp.path(),
                );
                assert!(
                    (actual - expected).abs() < 0.01,
                    "{} {font} {reason:?} {feedback:?} {granted} measured {actual}, expected {expected}",
                    locale.code()
                );
                assert_eq!(proposed.to_bits(), final_height.to_bits());
                let settled = measure_page(&mut rig, locale, granted, final_height);
                assert!((settled - actual).abs() < 0.01);
                assert_eq!(rig.guide.disk.source, Some(card));
                let visible = Rect::from_min_size(Pos2::ZERO, vec2(GUIDE_WIDTH, proposed));
                for hit in rig.guide.nav.slot_rects() {
                    assert!(visible.contains_rect(hit.expand(theme::FOCUS_RING_BLEED)));
                }
            }
        }
    }
}

#[test]
fn restart_sheet_fits_its_message_before_resizing_and_returns_to_the_home_height() {
    for &locale in Locale::ALL {
        for (text_size, system_font) in [(11., true), (13., true), (18., true), (18., false)] {
            let mut rig = GuideTestRig::new();
            let look = Look {
                text_size,
                system_font,
                ..Look::default()
            };
            theme::apply(&rig.ctx, look, Palette::new(false, look.accent));
            rig.guide
                .open_for(GuideReason::FdaRevoked, PermissionMode::FullDisk, false);
            let target = |rig: &GuideTestRig| {
                rig.guide
                    .desired_window_height(&rig.ctx, locale.strings(), false, rig.tmp.path())
            };
            let home = target(&rig);
            rig.guide.measured_body_height = measure_page(&mut rig, locale, false, home);
            rig.guide.page(Stage::Restart);
            let mut previous = home;
            for (busy, feedback) in [
                (false, None),
                (true, None),
                (false, Some(Feedback::CheckFailed)),
                (false, None),
            ] {
                rig.guide.disk.restart_busy = busy;
                rig.guide.disk.feedback = feedback;
                let height = target(&rig);
                assert!(height < home && height >= super::super::GUIDE_MIN_HEIGHT);
                for viewport in [previous, height] {
                    let actual = measure_page(&mut rig, locale, false, viewport);
                    assert!(
                        (height - actual).abs() < 0.01,
                        "{} {text_size} {busy} {feedback:?}: {height} vs {actual}",
                        locale.code()
                    );
                    rig.guide.measured_body_height = actual;
                    assert_eq!(target(&rig).to_bits(), height.to_bits());
                }
                let area = Rect::from_min_size(Pos2::ZERO, vec2(GUIDE_WIDTH, height));
                let buttons: Vec<_> = rig.guide.nav.slot_rects().collect();
                assert_eq!(buttons.len(), if busy { 1 } else { 2 });
                for button in &buttons {
                    assert!(area.contains_rect(button.expand(theme::FOCUS_RING_BLEED)));
                    assert!((button.center().y - buttons[0].center().y).abs() <= 1.);
                }
                previous = height;
            }
            rig.guide.page(Stage::Overview);
            assert_eq!(target(&rig).to_bits(), home.to_bits());
        }
    }
}

#[test]
fn both_recovery_buttons_have_full_width_hit_targets_and_distinct_actions() {
    let mut rig = GuideTestRig::new();
    rig.guide
        .open_for(GuideReason::FdaRevoked, PermissionMode::FullDisk, false);
    assert!(rig.step(false, None).is_empty());
    let hits: Vec<_> = rig.guide.nav.slot_rects().collect();
    let (check, restart) = (hits[2], hits[3]);
    assert_eq!(hits.len(), 5);
    assert_eq!(check.left().to_bits(), hits[0].left().to_bits());
    assert_eq!(restart.right().to_bits(), hits[0].right().to_bits());
    assert!(check.height() >= 32. && check.width() > 200.);
    assert_eq!(check.size(), restart.size());
    assert!(
        !check
            .expand(theme::FOCUS_RING_BLEED)
            .intersects(restart.expand(theme::FOCUS_RING_BLEED))
    );
    let click = |rig: &mut GuideTestRig, point| {
        let event = |pressed| Event::PointerButton {
            pos: point,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        assert!(
            rig.frame(false, vec![Event::PointerMoved(point)])
                .is_empty()
        );
        assert!(rig.frame(false, vec![event(true)]).is_empty());
        rig.frame(false, vec![event(false)])
    };
    assert!(matches!(
        click(&mut rig, pos2(check.left() + 12., check.center().y)).as_slice(),
        [GuideAction::Run(Command::Probe)]
    ));
    assert!(matches!(
        click(&mut rig, pos2(restart.right() - 12., restart.center().y)).as_slice(),
        [GuideAction::GoTo(Stage::Restart)]
    ));
    rig.guide.disk.opened(std::time::Instant::now());
    assert!(rig.step(false, None).is_empty());
    assert!(click(&mut rig, check.center()).is_empty());
    assert!(click(&mut rig, restart.center()).is_empty());
}

#[test]
fn keyboard_recheck_and_restart_still_follow_the_two_folder_choices() {
    let mut rig = GuideTestRig::new();
    rig.guide
        .open_for(GuideReason::FdaRevoked, PermissionMode::FullDisk, false);
    assert!(rig.step(false, None).is_empty());
    let key = |rig: &mut GuideTestRig, key| rig.step(false, Some((key, Modifiers::NONE)));
    assert!(key(&mut rig, Key::Tab).is_empty());
    assert!(key(&mut rig, Key::Tab).is_empty());
    assert!(matches!(
        key(&mut rig, Key::Enter).as_slice(),
        [GuideAction::Run(Command::Probe)]
    ));
    assert!(key(&mut rig, Key::Tab).is_empty());
    assert!(matches!(
        key(&mut rig, Key::Space).as_slice(),
        [GuideAction::GoTo(Stage::Restart)]
    ));
}

#[test]
fn keyboard_order_keeps_the_fixed_footer_after_scrolling_content() {
    let mut rig = GuideTestRig::new();
    rig.guide
        .open_for(GuideReason::FdaRevoked, PermissionMode::FullDisk, false);
    let locale = Locale::by_code("de").unwrap();
    let look = Look {
        text_size: 18.,
        ..Look::default()
    };
    theme::apply(&rig.ctx, look, Palette::new(false, look.accent));
    for height in [360., 524., 760.] {
        measure_page(&mut rig, locale, false, height);
        let hits = rig.guide.nav.slot_rects().collect::<Vec<_>>();
        assert_eq!(hits.len(), 5);
        assert!(
            hits[0].width() > 400. && hits[1].width() > 400.,
            "{height}: {hits:?}"
        );
        assert!(hits[2].width() > 200. && hits[2].right() < hits[3].left());
        assert!(hits[4].width() < 40.);
    }
}

#[test]
fn focused_recovery_actions_stay_clear_of_the_footer_when_the_sheet_shrinks() {
    for code in ["en", "de"] {
        let locale = Locale::by_code(code).expect("locale");
        let mut rig = GuideTestRig::new();
        let look = Look {
            text_size: 18.,
            ..Look::default()
        };
        theme::apply(&rig.ctx, look, Palette::new(false, look.accent));
        rig.guide
            .open_for(GuideReason::FdaRevoked, PermissionMode::FullDisk, false);
        let tab = || {
            [true, false]
                .map(|pressed| Event::Key {
                    key: Key::Tab,
                    physical_key: Some(Key::Tab),
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                })
                .to_vec()
        };
        measure_page(&mut rig, locale, false, 760.);
        for _ in 0..2 {
            paint_page(&mut rig, locale, false, 760., tab());
        }
        assert_eq!(rig.guide.nav.focused_visual_index(), 2);
        for index in [2, 3] {
            let events = if index == 3 { tab() } else { Vec::new() };
            paint_page(&mut rig, locale, false, 560., events);
            measure_page(&mut rig, locale, false, 560.);
            let (_, settled) = paint_page(&mut rig, locale, false, 560., Vec::new());
            assert_eq!(rig.guide.nav.focused_visual_index(), index);
            let hit = rig
                .guide
                .nav
                .slot_rects()
                .nth(index)
                .expect("focused action");
            let clip = settled
                .shapes
                .iter()
                .find_map(|paint| match &paint.shape {
                    egui::Shape::Rect(button) if button.rect == hit => Some(paint.clip_rect),
                    _ => None,
                })
                .expect("recovery button");
            assert!(
                clip.contains_rect(hit.expand(theme::FOCUS_RING_BLEED)),
                "{code}: {hit:?} inside {clip:?}"
            );
        }
    }
}

#[test]
fn returning_from_a_capped_folder_page_targets_home_before_the_first_resize() {
    use super::PermissionTab;
    use crate::app::permission_guide::GUIDE_MAX_HEIGHT;
    let mut rig = GuideTestRig::new();
    let locale = Locale::by_code("zh-CN").expect("Chinese");
    rig.guide
        .open_for(GuideReason::FdaRevoked, PermissionMode::FullDisk, false);
    let target = |rig: &GuideTestRig| {
        rig.guide
            .desired_window_height(&rig.ctx, locale.strings(), false, rig.tmp.path())
    };
    let home = target(&rig);
    assert!(home < GUIDE_MAX_HEIGHT);
    rig.guide.tab = PermissionTab::Scoped;
    rig.guide.external_volumes = (0..26)
        .map(|i| format!("/Volumes/test-{i}").into())
        .collect();
    rig.guide.measured_body_height = measure_page(&mut rig, locale, false, home);
    assert!(rig.guide.measured_body_height > GUIDE_MAX_HEIGHT);
    assert_eq!(target(&rig).to_bits(), GUIDE_MAX_HEIGHT.to_bits());
    rig.guide.tab = PermissionTab::FullDisk;
    assert_eq!(target(&rig).to_bits(), home.to_bits());
    let actual = measure_page(&mut rig, locale, false, home);
    assert_eq!(actual.ceil().to_bits(), home.to_bits());
}

#[test]
fn privacy_divider_stays_in_place_on_reopen_even_if_the_action_row_changed() {
    let mut rig = GuideTestRig::new();
    let locale = Locale::by_code("zh-CN").expect("locale");
    let divider = |rig: &mut GuideTestRig| {
        let height =
            rig.guide
                .desired_window_height(&rig.ctx, locale.strings(), false, rig.tmp.path());
        let (natural, frame) = paint_page(rig, locale, false, height, Vec::new());
        rig.guide.measured_body_height = natural;
        frame
            .shapes
            .iter()
            .find_map(|paint| match &paint.shape {
                egui::Shape::Rect(rule) if rule.rect.width() > 400. && rule.rect.height() <= 1. => {
                    Some(rule.rect)
                }
                _ => None,
            })
            .expect("privacy divider")
    };
    let mut positions = Vec::new();
    for reason in [
        GuideReason::FdaRevoked,
        GuideReason::Normal,
        GuideReason::UpdatedReauth,
    ] {
        rig.guide.open_for(reason, PermissionMode::FullDisk, false);
        let first = divider(&mut rig);
        assert_eq!(divider(&mut rig), first);
        positions.push(first);
        rig.guide.open = false;
    }
    assert_eq!(positions[0], positions[2]);
    assert!(positions[1].top() < positions[0].top());
}
