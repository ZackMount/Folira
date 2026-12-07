use super::{Axis, Labels, Node, Side, Tiles};
use crate::{
    components::Icon,
    theme::{self, Look, Palette},
};
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

fn pair() -> Tiles<u8> {
    Tiles::new([(
        Node::split(Axis::Across, 0.5, Node::tile(1), Node::tile(2)),
        1,
    )])
}
#[test]
fn each_edge_and_center_round_trip() {
    for side in [
        Side::Left,
        Side::Right,
        Side::Top,
        Side::Bottom,
        Side::Center,
    ] {
        let mut t = pair();
        t.relocate(1, 2, side);
        assert!(t.valid());
        assert_eq!(t.focused(), Some(1));
        match t.spaces[0].root.as_ref().unwrap() {
            Node::Tabs { items, active, .. } => {
                assert_eq!(side, Side::Center);
                assert_eq!(items, &[2, 1]);
                assert_eq!(*active, 1);
            }
            Node::Split { axis, first, .. } => {
                assert_eq!(
                    *axis,
                    if matches!(side, Side::Top | Side::Bottom) {
                        Axis::Down
                    } else {
                        Axis::Across
                    }
                );
                assert_eq!(first.contains(1), matches!(side, Side::Left | Side::Top));
            }
        }
        t.toggle_max(1);
        t.detach(1);
        assert!(t.has_windows());
        assert!(!t.maximized());
        assert_eq!(t.focused(), Some(2));
        let saved = serde_json::to_vec(&t).unwrap();
        let mut restored: Tiles<u8> = serde_json::from_slice(&saved).unwrap();
        assert_eq!(restored, t);
        restored.dock(1);
        restored.close(2);
        assert!(restored.valid());
        restored.close(1);
        assert_eq!(restored.focused(), None);
        restored.open(2);
        assert_eq!(restored.focused(), Some(2));
    }
}
#[test]
fn shared_panel_detaches_once_and_returns_to_both_spaces() {
    let mut t = Tiles::new([(Node::tile(1), 1), (Node::tile(1), 1)]);
    t.detach(1);
    assert!(t.valid());
    t.switch(1);
    assert_eq!(t.focused(), None);
    t.dock_all();
    assert_eq!(t.focused(), Some(1));
    t.switch(0);
    assert_eq!(t.focused(), Some(1));
}
#[test]
fn reject_invalid_saved_layouts() {
    let mut t = pair();
    t.spaces[0].focus = Some(9);
    assert!(!t.valid());
    t.spaces[0].focus = Some(1);
    t.spaces[0].root = Some(Node::Tabs {
        id: super::TileId(1),
        items: vec![1, 1],
        active: 1,
    });
    assert!(!t.valid());
    t.spaces[0].root = Some(Node::split(Axis::Across, 1., Node::tile(1), Node::tile(2)));
    assert!(!t.valid());
}
#[test]
fn add_duplicate_rename_and_delete_any_workspace_round_trips() {
    let mut t = Tiles::new([
        (Node::tile(1), 1),
        (Node::tile(2), 2),
        (Node::tile(3), 3),
        (Node::tile(4), 4),
    ]);
    assert_eq!(t.len(), 4);
    assert_eq!(t.space_preset(0), Some(0));
    let added = t.add_space("Custom".into(), Some(Node::tile(5)), Some(5));
    assert_eq!(added, 4);
    assert_eq!(t.current(), 4);
    assert_eq!(t.space_name(4), Some("Custom"));
    t.rename_space(0, "My Search");
    assert_eq!(t.space_name(0), Some("My Search"));
    assert_eq!(t.space_preset(0), None);
    let dup = t.duplicate_space(1, "Disk Copy".into());
    assert_eq!(dup, 2);
    assert_eq!(t.len(), 6);
    assert!(t.valid());
    // Default presets can be deleted freely; at least one space always remains.
    assert!(t.remove_space(0));
    assert_eq!(t.len(), 5);
    assert!(t.valid());
    let json = serde_json::to_string(&t).unwrap();
    let restored: Tiles<u8> = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, t);
    assert!(restored.valid());
    while t.len() > 1 {
        assert!(t.remove_space(0));
    }
    assert!(!t.remove_space(0));
    assert_eq!(t.len(), 1);
}
fn frame(ctx: &Context, t: &mut Tiles<u8>, width: f32, events: Vec<Event>) -> Vec<u8> {
    let mut visible = vec![];
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 420.))),
        events,
        ..RawInput::default()
    };
    let output = ctx.run(input, |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let labels = Labels {
                    application: "test",
                    maximize: "max",
                    restore: "restore",
                    detach: "detach",
                    dock: "dock",
                    close: "close",
                    empty: "empty",
                };
                let intents = t.show(
                    ui,
                    labels,
                    |_| ("title", Icon::Grid),
                    |_| crate::tokens::TilePadding::Flush,
                    |p, _ui| visible.push(p),
                );
                assert_eq!(intents, Vec::new());
            });
    });
    assert!(output.shapes.len() > 1);
    visible
}
fn context() -> Context {
    let ctx = Context::default();
    let l = Look {
        reduce_motion: true,
        ..Look::default()
    };
    theme::apply(&ctx, l, Palette::new(true, l.accent));
    ctx
}
fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}
fn drag(ctx: &Context, t: &mut Tiles<u8>, from: Pos2, to: Pos2) {
    frame(ctx, t, 800., vec![Event::PointerMoved(from)]);
    frame(ctx, t, 800., vec![button(from, true)]);
    frame(ctx, t, 800., vec![Event::PointerMoved(to)]);
    frame(ctx, t, 800., vec![button(to, false)]);
}
#[test]
fn pointer_merges_then_splits_and_resizes() {
    let ctx = context();
    let mut t = pair();
    assert_eq!(frame(&ctx, &mut t, 800., vec![]), [2, 1]);
    drag(&ctx, &mut t, pos2(450., 16.), pos2(180., 200.));
    assert_eq!(frame(&ctx, &mut t, 800., vec![]), [2]);
    drag(&ctx, &mut t, pos2(99., 16.), pos2(30., 220.));
    assert_eq!(frame(&ctx, &mut t, 800., vec![]), [1, 2]);
    drag(&ctx, &mut t, pos2(400., 220.), pos2(505., 220.));
    let Some(Node::Split { ratio, .. }) = t.spaces[0].root else {
        panic!("expected split")
    };
    assert!(ratio > 0.6);
}
#[test]
fn narrow_window_preserves_tree() {
    let ctx = context();
    let mut t = pair();
    let original = t.clone();
    assert_eq!(frame(&ctx, &mut t, 195., vec![]), [1]);
    assert_eq!(t, original);
    assert_eq!(frame(&ctx, &mut t, 800., vec![]), [2, 1]);
}
#[test]
fn coalesced_press_and_release_still_move_the_tab() {
    let ctx = context();
    let mut t = pair();
    frame(&ctx, &mut t, 800., vec![]);
    let start = pos2(460., 16.);
    let end = pos2(170., 200.);
    frame(
        &ctx,
        &mut t,
        800.,
        vec![
            Event::PointerMoved(start),
            button(start, true),
            Event::PointerMoved(end),
            button(end, false),
        ],
    );
    assert_eq!(frame(&ctx, &mut t, 800., vec![]), [2]);
}

