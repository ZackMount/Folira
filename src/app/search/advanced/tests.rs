use super::{Command, Destination, Edit, Editor, Locations, SearchState};
use crate::{
    i18n::{EN, Locale},
    unified::advanced::{Draft, Field, Join, Op, Rule, Unit},
};
use egui::{Context, Event, Key, Modifiers, Pos2, Rect, vec2};
use ui_kit::{
    components as c,
    theme::{self, Look, Palette},
};

fn key(key: Key, modifiers: Modifiers) -> Vec<Event> {
    [true, false]
        .into_iter()
        .map(|pressed| Event::Key {
            key,
            modifiers,
            physical_key: Some(key),
            pressed,
            repeat: false,
        })
        .collect()
}
fn tap(keycode: Key) -> Vec<Event> {
    key(keycode, Modifiers::NONE)
}

struct TestWindow {
    ctx: Context,
    edit: Editor,
    size: egui::Vec2,
    time: f64,
    words: Vec<String>,
    frame_ink: Vec<egui::epaint::ClippedShape>,
    locale: Locale,
    stale: bool,
}
impl TestWindow {
    fn new(advanced: &str, reduce_motion: bool) -> Self {
        let ctx = Context::default();
        let look = Look {
            reduce_motion,
            ..Look::default()
        };
        theme::apply(&ctx, look, Palette::new(false, look.accent));
        let mut next = 1;
        let draft = Draft::search(
            &SearchState {
                advanced: advanced.to_owned(),
                ..Default::default()
            },
            &mut next,
        );
        Self {
            ctx,
            edit: Editor::new(draft, Destination::Search, next),
            size: vec2(690., 600.),
            time: 1.,
            words: vec![],
            frame_ink: vec![],
            locale: Locale::EN,
            stale: false,
        }
    }
    fn render(&mut self, events: Vec<Event>) -> Option<Command> {
        self.time += 1. / 60.;
        let mut out = None;
        ui_kit::text::begin_capture(&self.ctx);
        let result = self.ctx.run(
            egui::RawInput {
                time: Some(self.time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let child = ui.push_id("advanced", |ui| {
                            self.edit.show(
                                ui,
                                self.locale.strings(),
                                &Locations::default(),
                                self.stale,
                            )
                        });
                        assert!(
                            child.response.rect.width() <= self.size.x + 1.,
                            "{:?} {:?}",
                            child.response.rect,
                            self.size
                        );
                        out = child.inner;
                    });
            },
        );
        let (apply, clip) = self
            .ctx
            .data(|d| d.get_temp::<(Rect, Rect)>(egui::Id::new("advanced-apply-test")))
            .expect("fixed action");
        assert!(
            clip.contains_rect(apply.expand(theme::FOCUS_RING_BLEED)),
            "apply {apply:?} clip {clip:?} at {:?}",
            self.size
        );
        assert_ne!(result.shapes.len(), 0);
        self.frame_ink = result.shapes;
        self.words = ui_kit::text::take_captured(&self.ctx);
        out
    }
    fn label(&self, text: &str) -> Option<Rect> {
        let bounds = ui_kit::text::frame_text_bounds(&self.ctx, &self.frame_ink, text);
        assert!(bounds.len() <= 1, "repeated {text} at {bounds:?}");
        bounds.first().copied()
    }
    fn settle(&mut self) {
        for _ in 0..50 {
            self.render(vec![]);
        }
    }
    fn click(&mut self, pos: Pos2) -> Option<Command> {
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.render(vec![Event::PointerMoved(pos), button(true)]);
        self.render(vec![button(false)])
    }
    fn tab(&mut self) -> Option<egui::Response> {
        self.render(tap(Key::Tab));
        self.render(vec![]);
        let id = self.ctx.memory(egui::Memory::focused)?;
        self.ctx.read_response(id)
    }
    fn focus_text(&mut self, footer: bool) {
        for _ in 0..28 {
            if let Some(r) = self.tab()
                && c::is_text_input_id(&self.ctx, r.id)
                && (r.rect.top() > self.size.y - 145.) == footer
            {
                return;
            }
        }
        panic!("missing editable input");
    }
}

