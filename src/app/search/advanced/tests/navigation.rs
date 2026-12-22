use super::*;
use crate::{
    app::search::advanced::{LibraryWindow, Request, Window, pages::Action},
    browser::Model,
    unified::{Edit as Operation, Library},
};

struct Flow {
    ctx: Context,
    window: Window,
    library: Library,
    model: Model,
    now: f64,
    words: Vec<String>,
    locale: Locale,
    size: egui::Vec2,
}

impl Flow {
    fn new(reduced: bool) -> Self {
        let ctx = Context::default();
        let look = Look {
            reduce_motion: reduced,
            ..Default::default()
        };
        theme::apply(&ctx, look, Palette::new(false, look.accent));
        let mut window = Window::default();
        window.start(Request::Search(SearchState::default(), None));
        window
            .editor
            .as_mut()
            .unwrap()
            .change(Edit::Source("ext:mp4;mov;mkv size:>500mb dm:last7d".into()));
        Self {
            ctx,
            window,
            library: Library::default(),
            model: Model::default(),
            now: 1.,
            words: vec![],
            locale: Locale::EN,
            size: vec2(692., 428.),
        }
    }
    fn frame(&mut self, events: Vec<Event>) -> Option<Action> {
        self.now += 1. / 120.;
        let mut out = None;
        ui_kit::text::begin_capture(&self.ctx);
        let result = self.ctx.run(
            egui::RawInput {
                time: Some(self.now),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        out = self.window.page(
                            ui,
                            self.locale.strings(),
                            &Locations::default(),
                            false,
                            &self.library,
                            &self.model,
                        );
                        assert!(
                            ui.min_rect().width() <= self.size.x + 1.,
                            "{} {:?}",
                            self.locale.code(),
                            ui.min_rect()
                        );
                    });
            },
        );
        assert!(
            result.shapes.len() > 1,
            "expected page background and content"
        );
        self.words = ui_kit::text::take_captured(&self.ctx);
        out
    }
    fn settle(&mut self) {
        for _ in 0..60 {
            assert!(self.frame(vec![]).is_none());
        }
    }
    fn name(&mut self, bookmark: bool) {
        let editor = self.window.editor.as_ref().unwrap();
        let mut form = LibraryWindow::default();
        let valid = editor.preview.as_ref().unwrap();
        if bookmark {
            form.propose_bookmark(
                &editor.draft.applied(valid),
                &self.library,
                self.locale.strings(),
            );
        } else {
            form.propose_filter(&valid.expression, &self.library, self.locale.strings());
        }
        self.window.suspend(form);
    }

    fn open_save_menu(&mut self) -> Option<Action> {
        self.frame(vec![]);
        for _ in 0..3 {
            self.frame(key(Key::Tab, Modifiers::SHIFT));
            self.frame(vec![]);
        }
        assert!(self.frame(tap(Key::Enter)).is_none());
        self.frame(vec![]);
        assert!(egui::Popup::is_any_open(&self.ctx));
        self.frame(tap(Key::Enter))
    }
}

#[test]
fn cancel_from_naming_keeps_one_window_and_the_exact_draft() {
    for reduced in [true, false] {
        let mut f = Flow::new(reduced);
        let before = f.window.editor.as_ref().unwrap().draft.clone();
        assert!(matches!(
            f.open_save_menu(),
            Some(Action::Execute(Command::SaveFilter))
        ));
        assert!(!egui::Popup::is_any_open(&f.ctx));
        f.name(false);
        f.settle();
        assert!(f.window.open && f.window.editor.is_none());
        assert!(f.words.contains(&EN.adv_save_filter.to_string()));
        assert!(matches!(f.frame(tap(Key::Escape)), Some(Action::Back)));
        f.window.resume();
        f.settle();
        let editor = f.window.editor.as_ref().unwrap();
        assert_eq!(editor.draft, before);
        assert!(editor.can_undo());
        assert!(f.window.open && f.window.saving.is_none());
        assert!(!egui::Popup::is_any_open(&f.ctx));
        assert!(!f.words.contains(&EN.adv_save_filter.to_string()));
        assert!(matches!(
            f.frame(key(Key::Enter, Modifiers::COMMAND)),
            Some(Action::Execute(Command::Apply))
        ));
    }
}

#[test]
fn nested_visual_edits_return_to_the_name_form_and_change_only_the_new_filter() {
    let mut f = Flow::new(false);
    let original = f.window.editor.as_ref().unwrap().draft.clone();
    assert!(matches!(
        f.open_save_menu(),
        Some(Action::Execute(Command::SaveFilter))
    ));
    f.name(false);
    f.settle();
    f.frame(vec![Event::Text("Movies".into())]);
    f.frame(tap(Key::Tab));
    f.frame(tap(Key::Tab));
    let Some(Action::Visual(request)) = f.frame(tap(Key::Enter)) else {
        panic!("open visual editor")
    };
    f.window.start(request);
    f.settle();
    let form = &mut f.window.saving.as_mut().unwrap().form;
    let visual = f.window.editor.as_mut().unwrap();
    let Destination::Library(id) = visual.dest else {
        panic!()
    };
    assert!(form.draft_matches(id, &visual.start));
    visual.change(Edit::Source("ext:mp4 size:>15mb".into()));
    assert!(form.finish_visual(id, &visual.start, visual.preview.as_ref().unwrap()));
    f.window.editor = None;
    f.settle();
    let Some(Action::Save(Operation::CreateFilter { name, expression })) = f.frame(tap(Key::Enter))
    else {
        panic!("no save")
    };
    assert_eq!(name, "Movies");
    assert_eq!(expression, "ext:mp4 size:>15mb");
    f.window.resume();
    f.settle();
    assert_eq!(f.window.editor.as_ref().unwrap().draft, original);
}