#[test]
fn legacy_layout_gets_unique_persistent_ids_and_tab_switch_preserves_identity() {
    let mut data = serde_json::to_value(pair()).unwrap();
    for side in ["first", "second"] {
        data["spaces"][0]["root"]["Split"][side]["Tabs"]
            .as_object_mut()
            .unwrap()
            .remove("id");
    }
    let mut tiles: Tiles<u8> = serde_json::from_value(data).unwrap();
    let identity = |t: &Tiles<u8>, p| t.spaces[0].root.as_ref().unwrap().identity(p);
    let target = identity(&tiles, 2);
    assert_ne!(target, identity(&tiles, 1));
    assert_ne!(target.0, 0);
    tiles.relocate(1, 2, Side::Center);
    tiles.focus(2);
    assert_eq!(identity(&tiles, 1), target);
    tiles.focus(1);
    assert_eq!(identity(&tiles, 2), target);
    let restored: Tiles<u8> = serde_json::from_slice(&serde_json::to_vec(&tiles).unwrap()).unwrap();
    assert_eq!(identity(&restored, 1), target);
}
#[test]
fn workspace_transitions_have_opposite_directions() {
    let mut t = Tiles::new((0..3).map(|i| (Node::tile(i), i)));
    t.switch(2);
    let forward = t.transition.take().unwrap();
    t.switch(0);
    let back = t.transition.unwrap();
    assert_eq!((forward.from, forward.to), (0, 2));
    assert_eq!((back.from, back.to), (2, 0));
    assert!(forward.direction > 0. && back.direction < 0.);
}
fn geometry(
    ctx: &Context,
    t: &mut Tiles<u8>,
    width: f32,
    events: Vec<Event>,
    time: f64,
) -> Vec<(u8, Rect)> {
    let stage = Rect::from_min_size(pos2(10., 60.), vec2(width, 320.));
    let mut rects = vec![];
    let output = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 480.))),
            time: Some(time),
            events,
            ..RawInput::default()
        },
        |ctx| {
            let mut sub = egui::Ui::new(
                ctx.clone(),
                egui::Id::new("test-stage"),
                egui::UiBuilder::new().max_rect(stage),
            );
            let labels = Labels {
                application: "test",
                maximize: "max",
                restore: "restore",
                detach: "detach",
                dock: "dock",
                close: "close",
                empty: "empty",
            };
            let intents = t.show(
                &mut sub,
                labels,
                |_| ("test", Icon::Grid),
                |_| crate::tokens::TilePadding::Flush,
                |p, ui| {
                    rects.push((p, ui.max_rect()));
                    ui.label("content");
                },
            );
            assert_eq!(intents, Vec::new());
        },
    );
    let mut painted = 0;
    for item in output.shapes {
        if !matches!(item.shape, egui::Shape::Noop) && item.clip_rect.is_positive() {
            assert!(stage.contains_rect(item.clip_rect), "{:?}", item.clip_rect);
            painted += 1;
        }
    }
    assert!(painted > 0);
    rects
}
#[test]
fn stage_clips_chrome_during_both_directions() {
    let ctx = Context::default();
    theme::apply(
        &ctx,
        Look::default(),
        Palette::new(true, super::super::tokens::Accent::Aurora),
    );
    let mut t = Tiles::new([(Node::tile(1), 1), (Node::tile(2), 2)]);
    geometry(&ctx, &mut t, 800., vec![], 0.);
    let home = geometry(&ctx, &mut t, 800., vec![], 1.)[0].1.left();
    t.switch(1);
    let start = geometry(&ctx, &mut t, 800., vec![], 2.)[0].1.left();
    assert!((start - home - 144.).abs() < 0.01);
    let right = geometry(&ctx, &mut t, 800., vec![], 2.08);
    assert!(right[0].1.left() > 15.);
    geometry(&ctx, &mut t, 800., vec![], 3.);
    t.switch(0);
    geometry(&ctx, &mut t, 800., vec![], 4.);
    let left = geometry(&ctx, &mut t, 800., vec![], 4.08);
    assert!(left[0].1.left() < 10.);
}
#[test]
fn resize_and_divider_follow_pointer_in_same_frame() {
    let ctx = Context::default();
    theme::apply(
        &ctx,
        Look::default(),
        Palette::new(true, crate::tokens::Accent::Aurora),
    );
    let mut t = pair();
    let edge = |rows: Vec<(u8, Rect)>| rows.into_iter().find(|v| v.0 == 1).unwrap().1.right();
    let old = edge(geometry(&ctx, &mut t, 800., vec![], 0.));
    let new = edge(geometry(&ctx, &mut t, 1000., vec![], 1.));
    assert!((new - old - 100.).abs() < 0.01);
    let start = pos2(510., 200.);
    geometry(
        &ctx,
        &mut t,
        1000.,
        vec![Event::PointerMoved(start), button(start, true)],
        1.01,
    );
    let moved = edge(geometry(
        &ctx,
        &mut t,
        1000.,
        vec![Event::PointerMoved(start + vec2(93., 0.))],
        1.02,
    ));
    assert!((moved - new - 93.).abs() < 0.01);
}