#[test]
fn expression_editing_preserves_focus_and_composition_then_applies_once() {
    let mut win = TestWindow::new("", true);
    win.render(vec![]);
    win.focus_text(true);
    let before = win.edit.draft.clone();
    let mut start = vec![
        Event::Ime(egui::ImeEvent::Enabled),
        Event::Ime(egui::ImeEvent::Preedit("项".into())),
    ];
    start.extend(tap(Key::Enter));
    assert_eq!(win.render(start), None);
    assert_eq!(win.edit.draft, before);
    win.render(vec![Event::Ime(egui::ImeEvent::Disabled)]);
    win.focus_text(true);
    win.render(key(Key::A, Modifiers::COMMAND));
    let q = "ext:mp4;mov;mkv size:>500mb dm:last7d";
    win.render(vec![Event::Paste(q.into())]);
    assert_eq!(win.edit.text, q);
    assert_eq!(win.edit.preview.as_ref().unwrap().state.advanced, q);
    assert_eq!(win.edit.draft.document.root.count(), 3);
    assert_eq!(win.render(tap(Key::Enter)), Some(Command::Apply));
    assert_eq!(win.render(vec![]), None);
    assert_eq!(win.render(tap(Key::Escape)), Some(Command::Close));
}

#[test]
fn add_remove_group_reversal_and_reduce_motion() {
    for reduced in [false, true] {
        let mut w = TestWindow::new("ext:pdf size:>3mb", reduced);
        w.render(vec![]);
        let root = w.edit.draft.document.root.id;
        let height = w.edit.natural;
        let id = w.edit.draft.document.root.children()[0].id;
        w.edit.change(Edit::Remove(id));
        w.render(vec![]);
        assert_eq!(w.edit.text, "size:>3mb");
        assert_eq!(w.label(EN.extension).is_none(), reduced);
        assert!(!w.words.iter().any(|s| s == EN.extension));
        let midway = w.edit.natural;
        w.edit.change(Edit::Undo);
        w.render(vec![]);
        assert!(w.label(EN.extension).is_some());
        w.settle();
        assert_eq!(w.edit.text, "ext:pdf size:>3mb");
        assert!((w.edit.natural - height).abs() < 1.);
        w.edit.change(Edit::Redo);
        w.settle();
        assert!(w.edit.natural < height - 10.);
        if !reduced {
            assert!(midway > w.edit.natural);
        }
        w.edit.change(Edit::Add(root, None));
        assert!(w.edit.preview.is_err());
        assert_eq!(w.render(key(Key::Enter, Modifiers::COMMAND)), None);
        w.settle();
        let g = &w.edit.draft.document.root.children()[1];
        let (group, node) = (g.id, g.children()[0].id);
        w.edit
            .change(Edit::Rule(node, Rule::new(Field::Category), false));
        w.edit.change(Edit::Join(group, Join::Any, true));
        w.render(vec![]);
        assert!(w.edit.text.contains("!(ext:mp4;"));
        let open = w.edit.natural;
        w.edit.change(Edit::Collapse(group));
        w.settle();
        assert!(w.edit.natural < open);
        assert_eq!(w.edit.draft.document.root.count(), 2);
    }
}

#[test]
fn pointer_enters_field_and_keyboard_selects_without_applying() {
    let mut w = TestWindow::new("", true);
    w.render(vec![]);
    w.render(vec![]);
    w.focus_text(false);
    for _ in 0..2 {
        w.render(key(Key::Tab, Modifiers::SHIFT));
        w.render(vec![]);
    }
    let focus = w
        .ctx
        .memory(egui::Memory::focused)
        .expect("fields reachable by keyboard");
    let button = w.ctx.read_response(focus).unwrap().rect;
    assert_eq!(w.click(button.center()), None);
    assert!(egui::Popup::is_any_open(&w.ctx));
    w.render(vec![]);
    assert!(
        w.words.contains(&EN.adv_type.into()),
        "{button:?} {:?}",
        w.words
    );
    assert_eq!(w.render(tap(Key::ArrowDown)), None);
    assert_eq!(w.render(tap(Key::Enter)), None);
    w.render(vec![]);
    assert!(!egui::Popup::is_any_open(&w.ctx));
    assert!(
        w.edit.text.starts_with("ext:mp4;mov;mkv;"),
        "{}",
        w.edit.text
    );
    w.render(key(Key::Z, Modifiers::COMMAND));
    assert_eq!(w.edit.text, "");
    w.render(key(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT));
    assert!(w.edit.text.starts_with("ext:mp4;"));
}

#[test]
fn layout_covers_locales_long_names_and_mixed_units() {
    for &locale in Locale::ALL {
        let mut w = TestWindow::new(
            "ext:jpg;heif;mp4 size:0.2gb..3tb dm:2024-02-29..2026-12-31 !hidden: (file: | folder:)",
            true,
        );
        w.locale = locale;
        for (width, sz) in [(465., 18.), (690., 13.), (842., 18.)] {
            let look = Look {
                text_size: sz,
                reduce_motion: true,
                ..Look::default()
            };
            theme::apply(&w.ctx, look, Palette::new(true, look.accent));
            w.size = vec2(width, 493.);
            w.render(vec![]);
            w.render(vec![]);
            assert!(
                w.words.iter().any(|t| t == locale.strings().adv_apply),
                "{:?}",
                w.words
            );
            assert!(w.edit.preview.is_ok());
            assert!(w.edit.target_height(&w.ctx).is_finite());
        }
    }
}

