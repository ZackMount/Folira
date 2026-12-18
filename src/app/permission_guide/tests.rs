mod layout;

use super::{GuideAction, GuideContext, GuideReason, PermissionGuideState, PermissionTab, ui};
use crate::{
    commands::Command,
    i18n::Locale,
    preferences::permissions::{PermissionMode, PermissionSettings},
};
use egui::{Pos2, RawInput, Rect, vec2};

#[test]
fn permission_guide_tabs_measure_distinct_adaptive_heights_and_shrink_back() {
    let ctx = egui::Context::default();
    let look = ui_kit::theme::Look::default();
    ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(false, look.accent));
    let tmp = tempfile::tempdir().expect("tempdir");
    for name in [
        "Desktop",
        "Documents",
        "Downloads",
        "Pictures",
        "Music",
        "Movies",
        "Library/Mobile Documents",
        "Library/CloudStorage",
    ] {
        std::fs::create_dir_all(tmp.path().join(name)).expect("dir");
    }
    let s = Locale::by_code("zh-CN").expect("zh-CN").strings();
    let mut perms = PermissionSettings::default();
    let mut guide = PermissionGuideState {
        open: true,
        tab: PermissionTab::FullDisk,
        external_volumes: (0..12)
            .map(|i| format!("/Volumes/External-{i}").into())
            .collect(),
        ..Default::default()
    };

    guide.disk.pane = super::flow::SettingsPane::Privacy;
    let mut render = |t: f64, tab: PermissionTab, win_h: f32| -> f32 {
        guide.tab = tab;
        let mut natural_h = 0.0_f32;
        let _ = ctx.run(
            RawInput {
                time: Some(t),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., win_h))),
                ..RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let gctx = GuideContext {
                        s,
                        granted: false,
                        home: tmp.path(),
                        bundle: Some(std::path::Path::new("/Applications/Folira.app")),
                    };
                    natural_h = ui::body(ui, &gctx, &mut perms, &mut guide).1;
                });
            },
        );
        guide.measured_body_height = natural_h;
        guide.desired_window_height(&ctx, s, false, tmp.path())
    };

    let home = render(1., PermissionTab::FullDisk, 600.);
    let scoped = render(1.2, PermissionTab::Scoped, home);
    let back = render(1.4, PermissionTab::FullDisk, scoped);
    assert!(scoped > home && scoped <= super::GUIDE_MAX_HEIGHT);
    assert!((back - home).abs() < 1.);
}

#[test]
fn permission_guide_scoped_select_all_and_objective_revoked_copy() {
    let ctx = egui::Context::default();
    let look = ui_kit::theme::Look::default();
    ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(false, look.accent));
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(tmp.path().join("Desktop")).expect("desktop");
    std::fs::create_dir_all(tmp.path().join("Documents")).expect("docs");

    for locale in Locale::ALL {
        let s = locale.strings();
        assert!(!s.perm_revoked_body.contains("避免突然弹出"));
        assert!(!s.perm_revoked_body.contains("unexpected"));
    }

    let zh = Locale::by_code("zh-CN").expect("zh-CN").strings();
    let mut perms = PermissionSettings::default();
    let mut guide = PermissionGuideState {
        open: true,
        tab: PermissionTab::Scoped,
        ..Default::default()
    };
    ui_kit::text::begin_capture(&ctx);
    let _ = ctx.run(
        RawInput {
            time: Some(1.0),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., 640.))),
            ..RawInput::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let gctx = GuideContext {
                    s: zh,
                    granted: false,
                    home: tmp.path(),
                    bundle: None,
                };
                let _ = ui::body(ui, &gctx, &mut perms, &mut guide);
            });
        },
    );
    let captured = ui_kit::text::take_captured(&ctx).join(" ");
    assert!(
        captured.contains(zh.select_all),
        "expected select-all header above protected folders: {captured}"
    );
}

struct GuideTestRig {
    ctx: egui::Context,
    tmp: tempfile::TempDir,
    perms: PermissionSettings,
    guide: PermissionGuideState,
    time: f64,
}