#[test]
fn first_click_survives_focus_reordering() {
    let ctx = context();
    let mut tiles = pair();
    let mut clicked = vec![];
    let pos = pos2(440., 45.);
    for events in [
        vec![],
        vec![Event::PointerMoved(pos)],
        vec![button(pos, true)],
        vec![button(pos, false)],
    ] {
        let output = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 420.))),
                events,
                ..RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let labels = Labels {
                            application: "test",
                            maximize: "max",
                            restore: "restore",
                            detach: "detach",
                            dock: "dock",
                            close: "close",
                            empty: "empty",
                        };
                        let actions = tiles.show(
                            ui,
                            labels,
                            |_| ("title", Icon::Grid),
                            |_| crate::tokens::TilePadding::Flush,
                            |p, ui| {
                                if crate::components::secondary(ui, "activate").clicked() {
                                    clicked.push(p);
                                }
                            },
                        );
                        assert_eq!(actions, Vec::new());
                    });
            },
        );
        drop(output);
    }
    assert_eq!(tiles.focused(), Some(2));
    assert_eq!(clicked, [2]);
}

#[test]
fn export_import_multi_layout_bundle_and_reorder() {
    let mut t = Tiles::new([
        (Node::tile(1u8), 1),
        (
            Node::split(Axis::Across, 0.4, Node::tile(2), Node::tile(3)),
            2,
        ),
        (Node::tile(4u8), 4),
    ]);
    t.rename_space(0, "Alpha");
    t.rename_space(2, "Gamma");
    assert!(t.move_space(2, 0));
    assert_eq!(t.space_name(0), Some("Gamma"));
    let bundle = t.export_bundle(&[0, 1]);
    assert_eq!(bundle.version, 1);
    assert_eq!(bundle.layouts.len(), 2);
    let json = serde_json::to_string(&bundle).expect("serialize bundle");
    let decoded: super::LayoutBundle<u8> = serde_json::from_str(&json).expect("deserialize");
    let added = t.import_bundle(decoded.clone(), false).expect("append");
    assert_eq!(added, 2);
    assert_eq!(t.len(), 5);
    assert!(t.valid());
    let replaced = t.import_bundle(decoded, true).expect("replace");
    assert_eq!(replaced, 2);
    assert_eq!(t.len(), 2);
    assert!(t.valid());
    assert!(
        t.import_bundle(
            super::LayoutBundle {
                version: 99,
                layouts: vec![],
            },
            false,
        )
        .is_err()
    );
}