#[test]
fn invalid_values_and_stale_state_cannot_apply() {
    let mut w = TestWindow::new("size:>5mb", true);
    let id = w.edit.draft.document.root.children()[0].id;
    let mut size = Rule::new(Field::Size);
    size.change_op(Op::Between);
    size.value = "3".into();
    size.unit = Unit::Gb;
    size.end = "2".into();
    size.end_unit = Unit::Gb;
    w.edit.change(Edit::Rule(id, size.clone(), false));
    w.render(vec![]);
    assert!(w.words.contains(&EN.adv_range.to_owned()));
    assert_eq!(w.render(tap(Key::Enter)), None);
    size.end = "4".into();
    w.edit.change(Edit::Rule(id, size, false));
    assert_eq!(w.edit.text, "size:3gb..4gb");
    w.stale = true;
    assert_eq!(w.render(key(Key::Enter, Modifiers::COMMAND)), None);
}

#[test]
fn primary_button_is_clickable_and_blocked_when_invalid_or_composing() {
    for &locale in Locale::ALL {
        let mut w = TestWindow::new("ext:mp4;mov;mkv size:>500mb dm:last7d", true);
        w.locale = locale;
        w.size = vec2(465., 338.);
        w.render(vec![]);
        w.render(vec![]);
        let (rect, _) = w
            .ctx
            .data(|d| d.get_temp::<(Rect, Rect)>(egui::Id::new("advanced-apply-test")))
            .unwrap();
        assert_eq!(
            w.click(rect.center()),
            Some(Command::Apply),
            "{}",
            locale.code()
        );
        w.edit.change(Edit::Source("dm:2026-02-30".into()));
        w.render(vec![]);
        assert_eq!(w.click(rect.center()), None);
        w.edit.change(Edit::Source("dm:2026-02-28".into()));
        w.edit.ime = true;
        w.render(vec![]);
        assert_eq!(w.click(rect.center()), None);
    }
}

#[test]
fn ime_commits_once_even_if_prediction_and_final_text_are_identical() {
    use egui::ImeEvent;
    for footer in [false, true] {
        let mut w = TestWindow::new("", true);
        w.render(vec![]);
        w.focus_text(footer);
        w.render(vec![
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Preedit("草稿".into())),
        ]);
        assert_eq!(w.edit.text, "");
        w.render(vec![Event::Ime(ImeEvent::Disabled)]);
        assert_eq!(w.edit.text, "");
        assert!(!w.edit.can_undo());
        w.render(vec![
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Preedit("项目".into())),
        ]);
        assert_eq!(w.edit.text, "");
        let mut commit = vec![Event::Ime(ImeEvent::Commit("项目".into()))];
        commit.extend(tap(Key::Enter));
        assert_eq!(w.render(commit), None);
        assert_eq!(w.edit.text, "项目", "footer={footer}");
        w.render(key(Key::Z, Modifiers::COMMAND));
        assert_eq!(w.edit.text, "");
        assert!(!w.edit.can_undo());
    }
}

#[test]
fn calendar_keyboard_crosses_leap_day_and_escape_preserves_value() {
    let mut w = TestWindow::new("dm:2024-02-28", true);
    w.render(vec![]);
    w.focus_text(false);
    let calendar = w.tab().expect("calendar button");
    assert!(!c::is_text_input_id(&w.ctx, calendar.id));
    assert_eq!(w.render(tap(Key::Enter)), None);
    w.render(vec![]);
    assert!(egui::Popup::is_any_open(&w.ctx));
    w.render(tap(Key::ArrowRight));
    assert_eq!(w.render(tap(Key::Enter)), None);
    assert_eq!(w.edit.text, "dm:2024-02-29");
    w.render(vec![]);
    assert!(!egui::Popup::is_any_open(&w.ctx));
    assert_eq!(w.click(calendar.rect.center()), None);
    w.render(vec![]);
    assert!(egui::Popup::is_any_open(&w.ctx));
    w.render(tap(Key::ArrowRight));
    assert_eq!(w.render(tap(Key::Escape)), None);
    w.render(vec![]);
    assert!(!egui::Popup::is_any_open(&w.ctx));
    assert_eq!(w.edit.text, "dm:2024-02-29");
}