impl GuideTestRig {
    fn new() -> Self {
        let ctx = egui::Context::default();
        let look = ui_kit::theme::Look::default();
        ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(false, look.accent));
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(tmp.path().join("Desktop")).expect("desktop");
        std::fs::create_dir_all(tmp.path().join("Documents")).expect("docs");
        let mut guide = PermissionGuideState::default();
        guide.disk.pane = super::flow::SettingsPane::Privacy;
        guide.open_for(GuideReason::Normal, PermissionMode::FullDisk, false);
        Self {
            ctx,
            tmp,
            perms: PermissionSettings::default(),
            guide,
            time: 1.0,
        }
    }

    fn step(
        &mut self,
        granted: bool,
        key: Option<(egui::Key, egui::Modifiers)>,
    ) -> Vec<GuideAction> {
        let events = key.map_or_default(|(k, modifiers)| {
            [true, false]
                .into_iter()
                .map(|pressed| egui::Event::Key {
                    key: k,
                    physical_key: Some(k),
                    pressed,
                    repeat: false,
                    modifiers,
                })
                .collect::<Vec<_>>()
        });
        self.frame(granted, events)
    }

    fn frame(&mut self, granted: bool, events: Vec<egui::Event>) -> Vec<GuideAction> {
        self.time += 0.05;
        let mut out = Vec::new();
        let s = Locale::EN.strings();
        let _ = self.ctx.run(
            RawInput {
                time: Some(self.time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., 640.))),
                events,
                ..RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let gctx = GuideContext {
                        s,
                        granted,
                        home: self.tmp.path(),
                        bundle: Some(std::path::Path::new("/Applications/Folira.app")),
                    };
                    out = ui::body(ui, &gctx, &mut self.perms, &mut self.guide).0;
                });
            },
        );
        out
    }
}

#[test]
fn permission_guide_keyboard_navigation_covers_scoped_and_granted_views() {
    let mut rig = GuideTestRig::new();
    let none = egui::Modifiers::NONE;
    let cmd = egui::Modifiers::COMMAND;

    let _ = rig.step(false, None);
    // Cmd+2 jumps to Scoped tab, Tab focuses Select All tristate, Space toggles batch selection.
    let _ = rig.step(false, Some((egui::Key::Num2, cmd)));
    assert_eq!(rig.guide.tab, PermissionTab::Scoped);
    let _ = rig.step(false, None);
    let _ = rig.step(false, Some((egui::Key::Tab, none)));
    let before = rig.guide.selected_for_batch.len();
    let _ = rig.step(false, Some((egui::Key::Space, none)));
    assert_ne!(
        rig.guide.selected_for_batch.len(),
        before,
        "Space on select-all checkbox must toggle batch selection"
    );
    let _ = rig.step(false, Some((egui::Key::Num1, cmd)));
    assert_eq!(rig.guide.tab, PermissionTab::FullDisk);

    // Granted view: Tab + Enter activates Done -> Close.
    rig.guide.nav.reset();
    let _ = rig.step(true, None);
    assert_eq!(rig.guide.nav.slot_count(), 2);
    let _ = rig.step(true, Some((egui::Key::Tab, none)));
    let acts = rig.step(true, Some((egui::Key::Enter, none)));
    assert!(
        acts.iter().any(|a| matches!(a, GuideAction::Close)),
        "expected Close from Done button in granted view: {acts:?}"
    );
}