#[test]
fn spatial_focus_and_keyboard_resize_work_in_2d_layouts() {
    use super::NavDir;
    // Recreate Disk layout: ( (Tree(1) | Ext(2)) / Map(3) ) | Inspector(4)
    let tree = Node::split(
        Axis::Across,
        0.78,
        Node::split(
            Axis::Down,
            0.48,
            Node::split(Axis::Across, 0.70, Node::tile(1u8), Node::tile(2u8)),
            Node::tile(3u8),
        ),
        Node::tile(4u8),
    );
    let mut t = Tiles::new([(tree, 1u8)]);
    assert_eq!(t.focus_direction(NavDir::Right), Some(2));
    assert_eq!(t.focus_direction(NavDir::Right), Some(4));
    assert_eq!(t.focus_direction(NavDir::Right), None);
    assert_eq!(t.focus_direction(NavDir::Left), Some(2));
    assert_eq!(t.focus_direction(NavDir::Down), Some(3));
    assert_eq!(t.focus_direction(NavDir::Up), Some(2));
    assert_eq!(t.focus_direction(NavDir::Left), Some(1));
    assert_eq!(t.focus_direction(NavDir::Left), None);

    // Resize horizontal and vertical split ratios cleanly via keyboard.
    assert!(t.resize_focused(NavDir::Right, 0.05));
    assert!(t.resize_focused(NavDir::Down, 0.05));

    // Multi-tab cycling inside a merged tile.
    t.relocate(2, 1, Side::Center);
    assert_eq!(t.focused(), Some(2));
    assert_eq!(t.cycle_tab(false), Some(1));
    assert_eq!(t.cycle_tab(true), Some(2));
}