#[test]
fn rapid_edits_do_not_duplicate_siblings_during_exit_and_undo() {
    let mut w = TestWindow::new("ext:pdf size:>2mb !hidden: dm:last7d", false);
    w.render(vec![]);
    let ids = w
        .edit
        .draft
        .chips()
        .iter()
        .map(|n| n.id)
        .collect::<Vec<_>>();
    w.edit.change(Edit::Remove(ids[2]));
    w.render(vec![]);
    w.edit.change(Edit::Remove(ids[0]));
    w.render(vec![]);
    let ext = w.label(EN.extension).expect("retained extension");
    let size = w.label(EN.adv_size).expect("size");
    let hidden = w.label(EN.hidden).expect("retained flag");
    let modified = w.label(EN.modified).expect("date");
    assert!(
        ext.bottom() <= size.top()
            && size.bottom() <= hidden.top()
            && hidden.bottom() <= modified.top()
    );
    assert!(!w.words.iter().any(|t| t == EN.extension || t == EN.hidden));
    w.edit.change(Edit::Undo);
    w.render(vec![]);
    assert!(w.label(EN.extension).is_some() && w.label(EN.hidden).is_some());
    assert!(w.words.iter().any(|t| t == EN.extension));
    assert!(!w.words.iter().any(|t| t == EN.hidden));
    w.edit.change(Edit::Undo);
    w.render(vec![]);
    for field in [EN.extension, EN.hidden] {
        assert!(w.label(field).is_some());
        assert!(w.words.iter().any(|t| t == field));
    }
    w.settle();
    assert_eq!(w.edit.text, "ext:pdf size:>2mb !hidden: dm:last7d");
    assert_eq!(w.edit.draft.chips().len(), 4);
}

#[test]
fn paste_extensions_is_deduplicated_and_summary_is_localized() {
    let mut w = TestWindow::new("ext:png", true);
    w.render(vec![]);
    w.focus_text(false);
    w.render(vec![Event::Paste("PNG;.jpg，jpeg;JPG".into())]);
    assert_eq!(w.edit.text, "ext:png;jpg;jpeg");
    let state = SearchState {
        advanced: format!(
            "ext:{} size:>500mb dm:last7d",
            crate::unified::advanced::Media::expand(&[crate::unified::advanced::Media::Video])
        ),
        ..Default::default()
    };
    for &locale in Locale::ALL {
        let s = locale.strings();
        let title = crate::app::search::description(&state, s);
        assert!(
            title.contains(s.video) && title.contains("500 MB") && title.contains(s.adv_recent),
            "{title}"
        );
        assert!(!title.contains("ext:"));
        assert!(crate::app::search::saved_details(&state, s, true, true).contains(&state.advanced));
        assert!(!crate::app::search::saved_details(&state, s, false, false).contains(s.video));
    }
}

#[test]
fn opening_height_matches_measured_form_for_standard_rows_and_token_input() {
    for text_size in [11., 13., 15., 18.] {
        for q in [
            "",
            "name",
            "size:>500mb dm:last7d",
            "size:33mb..2gb",
            "dm:2024-02-29..2026-12-31",
            "ext:mp4;mov;mkv size:>500mb dm:last7d",
            "(a b) !file:",
        ] {
            let mut w = TestWindow::new(q, true);
            let look = Look {
                text_size,
                reduce_motion: true,
                ..Look::default()
            };
            theme::apply(&w.ctx, look, Palette::new(true, look.accent));
            let before = w.edit.target_height(&w.ctx);
            w.render(vec![]);
            w.render(vec![]);
            let measured = w.edit.target_height(&w.ctx);
            assert!(
                (before - measured).abs() <= 2.,
                "{q} {text_size}pt {before} -> {measured}"
            );
        }
    }
}

#[test]
fn library_save_return_preserves_draft_undo_stack_and_isolates_nested_edits() {
    let mut win = super::Window::default();
    win.start(super::Request::Search(SearchState::default(), None));
    let first = win.session;
    let search = win.editor.as_mut().unwrap();
    search.change(Edit::Source("ext:pdf !hidden:".into()));
    let before = search.draft.clone();
    win.suspend(super::LibraryWindow::default());
    assert!(win.saving.is_some() && win.open);
    win.start(super::Request::Filter(82, "ext:pdf !hidden:".into()));
    win.editor
        .as_mut()
        .unwrap()
        .change(Edit::Source("ext:raw".into()));
    win.editor = None;
    win.resume();
    assert!(win.open && win.saving.is_none());
    assert_ne!(first, win.session);
    let search = win.editor.as_mut().unwrap();
    assert_eq!(search.draft, before);
    assert_eq!(search.dest, Destination::Search);
    assert!(search.can_undo());
    search.change(Edit::Undo);
    assert_eq!(search.text, "");
    assert!(!search.can_undo());
}