#[test]
fn all_guide_locales_fit_at_minimum_width_and_keep_focus_bleed() {
    use super::flow::{Feedback, Stage};
    use ui_kit::tokens::{FOCUS_RING_BLEED, Look, Palette};
    let mut rig = GuideTestRig::new();
    let ctx = rig.ctx.clone();
    for &locale in Locale::ALL {
        for (font, dark) in [(11., false), (18., true)] {
            let look = Look {
                text_size: font,
                reduce_motion: dark,
                ..Default::default()
            };
            ui_kit::theme::apply(&ctx, look, Palette::new(dark, look.accent));
            for (stage, feedback, granted) in [
                (Stage::Overview, None, false),
                (Stage::Settings, None, false),
                (Stage::Settings, Some(Feedback::Waiting), false),
                (Stage::Restart, None, false),
                (Stage::Overview, None, true),
            ] {
                rig.guide.page(stage);
                rig.guide.reason = GuideReason::UpdatedReauth;
                rig.guide.disk.feedback = feedback;
                let width = super::GUIDE_WIDTH;
                let area = Rect::from_min_size(Pos2::ZERO, vec2(width - 2. * look.margin, 920.));
                rig.time += 0.5;
                let out = ctx.run(
                    RawInput {
                        time: Some(rig.time),
                        screen_rect: Some(area),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default()
                            .frame(egui::Frame::NONE)
                            .show(ctx, |ui| {
                                let gctx = GuideContext {
                                    s: locale.strings(),
                                    granted,
                                    home: rig.tmp.path(),
                                    bundle: Some(std::path::Path::new("/Applications/Folira.app")),
                                };
                                let (acts, h) = ui::body(ui, &gctx, &mut rig.perms, &mut rig.guide);
                                assert!(h.is_finite() && h > 0.);
                                assert!(acts.is_empty());
                                for rect in rig.guide.nav.slot_rects() {
                                    assert!(
                                        area.contains_rect(rect.expand(FOCUS_RING_BLEED)),
                                        "{} {font} {stage:?} {feedback:?} {area:?} {rect:?}",
                                        locale.code()
                                    );
                                }
                            });
                    },
                );
                assert_ne!(out.shapes.len(), 0);
            }
        }
    }
}

#[test]
fn home_keeps_the_vacant_card_in_place_while_the_panel_is_active() {
    use egui::{Key, Modifiers};
    let mut rig = GuideTestRig::new();
    let key = |rig: &mut GuideTestRig, k| rig.step(false, Some((k, Modifiers::NONE)));
    assert!(rig.step(false, None).is_empty());
    assert_eq!(rig.guide.nav.slot_count(), 3);
    let home = rig.guide.disk.source.expect("full access row");
    assert_eq!(rig.guide.nav.focused_visual_index(), 0);
    assert!(matches!(
        key(&mut rig, Key::Enter).as_slice(),
        [GuideAction::Run(Command::Privacy)]
    ));
    assert!(key(&mut rig, Key::Tab).is_empty());
    assert!(matches!(
        key(&mut rig, Key::Space).as_slice(),
        [GuideAction::ChooseScope]
    ));
    rig.guide.disk.opened(std::time::Instant::now());
    ui_kit::text::begin_capture(&rig.ctx);
    assert!(rig.step(false, None).is_empty());
    assert!(
        ui_kit::text::take_captured(&rig.ctx)
            .join(" ")
            .contains(Locale::EN.strings().fda_waiting)
    );
    assert_eq!(rig.guide.disk.source, Some(home));
    assert_eq!(rig.guide.nav.slot_count(), 1);
    assert!(matches!(
        key(&mut rig, Key::Escape).as_slice(),
        [GuideAction::Return]
    ));
    assert!(matches!(
        rig.step(false, Some((Key::R, Modifiers::COMMAND)))
            .as_slice(),
        [GuideAction::Run(Command::Probe)]
    ));
    assert!(matches!(
        rig.step(false, Some((Key::W, Modifiers::COMMAND)))
            .as_slice(),
        [GuideAction::Close]
    ));
    assert!(rig.step(true, None).is_empty());
    assert_eq!(rig.guide.nav.slot_count(), 2);
    assert_eq!(rig.guide.disk.source, Some(home));
}

#[test]
fn no_restart_by_default_during_recheck_or_busy_task() {
    use super::flow::Stage;
    use egui::{Key, Modifiers};
    let mut rig = GuideTestRig::new();
    rig.guide.page(Stage::Restart);
    assert!(rig.step(false, None).is_empty());
    let key = |rig: &mut GuideTestRig, k| rig.step(false, Some((k, Modifiers::NONE)));
    assert!(matches!(
        key(&mut rig, Key::Enter).as_slice(),
        [GuideAction::GoTo(Stage::Overview)]
    ));
    assert!(matches!(
        key(&mut rig, Key::Escape).as_slice(),
        [GuideAction::GoTo(Stage::Overview)]
    ));
    assert!(
        rig.step(false, Some((Key::Tab, Modifiers::SHIFT)))
            .is_empty()
    );
    assert_eq!(rig.guide.nav.focused_visual_index(), 1);
    assert!(matches!(
        key(&mut rig, Key::Enter).as_slice(),
        [GuideAction::Restart]
    ));
    rig.guide.disk.restart_busy = true;
    assert!(
        !key(&mut rig, Key::Enter)
            .iter()
            .any(|v| matches!(v, GuideAction::Restart))
    );
    assert_eq!(rig.guide.nav.slot_count(), 1);
}

