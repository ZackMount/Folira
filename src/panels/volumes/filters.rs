//! A live projection of Search Library, including the user's display order.
use super::{ControlSlots, Op, Panel, Space, Ui, View, c, palette, theme};
use crate::{
    app::search::{Action, filter_name},
    commands::{Command, SearchTool},
    unified::{Definition, FilterId},
};
use egui::{Align, Layout};
use ui_kit::{
    motion::Feedback,
    tokens::{Radius, TextRole},
};

fn group(f: &Definition) -> u8 {
    if f.is_custom() {
        2
    } else {
        u8::from(f.preset.is_some())
    }
}

fn activate(view: &View<'_>, ui: &Ui, slots: &mut ControlSlots, button: &egui::Response) -> bool {
    ui.is_enabled()
        && (view.control_slot(ui, Panel::Volumes, slots, button.rect, Radius::CONTROL)
            || button.clicked())
}

pub(super) fn show(view: &View<'_>, ui: &mut Ui, slots: &mut ControlSlots, out: &mut Vec<Op>) {
    let Some(library) = view.library else {
        return;
    };
    let s = view.strings;
    let state = &view.model.filter.state;
    let selected = library.selected(state);
    let active = selected.map(|f| f.id);
    let filters = library.filters();
    ui.spacing_mut().interact_size.y = theme::BUTTON;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::SM;
        let title_w = (ui.available_width() - theme::BUTTON - Space::SM).max(1.);
        ui.allocate_ui_with_layout(
            egui::vec2(title_w, theme::BUTTON),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_width(title_w);
                ui_kit::text::truncate_label_role(
                    ui,
                    s.presets,
                    TextRole::Body,
                    true,
                    palette(ui.ctx()).text,
                );
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let gear = c::icon_button(ui, c::Icon::Settings, s.manage_filters, false);
            if activate(view, ui, slots, &gear) {
                out.push(Op::Run(Command::SearchTool(SearchTool::Filters)));
            }
        });
    });
    // Interleaved custom orders are displayed verbatim without misleading headings.
    let grouped = filters.is_sorted_by_key(group);
    let width = ui.available_width();
    let size_id = ui.make_persistent_id("filter-width");
    let animate = ui.data_mut(|d| {
        std::mem::replace(d.get_temp_mut_or(size_id, width), width).to_bits() == width.to_bits()
    });
    c::animated_flow_height(ui, ui.make_persistent_id("filter-height"), animate, |ui| {
        c::animated_inline(ui, "filter-definitions", library.filter_revision(), |ui| {
            for section in filters.chunk_by(|a, b| !grouped || group(a) == group(b)) {
                if grouped {
                    match group(&section[0]) {
                        1 => {
                            c::small(ui, s.cleanup);
                        }
                        2 => {
                            c::small(ui, s.custom_filters);
                        }
                        _ => (),
                    }
                }
                let items = section
                    .iter()
                    .map(|f| (f.id, filter_name(f, s), active == Some(f.id)));
                c::filter_chip_flow(ui, items, |ui, i, rect, chip| {
                    let f = &section[i];
                    let clicked = chip.is_some_and(|chip| {
                        let tip = if f.expression.is_empty() {
                            s.no_type_constraint
                        } else {
                            &f.expression
                        };
                        c::tooltip_card(chip, 1, || {
                            (filter_name(f, s).into(), Some(tip.into()), Vec::new())
                        })
                        .clicked()
                    });
                    if ui.is_enabled()
                        && (view.control_slot(ui, Panel::Volumes, slots, rect, Radius::CONTROL)
                            || clicked)
                    {
                        out.push(Action::Filter(f.id).op());
                    }
                });
            }
        });
    });

    let preview = selected.filter(|f| f.id != FilterId::All);
    c::animated_rows(
        ui,
        "filter-summary",
        preview.iter().map(|_| ()),
        animate,
        |ui, _| {
            let f = preview.expect("visible definition");
            c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = egui::Vec2::splat(Space::XS);
                let height = ui.make_persistent_id("expression-height");
                c::animated_flow_height(ui, height, animate && ui.is_enabled(), |ui| {
                    c::animated_inline(ui, "filter-expression", f, |ui| {
                        summary(ui, view, slots, out, f);
                    });
                });
            });
        },
    );
}

