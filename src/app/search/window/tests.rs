use super::{Change, Draft, Edit, FilterId, Model, Page, Tool, Window};
use crate::{
    app::search::ExportKind,
    i18n::{EN, Locale, Strings},
    unified::{Library, SearchState, Store},
};
use egui::{Context, Event, Key, Modifiers, Pos2, RawInput, Rect, vec2};
use ui_kit::theme::{self, Accent, Look, Palette};
mod form;

fn key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

fn tap(keycode: Key) -> Vec<Event> {
    let mut release = key(keycode);
    if let Event::Key { pressed, .. } = &mut release {
        *pressed = false;
    }
    vec![key(keycode), release]
}

struct Harness {
    ctx: Context,
    model: Model,
    library: Library,
    win: Window,
    width: f32,
    height: f32,
}

impl Harness {
    fn new() -> Self {
        let ctx = Context::default();
        theme::apply(&ctx, Look::default(), Palette::new(true, Accent::Aurora));
        let mut model = Model::default();
        model.filter.state.text = "Aurora".into();
        Self {
            ctx,
            model,
            library: Library::default(),
            win: Window::default(),
            width: 468.,
            height: 436.,
        }
    }
    fn frame(&mut self, s: &Strings, events: Vec<Event>) -> Option<Change> {
        self.render(s, events, None).0
    }

    fn render(
        &mut self,
        s: &Strings,
        events: Vec<Event>,
        time: Option<f64>,
    ) -> (Option<Change>, egui::FullOutput) {
        let mut change = None;
        let mut open = true;
        let width = self.width;
        let output = self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, self.height))),
                events,
                time,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let max = ui.max_rect().right();
                    let response = ui.scope(|ui| {
                        change = self.win.body(ui, &self.library, &self.model, s, &mut open);
                    });
                    assert!(
                        response.response.rect.right() <= max + 1.,
                        "page {:?} right {} beyond {max}",
                        self.win.page,
                        response.response.rect.right()
                    );
                });
            },
        );
        assert_ne!(output.shapes.len(), 0);
        (change, output)
    }
}

#[test]
fn tall_library_starts_at_its_measured_height_and_forgets_previous_pages() {
    for &locale in Locale::ALL {
        for (text_size, system_font) in [(13., true), (18., true), (18., false)] {
            let mut h = Harness::new();
            h.width = 748.;
            let look = Look {
                text_size,
                system_font,
                ..Look::default()
            };
            theme::apply(&h.ctx, look, Palette::new(false, look.accent));
            for tool in [Tool::Filters, Tool::Bookmarks, Tool::History, Tool::Filters] {
                h.win
                    .show_page(tool, &h.model, &h.library, locale.strings());
                let proposed = h.win.target_height(&h.ctx, &h.library);
                assert!(h.frame(locale.strings(), Vec::new()).is_none());
                let laid_out = h.win.target_height(&h.ctx, &h.library);
                assert_eq!(
                    proposed,
                    laid_out,
                    "{} {text_size} {:?}",
                    locale.code(),
                    h.win.page
                );
                if h.win.page == Page::Filters && text_size > 17. {
                    assert!(laid_out.is_some());
                }
            }
        }
    }
}

#[test]
fn library_pages_fit_all_locales_at_minimum_and_large_window_sizes() {
    let mut h = Harness::new();
    for locale in Locale::ALL {
        for width in [444., 628., 780.] {
            h.width = width;
            let strings = locale.strings();
            for tool in [
                Tool::History,
                Tool::Filters,
                Tool::Bookmarks,
                Tool::Save,
                Tool::Export,
            ] {
                h.win.show_page(tool, &h.model, &h.library, strings);
                assert!(h.frame(strings, vec![]).is_none());
            }
            for kind in [
                ExportKind::Folder,
                ExportKind::Selection,
                ExportKind::Extensions,
            ] {
                h.win.kind = kind;
                assert!(h.frame(strings, vec![]).is_none());
            }
            h.win.switch(Page::Filters);
            h.win
                .start(Draft::Filter(None), "Disk Images".into(), "ext:".into());
            assert!(h.frame(strings, vec![]).is_none());
        }
    }
}