#[test]
fn resume_is_single_use_and_does_not_confuse_an_old_grant_with_a_new_one() {
    let mut p = PermissionSettings {
        setup_started_at: Some(1000),
        ..Default::default()
    };
    assert!(p.take_setup_resume(1005));
    assert!(!p.take_setup_resume(1005));
    for start in [1006, 0, i64::MIN] {
        p.setup_started_at = Some(start);
        assert!(!p.take_setup_resume(1005));
        assert!(p.setup_started_at.is_none());
    }
}

#[test]
fn older_versions_use_the_original_tabs_settings_drag_and_recheck() {
    use super::{flow::SettingsPane, legacy};
    use egui::{Key, Modifiers};
    let s = Locale::EN.strings();
    for version in [(14, 0), (15, 7), (26, 6), (27, 0), (27, 1), (27, 2)] {
        let mut rig = GuideTestRig::new();
        rig.guide.disk.pane = SettingsPane::for_version(version);
        assert!(!rig.guide.modern());
        assert!((legacy::WIDTH - 528.).abs() < 0.1);
        ui_kit::text::begin_capture(&rig.ctx);
        assert!(rig.step(false, None).is_empty());
        let content = ui_kit::text::take_captured(&rig.ctx).join(" ");
        assert!(
            content.contains(s.fda_step1_title) && content.contains(s.fda_drag_hint),
            "{content}"
        );
        assert!(!content.contains(s.fda_headline));
        assert!(content.contains(s.fda_privacy_title));
        assert_eq!(rig.guide.nav.slot_count(), 4);
        assert!(rig.guide.disk.source.is_none());
        assert!(rig.guide.disk.companion.is_none());
        let key = |rig: &mut GuideTestRig, key| rig.step(false, Some((key, Modifiers::NONE)));
        assert!(key(&mut rig, Key::ArrowRight).is_empty());
        assert_eq!(rig.guide.tab, PermissionTab::Scoped);
        assert!(key(&mut rig, Key::ArrowLeft).is_empty());
        assert_eq!(rig.guide.tab, PermissionTab::FullDisk);
        assert!(key(&mut rig, Key::Tab).is_empty());
        assert!(matches!(
            key(&mut rig, Key::Enter).as_slice(),
            [GuideAction::Run(Command::Privacy)]
        ));
        assert!(key(&mut rig, Key::Tab).is_empty());
        assert!(matches!(
            key(&mut rig, Key::Enter).as_slice(),
            [GuideAction::RevealApp]
        ));
        assert!(key(&mut rig, Key::Tab).is_empty());
        assert!(matches!(
            key(&mut rig, Key::Space).as_slice(),
            [GuideAction::Run(Command::Probe)]
        ));
    }
}