fn summary(
    ui: &mut Ui,
    view: &View<'_>,
    slots: &mut ControlSlots,
    out: &mut Vec<Op>,
    f: &Definition,
) {
    let s = view.strings;
    let p = palette(ui.ctx());
    ui.horizontal(|ui| {
        let title_width = (ui.available_width() - 2. * (theme::BUTTON + Space::XS)).max(1.);
        ui.allocate_ui_with_layout(
            egui::vec2(title_width, theme::BUTTON),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_width(title_width);
                c::tooltip(
                    ui_kit::text::truncate_label_role(
                        ui,
                        filter_name(f, s),
                        TextRole::Caption,
                        true,
                        p.text,
                    ),
                    filter_name(f, s),
                );
            },
        );
        let id = ui.make_persistent_id(("copy-filter", f));
        let copied = ui
            .data(|d| d.get_temp::<Feedback>(id))
            .is_some_and(|feedback| feedback.active(ui.ctx()));
        let copy = c::copy_button(ui, id, copied, true, s.adv_copy, s.copied);
        if activate(view, ui, slots, &copy) {
            out.push(Action::CopyExpression(id, f.expression.clone()).op());
        }
        let edit = c::icon_button(ui, c::Icon::Edit, s.edit_item, false);
        if activate(view, ui, slots, &edit) {
            out.push(Action::EditFilter(f.id).op());
        }
    });
    ui_kit::text::wrap_label_role(ui, &f.expression, TextRole::MonoSmall, false, p.subtext);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{events::Monitor, sharing::Sharing},
        browser::Model,
        i18n::{EN, Locale},
        unified::{Edit, Store},
    };
    use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};

    fn pointer(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn all_definitions_are_keyboard_and_pointer_accessible_in_library_order() {
        let ctx = Context::default();
        let look = theme::Look {
            reduce_motion: true,
            ..Default::default()
        };
        theme::apply(&ctx, look, theme::Palette::new(false, look.accent));
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path());
        store
            .apply(Edit::CreateFilter {
                name: "在侧边栏里显示一个非常长的筛选器名字".into(),
                expression: "ext:pdf;rtf".into(),
            })
            .unwrap();
        let id = store.data().filters().last().unwrap().id;
        store.apply(Edit::MoveFilter(id, 1)).unwrap();
        let lib = store.data();
        let mut model = Model::default();
        model.filter.state.advanced = "ext:RTF;pdf".into();
        let monitor = Monitor::default();
        let sharing = Sharing::new();
        let draw = |width: f32, focus: Option<usize>, events: Vec<Event>, s| {
            let mut view = View {
                library: Some(lib),
                ..View::for_test(&model, &sharing, &monitor, s)
            };
            if let Some(index) = focus {
                view.focus.active_panel = Some(Panel::Volumes);
                view.focus.volumes = index;
                view.focus.activate = true;
            }
            let mut out = Vec::new();
            let mut slots = ControlSlots::default();
            drop(ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1600.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        slots.rects.clear();
                        out.clear();
                        show(&view, ui, &mut slots, &mut out);
                        for &rect in &slots.rects {
                            assert!(
                                ui.clip_rect()
                                    .contains_rect(rect.expand(theme::FOCUS_RING_BLEED)),
                                "{rect:?} {:?}",
                                ui.clip_rect()
                            );
                        }
                    });
                },
            ));
            (slots.rects, out)
        };
        for locale in Locale::ALL {
            let (rects, ops) = draw(186., None, vec![], locale.strings());
            assert!(ops.is_empty());
            assert_eq!(rects.len(), lib.filters().len() + 3);
            for (i, r) in rects.iter().enumerate() {
                assert!(!rects[..i].iter().any(|other| other.intersects(*r)));
            }
        }
        let (slots, ops) = draw(305., Some(0), vec![], &EN);
        assert!(matches!(
            ops.as_slice(),
            [Op::Run(Command::SearchTool(SearchTool::Filters))]
        ));
        for (i, f) in lib.filters().iter().enumerate() {
            let (rects, ops) = draw(305., Some(i + 1), vec![], &EN);
            assert_eq!(rects, slots);
            assert!(
                matches!(ops.as_slice(),[Op::Search(a)] if matches!(a.as_ref(),Action::Filter(next) if *next==f.id))
            );
        }
        let (_, copy) = draw(305., Some(slots.len() - 2), vec![], &EN);
        assert!(
            matches!(copy.as_slice(),[Op::Search(a)] if matches!(a.as_ref(),Action::CopyExpression(_,s) if s=="ext:pdf;rtf"))
        );
        let pos = slots.last().unwrap().center();
        draw(305., None, vec![Event::PointerMoved(pos)], &EN);
        draw(305., None, vec![pointer(pos, true)], &EN);
        let (_, edit) = draw(305., None, vec![pointer(pos, false)], &EN);
        assert!(
            matches!(edit.as_slice(),[Op::Search(a)] if matches!(a.as_ref(),Action::EditFilter(next) if *next==id))
        );
    }
    fn panel_at_scale(
        lib: &crate::unified::Library,
        scale: f32,
        width: f32,
        language: &'static str,
    ) -> impl FnMut(&Model, f32, Vec<Event>) -> (Vec<Rect>, Vec<Op>) {
        use crate::app::navigation::panel_control_slots_key;
        let monitor = Monitor::default();
        let sharing = Sharing::new();
        let ctx = Context::default();
        let look = theme::Look::default();
        theme::apply(&ctx, look, theme::Palette::new(false, look.accent));
        ui_kit::install_scroll_input(&ctx);

        let mut time = 0.;
        move |model: &Model, height: f32, events: Vec<Event>| {
            time += 1. / 120.;
            let view = View {
                library: Some(lib),
                ..View::for_test(
                    model,
                    &sharing,
                    &monitor,
                    Locale::by_code(language).unwrap().strings(),
                )
            };
            let mut raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
                time: Some(time),
                events,
                ..Default::default()
            };
            raw.viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            let mut ops = vec![];
            drop(ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ops.clear();
                    super::super::show(&view, ui, &mut ops);
                });
            }));
            let slots = ctx
                .data(|d| d.get_temp::<ControlSlots>(panel_control_slots_key(Panel::Volumes)))
                .unwrap()
                .rects;
            (slots, ops)
        }
    }

    #[test]
    fn pencil_hit_test_tracks_the_scrolled_card_at_display_scale() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path());
        store
            .apply(Edit::CreateFilter {
                name: "很长的自定义筛选名称 · Video-Projekte".into(),
                expression: "ext:mp4;mov;mkv size:>500mb dm:last7d".into(),
            })
            .unwrap();
        let lib = store.data();
        let filter = lib.filters().last().unwrap();

        for (scale, width, language) in [(1., 208., "en"), (1.5, 289., "de"), (2., 305., "zh-CN")] {
            let mut model = Model::default();
            let mut draw = panel_at_scale(lib, scale, width, language);
            let (base, _) = draw(&model, 550., vec![]);
            model.filter.state.advanced.clone_from(&filter.expression);
            // The revealed header must respond before the last few pixels of
            // the expression finish expanding. No invisible click on frame 0.
            assert_eq!(draw(&model, 550., vec![]).0.len(), base.len());
            for _ in 0..23 {
                draw(&model, 550., vec![]);
            }
            let (slots, _) = draw(&model, 550., vec![]);
            assert_eq!(slots.len(), base.len() + 2);
            let pos = slots.last().unwrap().center();
            let (_, ops) = draw(
                &model,
                550.,
                vec![
                    Event::PointerMoved(pos),
                    pointer(pos, true),
                    pointer(pos, false),
                ],
            );
            assert!(
                matches!(ops.as_slice(),[Op::Search(a)] if matches!(a.as_ref(),Action::EditFilter(id) if *id==filter.id))
            );
            for _ in 0..42 {
                draw(&model, 320., vec![]);
            }
            let hover = Pos2::new(width * 0.5, 165.);
            draw(
                &model,
                320.,
                vec![
                    Event::PointerMoved(hover),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0., -800.),
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
            let (scrolled, _) = draw(&model, 320., vec![]);
            let edit = *scrolled.last().unwrap();
            assert!(edit.top() <= slots.last().unwrap().top() + 0.5);
            assert!(edit.bottom() < 320.);
            let inside = edit.shrink(2.);
            for pos in [
                inside.center(),
                inside.left_top(),
                inside.right_top(),
                inside.right_bottom(),
                inside.left_bottom(),
            ] {
                let pos = ((pos.to_vec2() * scale).round() / scale).to_pos2();
                for same_pass in [true, false] {
                    let mut input = vec![Event::PointerMoved(pos), pointer(pos, true)];
                    if !same_pass {
                        assert!(draw(&model, 320., input).1.is_empty());
                        input = vec![Event::PointerMoved(pos)];
                    }
                    input.push(pointer(pos, false));
                    let (_, ops) = draw(&model, 320., input);
                    assert!(
                        matches!(ops.as_slice(),[Op::Search(a)] if matches!(a.as_ref(),Action::EditFilter(id) if *id==filter.id)),
                        "{language} {edit:?} {pos:?} same_pass={same_pass}"
                    );
                }
            }
            model.filter.state.advanced.clear();
            let (exiting, _) = draw(&model, 320., vec![]);
            assert_eq!(exiting.len(), base.len());
            let (_, ops) = draw(
                &model,
                320.,
                vec![pointer(edit.center(), true), pointer(edit.center(), false)],
            );
            assert!(ops.is_empty());
        }
    }
}
