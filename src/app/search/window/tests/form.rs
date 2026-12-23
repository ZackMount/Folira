use super::super::Focus;
use super::*;
use ui_kit::components as c;

fn filter(width: f32, height: f32, text_size: f32) -> Harness {
    let mut h = Harness::new();
    h.width = width;
    h.height = height;
    let look = Look {
        text_size,
        reduce_motion: true,
        ..Look::default()
    };
    theme::apply(&h.ctx, look, Palette::new(false, look.accent));
    h.win.show_page(Tool::Filters, &h.model, &h.library, &EN);
    h.win
        .start(Draft::Filter(None), "Reports".into(), String::new());
    h
}
fn label(h: &Harness, out: &egui::FullOutput, text: &str) -> Rect {
    let bounds = ui_kit::text::frame_text_bounds(&h.ctx, &out.shapes, text);
    assert_eq!(bounds.len(), 1, "{text} in {} x {}", h.width, h.height);
    bounds[0]
}
fn focused_field(h: &Harness) -> Rect {
    let id = h.ctx.memory(egui::Memory::focused).expect("active editor");
    c::text_input_frame_rect(&h.ctx, id).expect("field frame")
}

#[test]
fn form_starts_below_its_heading_and_actions_do_not_scroll_with_the_expression() {
    for &locale in Locale::ALL {
        let s = locale.strings();
        for (w, height, pts) in [(624., 396., 18.), (764., 500., 13.), (1050., 810., 14.)] {
            let mut h = filter(w, height, pts);
            let (_, first) = h.render(s, vec![], None);
            let heading = label(&h, &first, s.new_filter);
            let name = label(&h, &first, s.name);
            let gap = name.top() - heading.bottom();
            assert!((0. ..40.).contains(&gap), "{} {gap}", locale.code());
            let field = focused_field(&h);
            assert!((name.left() - field.left()).abs() < 4.);
            let save = label(&h, &first, s.save_item);
            let cancel = label(&h, &first, s.cancel);
            assert!(save.bottom() > height - 44. && save.bottom() < height - 8.);
            assert!((save.center().y - cancel.center().y).abs() <= 1.);
            assert!(cancel.right() < save.left());
            assert!((field.right() - save.right()).abs() < 16.);
            let title = label(&h, &first, s.query_expression);
            if let Some(visual) =
                ui_kit::text::frame_text_bounds(&h.ctx, &first.shapes, s.adv_edit).first()
            {
                assert!(
                    (title.center().y - visual.center().y).abs() <= 2.0,
                    "{title:?} {visual:?}"
                );
            }
            h.frame(s, tap(Key::Tab));
            let query = focused_field(&h);
            assert!(query.top() > field.bottom());
            assert!(
                (query.left() - field.left()).abs() <= 0.5
                    && (query.right() - field.right()).abs() <= 0.5
            );
            h.win.expr = "ext:pdf size:>100mb ".repeat(180);
            let (_, long) = h.render(
                s,
                vec![
                    Event::PointerMoved(query.center()),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0., -850.),
                        modifiers: Modifiers::NONE,
                    },
                ],
                None,
            );
            assert_eq!(label(&h, &long, s.save_item), save);
            assert_eq!(label(&h, &long, s.cancel), cancel);
        }
    }
}

#[test]
fn empty_filter_tabs_from_expression_to_visual_editor() {
    let mut h = filter(764., 500., 13.);
    h.frame(&EN, vec![]);
    h.frame(&EN, tap(Key::Tab));
    assert_eq!(h.win.focus, Focus::Expression);
    h.frame(&EN, tap(Key::Tab));
    assert_eq!(h.win.focus, Focus::Visual);
    assert!(h.frame(&EN, tap(Key::Enter)).is_none());
    assert!(matches!(
        h.win.visual,
        Some(crate::app::search::advanced::Request::Filter(id, ref expr))
            if id == h.win.draft_id && expr.is_empty()
    ));
}

#[test]
fn ime_enter_does_not_submit_an_expression() {
    let mut h = filter(764., 500., 13.);
    h.win.expr = "report".into();
    h.frame(&EN, vec![]);
    h.frame(&EN, tap(Key::Tab));
    h.frame(
        &EN,
        vec![Event::Ime(egui::ImeEvent::Preedit("报告".to_owned()))],
    );
    assert!(h.frame(&EN, tap(Key::Enter)).is_none());
    assert!(h.win.draft.is_some());
}

#[test]
fn completion_appears_after_typing_and_passes_to_the_visual_editor() {
    let mut h = filter(764., 500., 13.);
    h.frame(&EN, vec![]);
    let (_, empty) = h.render(&EN, tap(Key::Tab), None);
    for text in ["ext:pdf", "size:>1gb", "dm:last7d", "pdf"] {
        assert_eq!(
            ui_kit::text::frame_text_bounds(&h.ctx, &empty.shapes, text),
            Vec::<Rect>::new(),
            "{text}"
        );
    }
    h.frame(&EN, vec![Event::Text("报告 ext:p".into())]);
    let (_, out) = h.render(&EN, vec![], None);
    let click = |h: &mut Harness, pos: Pos2| {
        let press = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        h.frame(&EN, vec![Event::PointerMoved(pos)]);
        h.frame(&EN, vec![press(true)]);
        assert!(h.frame(&EN, vec![press(false)]).is_none());
    };
    let completion = label(&h, &out, "pdf").center();
    click(&mut h, completion);
    assert_eq!(h.win.expr, "报告 ext:pdf");
    h.frame(&EN, vec![Event::Text(" dm:today".into())]);
    assert_eq!(h.win.expr, "报告 ext:pdf dm:today");
    let (_, out) = h.render(&EN, vec![], None);
    let visual = label(&h, &out, EN.adv_edit).center();
    click(&mut h, visual);
    assert!(matches!(
        h.win.visual,
        Some(crate::app::search::advanced::Request::Filter(id, ref expr))
            if id == h.win.draft_id && expr == "报告 ext:pdf dm:today"
    ));
}