#[test]
fn keyboard_resize_animates_smoothly_and_preserves_gap() {
    let ctx = Context::default();
    theme::apply(
        &ctx,
        Look::default(),
        Palette::new(true, crate::tokens::Accent::Aurora),
    );
    let mut t = pair();
    let rects = |rows: &[(u8, Rect)]| {
        let a = rows.iter().find(|v| v.0 == 1).unwrap().1;
        let b = rows.iter().find(|v| v.0 == 2).unwrap().1;
        (a, b)
    };
    let (a0, b0) = rects(&geometry(&ctx, &mut t, 800., vec![], 0.));
    let gap = b0.left() - a0.right();
    let split_room = 800. - Look::default().gap;
    // Idle for several seconds before triggering a keyboard split resize.
    let (a_idle, _) = rects(&geometry(&ctx, &mut t, 800., vec![], 5.0));
    assert!((a_idle.right() - a0.right()).abs() < 0.01);

    assert!(t.resize_focused(super::NavDir::Right, 0.10));
    let target_right = a0.right() + split_room * 0.10;
    let (a1, b1) = rects(&geometry(&ctx, &mut t, 800., vec![], 5.016));
    assert!(
        a1.right() >= a0.right() && a1.right() < a0.right() + 15.,
        "expected smooth initial launch, got {} (from {} to {})",
        a1.right(),
        a0.right(),
        target_right
    );
    assert!(((b1.left() - a1.right()) - gap).abs() < 0.1);

    let (a2, b2) = rects(&geometry(&ctx, &mut t, 800., vec![], 5.08));
    assert!(
        a2.right() > a0.right() + 5. && a2.right() < target_right - 5.,
        "expected smooth intermediate frame, got {} (from {} to {})",
        a2.right(),
        a0.right(),
        target_right
    );
    assert!(((b2.left() - a2.right()) - gap).abs() < 0.1);

    // Repeating resize mid-flight continues smoothly toward the expanded target.
    assert!(t.resize_focused(super::NavDir::Right, 0.10));
    let (a3, b3) = rects(&geometry(&ctx, &mut t, 800., vec![], 5.14));
    assert!(a3.right() > a2.right());
    assert!(((b3.left() - a3.right()) - gap).abs() < 0.1);

    let (a_end, b_end) = rects(&geometry(&ctx, &mut t, 800., vec![], 7.0));
    let final_target = a0.right() + split_room * 0.20;
    assert!(
        (a_end.right() - final_target).abs() < 0.5,
        "a_end={} final_target={}",
        a_end.right(),
        final_target
    );
    assert!(((b_end.left() - a_end.right()) - gap).abs() < 0.1);

    // Reduced motion snaps immediately on the same frame.
    let reduced = context();
    let mut tr = pair();
    let (ra0, _) = rects(&geometry(&reduced, &mut tr, 800., vec![], 0.));
    assert!(tr.resize_focused(super::NavDir::Right, 0.10));
    let (ra1, _) = rects(&geometry(&reduced, &mut tr, 800., vec![], 0.016));
    assert!((ra1.right() - (ra0.right() + split_room * 0.10)).abs() < 0.5);
}
