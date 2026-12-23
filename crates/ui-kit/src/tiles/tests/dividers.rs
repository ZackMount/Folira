use super::*;

fn center(ctx: &Context, t: &mut Tiles<u8>, events: Vec<Event>, time: f64) -> f32 {
    let r = geometry(ctx, t, 800., events, time);
    let a = r.iter().find(|r| r.0 == 1).unwrap().1;
    let b = r.iter().find(|r| r.0 == 2).unwrap().1;
    f32::midpoint(a.right(), b.left())
}
fn at(x: f32) -> Pos2 {
    pos2(x, 202.)
}

#[test]
fn a_second_grab_survives_the_previous_release_in_one_event_batch() {
    let ctx = context();
    let mut t = pair();
    let x = center(&ctx, &mut t, vec![], 0.);
    center(
        &ctx,
        &mut t,
        vec![Event::PointerMoved(at(x)), button(at(x), true)],
        0.01,
    );
    center(
        &ctx,
        &mut t,
        vec![button(at(x), false), button(at(x), true)],
        0.02,
    );
    let actual = center(&ctx, &mut t, vec![Event::PointerMoved(at(x + 90.))], 0.03);
    assert!((actual - x - 90.).abs() < 0.2, "{actual} vs {x}+90");
}

#[test]
fn grabbing_the_visible_divider_interrupts_keyboard_motion_without_snapping() {
    let ctx = Context::default();
    theme::apply(
        &ctx,
        Look::default(),
        Palette::new(true, theme::Accent::Aurora),
    );
    let mut t = pair();
    let start = center(&ctx, &mut t, vec![], 0.);
    assert!(t.resize_focused(super::super::NavDir::Right, 0.16));
    let shown = center(&ctx, &mut t, vec![], 0.016);
    assert!(shown < start + 25.);
    let on_grab = center(
        &ctx,
        &mut t,
        vec![Event::PointerMoved(at(shown)), button(at(shown), true)],
        0.024,
    );
    let moved = center(
        &ctx,
        &mut t,
        vec![Event::PointerMoved(at(shown - 72.))],
        0.032,
    );
    assert!(
        (moved - shown + 72.).abs() < 0.5,
        "{shown} -> {on_grab} -> {moved}"
    );
    assert!((on_grab - shown).abs() < 0.5);
}

#[test]
fn swapping_layouts_during_a_drag_never_reuses_a_stale_capture() {
    let ctx = context();
    let mut t = pair();
    let x = center(&ctx, &mut t, vec![], 0.);
    center(
        &ctx,
        &mut t,
        vec![Event::PointerMoved(at(x)), button(at(x), true)],
        0.01,
    );
    t.add_space("other".into(), Some(Node::tile(3)), Some(3));
    geometry(
        &ctx,
        &mut t,
        800.,
        vec![
            Event::PointerMoved(at(x + 150.)),
            button(at(x + 150.), false),
        ],
        0.02,
    );
    t.switch(0);
    let returned = center(&ctx, &mut t, vec![Event::PointerMoved(at(x + 160.))], 0.03);
    assert!(
        (returned - x).abs() < 0.1,
        "stale resize moved {x} to {returned}"
    );
}

#[test]
fn narrow_horizontal_divider_near_a_junction_only_resizes_its_own_split() {
    let ctx = Context::default();
    let look = Look {
        gap: *theme::GAP.start(),
        reduce_motion: true,
        ..Default::default()
    };
    theme::apply(&ctx, look, Palette::new(false, look.accent));
    let mut t = Tiles::new([(
        Node::split(
            Axis::Across,
            0.5,
            Node::tile(1),
            Node::split(Axis::Down, 0.5, Node::tile(2), Node::tile(3)),
        ),
        1,
    )]);
    let edges = |items: Vec<(u8, Rect)>| {
        let rect = |n| items.iter().find(|v| v.0 == n).unwrap().1;
        (rect(1).right(), rect(2).bottom())
    };
    let (x, y) = edges(geometry(&ctx, &mut t, 800., vec![], 0.));
    // Geometry reports the panel body. Its bottom inset is symmetric
    // with its left inset for a flush card.
    let from = pos2(x + 21., y + look.border + look.gap * 0.5);
    let to = from + vec2(90., 14.);
    geometry(
        &ctx,
        &mut t,
        800.,
        vec![Event::PointerMoved(from), button(from, true)],
        0.01,
    );
    let (new_x, new_y) = edges(geometry(
        &ctx,
        &mut t,
        800.,
        vec![Event::PointerMoved(to), button(to, false)],
        0.02,
    ));
    assert!((new_x - x).abs() < 0.01);
    assert!((new_y - y - 14.).abs() < 0.1, "{y} -> {new_y}");
    let after = edges(geometry(
        &ctx,
        &mut t,
        800.,
        vec![Event::PointerMoved(from)],
        0.03,
    ));
    assert!((after.1 - new_y).abs() < 0.01);
}