#[test]
fn pointer_activation_keeps_the_dashed_slot_inert_and_the_folder_choice_independent() {
    use egui::{Event, Modifiers, PointerButton};
    let mut rig = GuideTestRig::new();
    assert!(rig.step(false, None).is_empty());
    let source = rig.guide.disk.source.unwrap();
    let folder = rig.guide.nav.slot_rects().nth(1).unwrap();
    let click = |r: &mut GuideTestRig, point| {
        assert!(r.frame(false, vec![Event::PointerMoved(point)]).is_empty());
        let button = |pressed| Event::PointerButton {
            pos: point,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        assert!(r.frame(false, vec![button(true)]).is_empty());
        r.frame(false, vec![button(false)])
    };
    assert!(matches!(
        click(&mut rig, folder.center()).as_slice(),
        [GuideAction::ChooseScope]
    ));
    assert!(matches!(
        click(&mut rig, source.right_center() - vec2(42., 0.)).as_slice(),
        [GuideAction::Run(Command::Privacy)]
    ));
    rig.guide.disk.opened(std::time::Instant::now());
    assert!(rig.step(false, None).is_empty());
    assert!(click(&mut rig, source.center()).is_empty());
    assert!(click(&mut rig, folder.center()).is_empty());
    let back = rig.guide.nav.slot_rects().next().unwrap();
    assert!(matches!(
        click(&mut rig, back.center()).as_slice(),
        [GuideAction::Return]
    ));
}

#[test]
fn legacy_location_preference_is_ignored_and_recovery_controls_align() {
    use super::flow::Feedback;
    let mut rig = GuideTestRig::new();
    rig.perms = serde_json::from_value(serde_json::json!({"auto_locate_disk": true})).unwrap();
    assert!(
        serde_json::to_value(&rig.perms)
            .unwrap()
            .get("auto_locate_disk")
            .is_none()
    );
    assert!(rig.step(false, None).is_empty());
    assert_eq!(rig.guide.nav.slot_count(), 3);
    rig.guide.disk.feedback = Some(Feedback::Waiting);
    assert!(rig.step(false, None).is_empty());
    let actions: Vec<_> = rig.guide.nav.slot_rects().collect();
    assert_eq!(actions.len(), 5);
    assert!((actions[2].center().y - actions[3].center().y).abs() < 0.1);
    assert!((actions[2].height() - actions[3].height()).abs() < 0.1);
    assert!((actions[2].union(actions[3]).center().x - actions[0].center().x).abs() < 1.);
}

#[test]
fn guide_uses_system_labels_and_all_languages_resolve_each_instruction() {
    use super::steps::{Captions, Step};
    for &locale in Locale::ALL {
        let s = locale.strings();
        let labels = Captions::new(s);
        for step in [
            Step::Open,
            Step::List,
            Step::Menu,
            Step::Drag,
            Step::Add,
            Step::Scope,
            Step::Review,
            Step::Authenticate,
            Step::Reopen,
        ] {
            let label = labels.label(step, s);
            assert!(!label.is_empty() && !label.contains(['{', '}']), "{label}");
        }
        assert!(
            labels
                .label(Step::Open, s)
                .replace('\u{a0}', " ")
                .replace('\u{2060}', "")
                .contains(&ui_kit::macos::workspace::privacy_label(
                    "ALL_FILES",
                    "Full Disk Access"
                ))
        );
    }
}

#[test]
fn local_privacy_and_protected_folder_rationale_are_visible_without_another_step() {
    let mut rig = GuideTestRig::new();
    ui_kit::text::begin_capture(&rig.ctx);
    assert!(rig.step(false, None).is_empty());
    let copy = ui_kit::text::take_captured(&rig.ctx).join(" ");
    let s = Locale::EN.strings();
    for label in [
        s.perm_classic_full,
        s.fda_full_detail,
        s.fda_privacy_title,
        s.fda_privacy_local,
        s.fda_privacy_share,
    ] {
        assert!(copy.contains(label), "{label} missing from {copy}");
    }
}

#[test]
fn recovery_actions_keep_the_sheet_height_and_are_inert_while_away() {
    let mut rig = GuideTestRig::new();
    for reason in [
        GuideReason::FdaRevoked,
        GuideReason::UpdatedReauth,
        GuideReason::AfterRestart,
    ] {
        rig.guide.open_for(reason, PermissionMode::FullDisk, false);
        let mut heights = Vec::new();
        let mut rows = Vec::new();
        for phase in 0..3 {
            if phase == 1 {
                rig.guide.disk.opened(std::time::Instant::now());
            } else if phase == 2 {
                rig.guide.disk.leave();
            }
            rig.time += 0.5;
            let output = rig.ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., 840.))),
                    time: Some(rig.time),
                    ..RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            let g = GuideContext {
                                s: Locale::EN.strings(),
                                granted: false,
                                home: rig.tmp.path(),
                                bundle: None,
                            };
                            let (actions, height) =
                                ui::body(ui, &g, &mut rig.perms, &mut rig.guide);
                            assert!(actions.is_empty());
                            heights.push(height);
                            rows.push(rig.guide.disk.source.expect("access card"));
                        });
                },
            );
            assert_ne!(output.shapes.len(), 0);
            assert_eq!(rig.guide.nav.slot_count(), if phase == 1 { 1 } else { 5 });
        }
        assert!(
            heights.windows(2).all(|h| (h[1] - h[0]).abs() < 0.1),
            "{reason:?} {heights:?}"
        );
        assert!(rows.iter().all(|r| *r == rows[0]));
    }
}