#[test]
fn keyboard_focus_follows_a_new_row_after_reveal() {
    for reduce in [true, false] {
        let mut w = TestWindow::new("ext:mov;mp4", reduce);
        w.render(vec![]);
        c::set_keyboard_focus_visible(&w.ctx, true);
        let root = w.edit.draft.document.root.id;
        w.edit.change(Edit::Add(root, Some(Field::Name)));
        w.settle();
        let id = w
            .ctx
            .memory(egui::Memory::focused)
            .expect("focus on new field");
        let rect = w.ctx.read_response(id).expect("visible field").rect;
        assert!(rect.left() < 50. && rect.width() > 100., "{rect:?}");
        w.render(tap(Key::Enter));
        w.render(vec![]);
        assert!(egui::Popup::is_any_open(&w.ctx));
        w.render(tap(Key::ArrowDown));
        w.render(tap(Key::Enter));
        assert!(w.edit.text.starts_with("ext:mov;mp4 ext:mp4;mov;mkv;"));
    }
}

#[test]
fn placeholder_allows_scope_only_search_and_reset_clears_kind() {
    let mut w = TestWindow::new("", true);
    w.render(vec![]);
    assert_eq!(w.render(key(Key::Enter, Modifiers::COMMAND)), None);
    w.edit.change(Edit::Directories(Some(true)));
    assert_eq!(
        w.render(key(Key::Enter, Modifiers::COMMAND)),
        Some(Command::Apply)
    );
    assert_eq!(
        w.edit.preview.as_ref().unwrap().state.options.directories,
        Some(true)
    );
    w.edit.change(Edit::Reset);
    assert_eq!(
        w.edit.preview.as_ref().unwrap().state.options.directories,
        None
    );
}

#[test]
fn paired_numeric_inputs_share_a_baseline_at_normal_and_large_type() {
    for text_size in [13., 18.] {
        for q in ["size:33mb..2gb", "alloc:1gb..22gb", "depth:0..3"] {
            let mut w = TestWindow::new(q, true);
            let look = Look {
                text_size,
                reduce_motion: true,
                ..Look::default()
            };
            theme::apply(&w.ctx, look, Palette::new(true, look.accent));
            w.render(vec![]);
            let mut rects = Vec::new();
            for _ in 0..20 {
                if let Some(res) = w.tab()
                    && let Some(r) = c::text_input_frame_rect(&w.ctx, res.id)
                {
                    rects.push(r);
                    if rects.len() == 2 {
                        break;
                    }
                }
            }
            assert_eq!(rects.len(), 2);
            let [first, last] = [rects[0], rects[1]];
            assert!(
                (first.center().y - last.center().y).abs() <= 0.5 && first.right() < last.left(),
                "{q} {text_size} {first:?} {last:?}"
            );
        }
    }
}

mod feedback;
mod navigation;

#[test]
fn saving_the_open_filter_tracks_only_its_own_change_and_keeps_undo_local() {
    use crate::unified::{FilterId, Library};
    let library = Library::default();
    let mut initial = SearchState::default();
    library.activate(&mut initial, FilterId::Images).unwrap();
    let mut editor = Editor::new(Draft::search(&initial, &mut 1), Destination::Search, 80);
    let mut after = initial.clone();
    after.filter.as_mut().unwrap().expression = "ext:png;heic".into();
    editor.follow_save(&initial, &after);
    assert_eq!(editor.start, after);
    assert_eq!(editor.text, "ext:png;heic");
    assert_eq!(editor.preview.as_ref().unwrap().state, after);
    editor.change(Edit::Undo);
    let old = editor.preview.as_ref().unwrap();
    assert!(old.state.filter.is_none());
    assert_eq!(old.state.advanced, initial.conditions());
    editor.change(Edit::Redo);
    assert_eq!(editor.preview.as_ref().unwrap().state, after);
    let mut external = after.clone();
    external.text = "other search".into();
    editor.follow_save(&external, &initial);
    assert_eq!(editor.start, after);
    editor.change(Edit::Source("ext:jpg".into()));
    editor.follow_save(&after, &initial);
    assert_eq!(editor.text, "ext:jpg");
    assert_eq!(editor.preview.as_ref().unwrap().state.advanced, "ext:jpg");
}
