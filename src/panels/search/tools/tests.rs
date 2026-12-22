use super::*;
use crate::{
    app::{events::Monitor, navigation::PanelFocus, sharing::Sharing},
    browser::Model,
    i18n::EN,
};
use egui::{Context, Event, Key, Modifiers, Pos2, RawInput, Rect, vec2};

#[test]
fn keyboard_and_pointer_target_the_same_clause_in_wide_and_compact_toolbars() {
    for width in [305., 940.] {
        let ctx = Context::default();
        let look = theme::Look {
            reduce_motion: true,
            ..Default::default()
        };
        theme::apply(&ctx, look, theme::Palette::new(false, look.accent));
        let monitor = Monitor::default();
        let sharing = Sharing::new();
        let mut model = Model::default();
        model.filter.state.advanced = "ext:mov;mp4 size:>500mb dm:last7d !hidden:".into();
        let first = chips(&model.filter.state, &EN).items[0].0;
        let draw = |slot: u8, activate: bool, events: Vec<Event>| {
            let mut focus = PanelFocus::default();
            focus.active_panel = Some(Panel::Search);
            focus.search = SearchFocus::Filter(slot);
            focus.activate = activate;
            let view = View {
                focus,
                ..View::for_test(&model, &sharing, &monitor, &EN)
            };
            let mut out = vec![];
            drop(ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 385.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let edge = ui.max_rect().right();
                        let res = ui.scope(|ui| show(&view, ui, &mut out));
                        assert!(
                            res.response.rect.right() <= edge + 1.,
                            "width {width} bounds {:?}",
                            res.response.rect
                        );
                    });
                },
            ));
            out
        };
        assert!(draw(0, false, vec![]).is_empty());
        let last = last_filter_slot(&ctx);
        let initial = if width < 400. { last - 2 } else { last - 4 };
        let open = draw(initial, true, vec![]);
        assert!(
            matches!(&open[..],[Op::Search(op)] if matches!(op.as_ref(),Action::EditAdvanced(id) if *id==first))
        );
        check_pointer(&ctx, first, draw);
        let delete = Event::Key {
            key: Key::Backspace,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let change = draw(initial, false, vec![delete]);
        assert!(
            matches!(&change[..],[Op::Search(op)] if matches!(op.as_ref(),Action::DeleteAdvanced(id) if *id==first))
        );
        let clear = draw(last, true, vec![]);
        assert!(
            matches!(&clear[..],[Op::Search(op)] if matches!(op.as_ref(),Action::ClearAdvanced))
        );
        let more = draw(last - 1, true, vec![]);
        assert!(matches!(
            &more[..],
            [Op::Run(Command::SearchTool(Tool::Advanced))]
        ));
    }
}

fn check_pointer(ctx: &Context, first: u64, draw: impl Fn(u8, bool, Vec<Event>) -> Vec<Op>) {
    let rect = ctx
        .data(|d| d.get_temp::<Rect>(egui::Id::new(("chip-rect", first))))
        .unwrap();
    let click = |pos: Pos2| {
        let button = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        drop(draw(0, false, vec![Event::PointerMoved(pos), button(true)]));
        draw(0, false, vec![button(false)])
    };
    let open = click(rect.left_center() + vec2(10., 0.));
    assert!(
        matches!(&open[..],[Op::Search(op)] if matches!(op.as_ref(),Action::EditAdvanced(id) if *id==first))
    );
    let remove = click(rect.right_center() - vec2(12., 0.));
    assert!(
        matches!(&remove[..],[Op::Search(op)] if matches!(op.as_ref(),Action::DeleteAdvanced(id) if *id==first))
    );
}

#[test]
fn filter_popup_starts_at_the_matched_expression_and_can_reach_settings_by_keyboard() {
    use crate::unified::Library;
    let ctx = Context::default();
    let look = theme::Look {
        reduce_motion: true,
        ..theme::Look::default()
    };
    theme::apply(&ctx, look, theme::Palette::new(false, look.accent));
    let monitor = Monitor::default();
    let sharing = Sharing::new();
    let library = Library::default();
    let mut model = Model::default();
    model.filter.state.advanced = library
        .definition(FilterId::Images)
        .unwrap()
        .expression
        .clone();
    let draw = |open: bool, key: Option<Key>| {
        let mut view = View {
            library: Some(&library),
            ..View::for_test(&model, &sharing, &monitor, &EN)
        };
        view.focus.active_panel = Some(Panel::Search);
        view.focus.search = SearchFocus::Filter(6);
        view.focus.activate = open;
        let mut ops = Vec::new();
        let events = key
            .into_iter()
            .flat_map(|key| {
                [true, false].map(|pressed| Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                })
            })
            .collect();
        drop(ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(630., 380.))),
                events,
                ..Default::default()
            },
            |ctx| {
                ops.clear();
                egui::CentralPanel::default().show(ctx, |ui| show(&view, ui, &mut ops));
            },
        ));
        ops
    };
    assert!(draw(false, None).is_empty());
    assert!(draw(true, None).is_empty());
    assert!(egui::Popup::is_any_open(&ctx));
    assert!(draw(false, Some(Key::ArrowDown)).is_empty());
    let ops = draw(false, Some(Key::Enter));
    assert!(
        matches!(ops.as_slice(), [Op::Search(a)] if matches!(a.as_ref(),Action::Filter(FilterId::Audio)))
    );
    assert!(!egui::Popup::is_any_open(&ctx));
    assert!(draw(true, None).is_empty());
    assert!(draw(false, Some(Key::End)).is_empty());
    let ops = draw(false, Some(Key::Enter));
    assert!(matches!(
        ops.as_slice(),
        [Op::Run(Command::SearchTool(Tool::Filters))]
    ));
}