#[test]
fn bookmark_save_preserves_sort_and_does_not_submit_the_search() {
    let mut f = Flow::new(false);
    f.frame(vec![]);
    let expected = {
        let editor = f.window.editor.as_ref().unwrap();
        editor.draft.applied(editor.preview.as_ref().unwrap())
    };
    f.name(true);
    f.settle();
    let Some(Action::Save(Operation::CreateBookmark { state, name })) = f.frame(tap(Key::Enter))
    else {
        panic!("bookmark not saved")
    };
    assert_ne!(name, "");
    assert_eq!(state, expected);
    assert_ne!(f.model.filter.state, state);
    f.window.resume();
    f.settle();
    assert!(f.window.open);
}

#[test]
fn interrupted_navigation_does_not_leak_focus_or_a_second_command() {
    let mut f = Flow::new(false);
    for _ in 0..4 {
        f.frame(vec![]);
        f.name(true);
        f.frame(vec![]);
        assert!(matches!(f.frame(tap(Key::Escape)), Some(Action::Back)));
        f.window.resume();
        assert!(f.frame(vec![]).is_none());
    }
    f.settle();
    assert!(f.window.open && f.window.saving.is_none());
    assert!(matches!(
        f.frame(tap(Key::Escape)),
        Some(Action::Execute(Command::Close))
    ));
}

#[test]
fn naming_pages_fit_all_locales_with_large_text_and_small_windows() {
    for locale in Locale::ALL {
        for bookmark in [false, true] {
            let mut f = Flow::new(true);
            f.locale = *locale;
            f.size = vec2(480., 334.);
            let look = Look {
                text_size: 18.,
                reduce_motion: true,
                ..Default::default()
            };
            theme::apply(&f.ctx, look, Palette::new(true, look.accent));
            f.name(bookmark);
            f.frame(vec![]);
            f.frame(vec![]);
            assert!(f.words.contains(&locale.strings().name.to_string()));
            assert!(matches!(f.frame(tap(Key::Escape)), Some(Action::Back)));
        }
    }
}

#[test]
fn a_duplicate_name_keeps_the_field_and_edited_expression_in_place() {
    let mut f = Flow::new(false);
    f.frame(vec![]);
    f.name(false);
    f.settle();
    f.frame(vec![Event::Text(EN.video.into())]);
    let input = f.ctx.memory(egui::Memory::focused).unwrap();
    let pos = c::text_input_frame_rect(&f.ctx, input).unwrap();
    assert!(f.frame(tap(Key::Enter)).is_none());
    f.settle();
    assert_eq!(f.ctx.memory(egui::Memory::focused), Some(input));
    assert_eq!(c::text_input_frame_rect(&f.ctx, input).unwrap(), pos);
    assert!(f.words.iter().any(|t| t == EN.library_name_taken));
    f.frame(vec![Event::Text(" 2026".into())]);
    f.settle();
    assert!(!f.words.iter().any(|t| t == EN.library_name_taken));
    let Some(Action::Save(Operation::CreateFilter { name, expression })) = f.frame(tap(Key::Enter))
    else {
        panic!("corrected name must save")
    };
    assert_eq!(name, format!("{} 2026", EN.video));
    assert_eq!(expression, "ext:mp4;mov;mkv size:>500mb dm:last7d");
}

#[test]
fn bookmark_summary_separates_scope_and_sort_from_the_conditions() {
    let f = Flow::new(false);
    let editor = f.window.editor.as_ref().unwrap();
    let mut state = editor.draft.applied(editor.preview.as_ref().unwrap());
    state.options.directories = Some(false);
    for locale in Locale::ALL {
        let words = locale.strings();
        state.sort = fs_query::SearchSort::Column(
            fs_index::sort::SortColumn::Modified,
            fs_index::sort::SortOrder::Desc,
        );
        let (scope, rules) = crate::app::search::bookmark_summary(&state, words);
        assert_eq!(
            scope,
            format!("{} · {} ↓", words.everywhere, words.modified)
        );
        assert!(rules.contains(words.filter_show_files));
        assert!(!rules.contains(words.everywhere));
        assert!(rules.contains("mp4") && rules.contains("500"));
        state.sort = fs_query::SearchSort::Relevance;
        assert!(
            crate::app::search::bookmark_summary(&state, words)
                .0
                .ends_with(words.sort_relevance)
        );
    }
}