#[test]
fn arrows_enter_and_escape_apply_the_current_row_and_leave_edits_isolated() {
    let mut h = Harness::new();
    h.win.show_page(Tool::Filters, &h.model, &h.library, &EN);
    assert!(h.frame(&EN, vec![]).is_none());
    assert!(h.frame(&EN, tap(Key::ArrowDown)).is_none());
    let Some(Change::Apply(state)) = h.frame(&EN, tap(Key::Enter)) else {
        panic!("apply")
    };
    assert_eq!(state.filter.unwrap().id, FilterId::Applications);
    assert_eq!(state.text, "Aurora");
    h.win
        .start(Draft::Filter(None), "Disk images".into(), "ext:".into());
    assert!(h.frame(&EN, tap(Key::Enter)).is_none());
    assert!(h.frame(&EN, tap(Key::Escape)).is_none());
    assert!(h.win.draft.is_none());
    h.win.start(
        Draft::Filter(None),
        "Disk images".into(),
        "ext:dmg;iso".into(),
    );
    assert!(matches!(
        h.frame(&EN, tap(Key::Enter)),
        Some(Change::Edit(Edit::CreateFilter { .. }))
    ));
    assert!(h.model.filter.state.filter.is_none());
}

#[test]
fn saved_rows_restore_complete_queries_without_adding_history() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = Store::open(tmp.path());
    let mut saved = SearchState {
        text: "report | résumé".into(),
        sort: fs_query::SearchSort::Relevance,
        ..SearchState::default()
    };
    store
        .data()
        .activate(&mut saved, FilterId::Documents)
        .unwrap();
    store.apply(Edit::Record(saved.clone())).unwrap();
    store
        .apply(Edit::CreateBookmark {
            name: "Studio".into(),
            state: saved.clone(),
        })
        .unwrap();
    let mut h = Harness::new();
    h.library = Store::open(tmp.path()).data().clone();
    for tool in [Tool::Bookmarks, Tool::History] {
        h.win.show_page(tool, &h.model, &h.library, &EN);
        assert!(h.frame(&EN, vec![]).is_none());
        let Some(Change::Apply(state)) = h.frame(&EN, tap(Key::Enter)) else {
            panic!("saved state")
        };
        assert_eq!(state, saved);
    }
    assert_eq!(h.library.history().len(), 1);
}

#[test]
fn keyboard_focus_moves_from_one_full_row_to_one_action_without_stacking_borders() {
    for dark in [false, true] {
        let mut h = Harness::new();
        h.width = 760.;
        let p = Palette::new(dark, Accent::Monochrome);
        theme::apply(
            &h.ctx,
            Look {
                reduce_motion: true,
                ..Look::default()
            },
            p,
        );
        let s = Locale::by_code("zh-CN").unwrap().strings();
        h.win.show_page(Tool::Filters, &h.model, &h.library, s);
        h.frame(s, vec![]);
        h.frame(s, vec![key(Key::ArrowDown)]);
        let (_, row) = h.render(s, vec![key(Key::ArrowDown)], None);
        let outlines = |out: &egui::FullOutput| {
            out.shapes
                .iter()
                .filter_map(|item| {
                    let egui::Shape::Rect(r) = &item.shape else {
                        return None;
                    };
                    let is_row = r.rect.width() > 200.
                        && (35. ..60.).contains(&r.rect.height())
                        && r.stroke.width >= 1.2;
                    let is_control =
                        (r.stroke.width - 2.).abs() < 0.01 && r.stroke.color == p.accent[0];
                    if is_row || is_control {
                        assert!(item.clip_rect.contains_rect(r.rect));
                        Some(r.rect)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        };
        let selection = outlines(&row);
        assert_eq!(selection.len(), 1, "{selection:?}");
        assert!(selection[0].width() > 400.);
        for slot in [
            super::Focus::Edit,
            super::Focus::MoveUp,
            super::Focus::MoveDown,
            super::Focus::Delete,
        ] {
            let (_, action) = h.render(s, vec![key(Key::Tab)], None);
            assert_eq!(h.win.focus, slot);
            let focus = outlines(&action);
            assert_eq!(focus.len(), 1, "{slot:?} {focus:?}");
            assert!(focus[0].width() < 48. && selection[0].contains(focus[0].center()));
        }
        let (_, back) = h.render(s, vec![key(Key::ArrowUp)], None);
        assert_eq!(outlines(&back), selection);
    }
}

#[test]
fn library_sidebar_switches_pages_with_motion_and_unclipped_focus() {
    for reduce_motion in [false, true] {
        let mut h = Harness::new();
        h.width = 620.;
        let look = Look {
            reduce_motion,
            ..Look::default()
        };
        let palette = Palette::new(false, Accent::Monochrome);
        theme::apply(&h.ctx, look, palette);
        h.win.show_page(Tool::Filters, &h.model, &h.library, &EN);
        h.render(&EN, vec![], Some(1.));
        let (_, focused) = h.render(&EN, vec![key(Key::ArrowLeft)], Some(1.1));
        let ring = focused
            .shapes
            .iter()
            .find(|item| {
                matches!(&item.shape, egui::Shape::Rect(r)
                if r.stroke.color == palette.accent[0]
                    && (r.stroke.width - 2.).abs() < 0.01
                    && r.rect.left() < 40.)
            })
            .expect("sidebar focus ring");
        if let egui::Shape::Rect(r) = &ring.shape {
            assert!(ring.clip_rect.contains_rect(r.rect.expand(1.)));
        }
        let (_, transition) = h.render(&EN, vec![key(Key::ArrowDown)], Some(1.12));
        assert_eq!(h.win.page, Page::History);
        let (_, settled) = h.render(&EN, vec![], Some(2.));
        let outgoing = transition.shapes.len().saturating_sub(settled.shapes.len());
        if reduce_motion {
            assert_eq!(outgoing, 0);
        } else {
            assert!(outgoing > 20, "previous page should slide out");
        }
        h.render(&EN, vec![key(Key::ArrowUp)], Some(2.2));
        assert_eq!(h.win.page, Page::Filters);
        h.render(&EN, vec![key(Key::ArrowRight)], Some(2.3));
        h.render(&EN, vec![key(Key::ArrowDown)], Some(2.4));
        assert_eq!(h.win.cursor, 1);
    }
}

fn shift_tab() -> Event {
    let mut event = key(Key::Tab);
    if let Event::Key { modifiers, .. } = &mut event {
        *modifiers = Modifiers::SHIFT;
    }
    event
}
#[test]
fn keyboard_traverses_empty_pages_toolbar_and_editor_without_losing_arrows() {
    use super::Focus;
    let mut h = Harness::new();
    h.win.show_page(Tool::History, &h.model, &h.library, &EN);
    h.frame(&EN, vec![]);
    assert_eq!(h.win.focus, Focus::Record);
    assert!(matches!(
        h.frame(&EN, vec![key(Key::Space)]),
        Some(Change::Edit(Edit::History { enabled: false, .. }))
    ));
    h.frame(&EN, vec![shift_tab()]);
    assert_eq!(h.win.focus, Focus::Sidebar);
    h.frame(&EN, vec![key(Key::ArrowUp)]);
    assert_eq!(h.win.page, Page::Filters);
    h.frame(&EN, vec![key(Key::Tab)]);
    assert_eq!(h.win.focus, Focus::Add);
    h.frame(&EN, vec![key(Key::Enter)]);
    assert!(h.win.draft.is_some());
    h.frame(&EN, vec![]);
    h.frame(&EN, vec![Event::Text("Audio".into())]);
    h.frame(&EN, vec![key(Key::Tab)]);
    h.frame(&EN, vec![Event::Text("ext:wav".into())]);
    assert_eq!(h.win.name, "Audio");
    assert_eq!(h.win.expr, "ext:wav");
    h.frame(&EN, vec![key(Key::ArrowLeft)]);
    assert_eq!(h.win.focus, Focus::Expression);
    assert!(
        h.frame(
            &EN,
            vec![
                Event::Ime(egui::ImeEvent::Preedit("声".into())),
                key(Key::Enter)
            ]
        )
        .is_none()
    );
    h.frame(&EN, vec![Event::Ime(egui::ImeEvent::Disabled)]);
    h.frame(&EN, vec![key(Key::Escape)]);
    assert!(h.win.draft.is_none());
    h.frame(&EN, vec![key(Key::End)]);
    assert_eq!(h.win.cursor, h.library.filters().len() - 1);
    h.frame(&EN, vec![key(Key::Home)]);
    assert_eq!(h.win.cursor, 0);
    h.frame(&EN, vec![key(Key::PageDown)]);
    assert!(h.win.cursor > 0);
}

#[test]
fn delete_is_confirmed_and_sidebar_enter_does_not_apply_a_row() {
    use super::Focus;
    let tmp = tempfile::tempdir().unwrap();
    let mut store = Store::open(tmp.path());
    let mut h = Harness::new();
    store
        .apply(Edit::Record(h.model.filter.state.clone()))
        .unwrap();
    h.library = store.data().clone();
    h.win.show_page(Tool::History, &h.model, &h.library, &EN);
    h.frame(&EN, vec![key(Key::ArrowLeft)]);
    assert!(h.frame(&EN, vec![key(Key::Enter)]).is_none());
    assert_eq!(h.win.focus, Focus::Content);
    assert!(h.frame(&EN, vec![key(Key::Backspace)]).is_none());
    assert!(h.win.confirm.is_some());
    h.frame(&EN, vec![key(Key::Escape)]);
    assert!(h.win.confirm.is_none());
    h.frame(&EN, vec![key(Key::Delete)]);
    // The Enter which focused the list is still held in this synthetic input sequence.
    assert!(h.frame(&EN, vec![key(Key::Enter)]).is_none());
    let mut release = key(Key::Enter);
    if let Event::Key { pressed, .. } = &mut release {
        *pressed = false;
    }
    h.frame(&EN, vec![release]);
    assert!(matches!(
        h.frame(&EN, vec![key(Key::Enter)]),
        Some(Change::Edit(Edit::DeleteHistory(0)))
    ));
}

#[test]
fn export_keyboard_changes_source_and_toggles_visible_columns() {
    use super::Focus;
    let mut h = Harness::new();
    h.win.show_page(Tool::Export, &h.model, &h.library, &EN);
    h.frame(&EN, vec![]);
    assert_eq!(h.win.focus, Focus::Source);
    h.frame(&EN, vec![key(Key::ArrowRight)]);
    assert!(h.win.kind == ExportKind::Selection);
    h.frame(&EN, vec![key(Key::ArrowRight)]);
    assert!(h.win.kind == ExportKind::Folder);
    h.frame(&EN, vec![key(Key::Tab)]);
    assert_eq!(h.win.focus, Focus::Recursive);
    h.frame(&EN, vec![key(Key::Space)]);
    assert!(!h.win.recursive);
    h.frame(&EN, vec![key(Key::Tab)]);
    h.frame(&EN, vec![key(Key::Enter)]);
    assert!(!h.win.fields[0]);
    h.frame(&EN, vec![shift_tab()]);
    assert_eq!(h.win.focus, Focus::Recursive);
}

#[test]
fn export_source_description_fades_on_change_and_snaps_when_reduced() {
    for reduced in [false, true] {
        let mut h = Harness::new();
        let look = Look {
            reduce_motion: reduced,
            ..Look::default()
        };
        theme::apply(&h.ctx, look, Palette::new(false, look.accent));
        h.width = 785.;
        h.win.show_page(Tool::Export, &h.model, &h.library, &EN);
        h.render(&EN, vec![], Some(1.));
        h.render(&EN, vec![], Some(1.6));
        h.win.kind = ExportKind::Selection;
        let (_, first) = h.render(&EN, vec![], Some(1.7));
        let (_, next) = h.render(&EN, vec![], Some(1.733));
        let (_, last) = h.render(&EN, vec![], Some(2.4));
        let (_, idle) = h.render(&EN, vec![], Some(3.));
        let animated = first.shapes.len().max(next.shapes.len()) > idle.shapes.len();
        assert_eq!(
            animated,
            !reduced,
            "source transition shapes: first {} next {} last {} idle {}",
            first.shapes.len(),
            next.shapes.len(),
            last.shapes.len(),
            idle.shapes.len()
        );
    }
}
#[test]
fn only_one_filter_is_reordered_for_a_single_key_press() {
    use super::Focus;
    let mut h = Harness::new();
    h.win.show_page(Tool::Filters, &h.model, &h.library, &EN);
    h.frame(&EN, vec![]);
    h.frame(&EN, vec![key(Key::ArrowDown)]);
    for _ in 0..3 {
        h.frame(&EN, vec![key(Key::ArrowRight)]);
    }
    assert_eq!(h.win.focus, Focus::MoveDown);
    assert!(matches!(
        h.frame(&EN, vec![key(Key::Enter)]),
        Some(Change::Edit(Edit::MoveFilter(FilterId::Applications, 2)))
    ));
    assert_eq!(h.win.cursor, 2);
}

mod changes;

#[test]
fn visual_edits_are_bound_to_the_original_library_draft_until_explicit_save() {
    use crate::unified::advanced::Draft as Visual;
    let mut h = Harness::new();
    h.win.propose_filter("ext:pdf", &h.library, &EN);
    assert!(h.win.busy());
    let id = h.win.draft_id;
    let start = SearchState {
        advanced: "ext:pdf".into(),
        ..Default::default()
    };
    let edited = Visual::filter("ext:pdf size:>3mb", &mut 1)
        .validate()
        .unwrap();
    assert!(h.win.draft_matches(id, &start));
    h.win.expr = "ext:mp4".into();
    assert!(!h.win.finish_visual(id, &start, &edited));
    assert_eq!(h.win.expr, "ext:mp4");
    h.win.propose_filter("ext:pdf", &h.library, &EN);
    assert!(!h.win.finish_visual(id, &start, &edited));
    assert!(h.win.finish_visual(h.win.draft_id, &start, &edited));
    assert_eq!(h.win.expr, edited.expression);
    assert!(
        h.library
            .filter_with_expression(&edited.expression)
            .is_none()
    );
    h.win.name = "PDF".into();
    h.frame(&EN, vec![]);
    let Some(Change::Edit(Edit::CreateFilter { expression, .. })) = h.frame(&EN, tap(Key::Enter))
    else {
        panic!()
    };
    assert_eq!(expression, "ext:pdf size:>3mb");
    let video = h
        .library
        .filters()
        .iter()
        .find(|f| f.id == FilterId::Videos)
        .unwrap();
    h.win.propose_filter(&video.expression, &h.library, &EN);
    assert!(matches!(
        h.win.draft,
        Some(Draft::Filter(Some(FilterId::Videos)))
    ));
    let old = SearchState {
        advanced: "size:>1mb".into(),
        ..Default::default()
    };
    h.win.propose_bookmark(&old, &h.library, &EN);
    let new = SearchState {
        advanced: "size:>9mb".into(),
        ..Default::default()
    };
    let changed = Visual::search(&new, &mut 1).validate().unwrap();
    assert!(h.win.finish_visual(h.win.draft_id, &old, &changed));
    h.frame(&EN, vec![]);
    let Some(Change::Edit(Edit::CreateBookmark { state, .. })) = h.frame(&EN, tap(Key::Enter))
    else {
        panic!()
    };
    assert_eq!(state, new);
    assert_eq!(h.library.bookmarks().len(), 0);
}

#[test]
fn holding_enter_in_an_editor_cannot_submit_the_draft_twice() {
    let mut h = Harness::new();
    h.win.show_page(Tool::Save, &h.model, &h.library, &EN);
    h.frame(&EN, vec![]);
    assert!(matches!(
        h.frame(&EN, vec![key(Key::Enter)]),
        Some(Change::Edit(Edit::CreateBookmark { .. }))
    ));
    for _ in 0..5 {
        assert!(h.frame(&EN, vec![key(Key::Enter)]).is_none());
    }
    let release = tap(Key::Enter).pop().unwrap();
    assert!(h.frame(&EN, vec![release]).is_none());
    assert!(matches!(
        h.frame(&EN, tap(Key::Enter)),
        Some(Change::Edit(Edit::CreateBookmark { .. }))
    ));
}

#[test]
fn all_bookmark_origins_paint_the_same_form_at_the_same_width() {
    for &locale in Locale::ALL {
        let s = locale.strings();
        for width in [452., 704.] {
            let frame = |origin| {
                let mut h = Harness::new();
                h.model.filter.state.advanced = "ext:mp4;mov;mkv size:>500mb dm:last7d".into();
                match origin {
                    super::EditOrigin::Shortcut => {
                        h.win.show_page(Tool::Save, &h.model, &h.library, s);
                    }
                    super::EditOrigin::Advanced => {
                        h.win.propose_bookmark(&h.model.filter.state, &h.library, s);
                    }
                    super::EditOrigin::Library => {
                        h.win.show_page(Tool::Bookmarks, &h.model, &h.library, s);
                        h.win.bookmark(&h.model.filter.state, &h.library, s);
                    }
                }
                let raw = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 520.))),
                    ..RawInput::default()
                };
                let out = h.ctx.run(raw, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        assert!(h.win.editor(ui, &h.library, &h.model, s).is_none());
                    });
                });
                let bounds = |label: &str| {
                    let boxes = ui_kit::text::frame_text_bounds(&h.ctx, &out.shapes, label);
                    assert_eq!(boxes.len(), 1, "{} {width} {label}", locale.code());
                    boxes[0]
                };
                let cancel = bounds(s.cancel);
                let save = bounds(s.save_item);
                assert!(cancel.right() < save.left());
                assert!((cancel.center().y - save.center().y).abs() <= 1.);
                [
                    bounds(s.name),
                    bounds(s.search),
                    bounds(s.adv_edit),
                    cancel,
                    save,
                ]
            };
            let normal = frame(super::EditOrigin::Library);
            assert_eq!(frame(super::EditOrigin::Shortcut), normal);
            assert_eq!(frame(super::EditOrigin::Advanced), normal);
        }
    }
}

#[test]
fn number_row_switches_library_pages_but_keeps_open_drafts_and_confirmations() {
    let mut h = Harness::new();
    let press = |key| {
        tap(key)
            .into_iter()
            .map(|mut event| {
                if let Event::Key { modifiers, .. } = &mut event {
                    *modifiers = Modifiers::COMMAND;
                }
                event
            })
            .collect::<Vec<_>>()
    };
    h.win.show_page(Tool::Bookmarks, &h.model, &h.library, &EN);
    for (key, page) in [
        (Key::Num2, Page::History),
        (Key::Num1, Page::Filters),
        (Key::Num3, Page::Bookmarks),
        (Key::Num4, Page::Export),
    ] {
        assert!(h.frame(&EN, press(key)).is_none());
        assert_eq!(h.win.page, page);
    }
    h.win.show_page(Tool::Save, &h.model, &h.library, &EN);
    let name = h.win.name.clone();
    assert!(h.frame(&EN, press(Key::Num1)).is_none());
    assert_eq!(h.win.name, name);
    assert!(h.win.draft.is_some());
    assert_eq!(h.win.page, Page::Bookmarks);
    h.win.show_page(Tool::Filters, &h.model, &h.library, &EN);
    h.frame(&EN, tap(Key::ArrowDown));
    h.frame(&EN, tap(Key::Delete));
    assert!(h.win.confirm.is_some());
    h.frame(&EN, press(Key::Num2));
    assert!(h.win.confirm.is_some());
    assert_eq!(h.win.page, Page::Filters);
}
