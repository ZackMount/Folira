use super::*;
use crate::unified::advanced::Part;

#[test]
fn a_bad_range_reports_once_and_keeps_the_value_caret_and_verified_preview() {
    let source = "size:1mb..2mb dm:last7d";
    for reduced in [false, true] {
        let mut win = TestWindow::new(source, reduced);
        win.render(vec![]);
        win.focus_text(false);
        let field = win.ctx.memory(egui::Memory::focused).unwrap();
        win.render(key(Key::A, Modifiers::COMMAND));
        win.render(vec![Event::Text("3".into())]);
        win.settle();
        assert!(win.edit.preview.is_err());
        assert!(win.edit.showing_previous());
        assert_eq!(win.edit.text, source);
        assert_eq!(
            win.words
                .iter()
                .filter(|t| t.as_str() == EN.adv_range)
                .count(),
            1
        );
        assert_eq!(
            win.words
                .iter()
                .filter(|t| t.as_str() == EN.adv_last_valid)
                .count(),
            1
        );
        assert_eq!(win.render(key(Key::Enter, Modifiers::COMMAND)), None);
        win.render(vec![]);
        assert_eq!(win.ctx.memory(egui::Memory::focused), Some(field));
        win.render(key(Key::A, Modifiers::COMMAND));
        win.render(tap(Key::Backspace));
        assert!(win.edit.preview.is_err());
        assert_eq!(win.edit.text, source);
        win.render(vec![Event::Text("0".into())]);
        win.settle();
        assert!(!win.edit.showing_previous());
        assert!(!win.words.contains(&EN.adv_range.to_owned()));
        assert!(win.edit.preview.is_ok());
        assert_eq!(win.edit.text, "size:0mb..2mb dm:last7d");
        assert_eq!(
            win.render(key(Key::Enter, Modifiers::COMMAND)),
            Some(Command::Apply)
        );
    }
}

#[test]
fn raw_syntax_wins_over_the_last_valid_form_and_undo_keeps_the_right_source() {
    let mut w = TestWindow::new("ext:png size:>50mb", true);
    let id = w.edit.draft.chips()[1].id;
    let Part::Test(mut size) = w.edit.draft.chips()[1].part.clone() else {
        panic!()
    };
    size.value = "-".into();
    w.edit.change(Edit::Rule(id, size, false));
    w.render(vec![]);
    assert!(w.edit.showing_previous());
    assert_eq!(
        w.words
            .iter()
            .filter(|t| t.as_str() == EN.adv_invalid)
            .count(),
        1
    );
    let broken = "  (ext:pdf | ";
    w.edit.change(Edit::Source(broken.into()));
    assert_eq!(w.edit.text, broken);
    assert!(!w.edit.showing_previous());
    assert!(w.edit.preview.is_err());
    w.edit.change(Edit::Undo);
    assert_eq!(w.edit.text, "ext:png size:>50mb");
    assert!(w.edit.showing_previous());
    w.edit.change(Edit::Undo);
    assert_eq!(
        w.edit.preview.as_ref().unwrap().expression,
        "ext:png size:>50mb"
    );
    assert!(!w.edit.showing_previous());
    w.edit.change(Edit::Source("ext:jpg".into()));
    assert_eq!(w.edit.preview.as_ref().unwrap().expression, "ext:jpg");
}

#[test]
fn empty_or_initially_invalid_expression_cannot_borrow_a_previous_search() {
    let mut w = TestWindow::new("size:>garbage", true);
    assert!(!w.edit.showing_previous());
    assert_eq!(w.edit.text, "size:>garbage");
    w.edit.change(Edit::Reset);
    assert_eq!(w.edit.text, "");
    let id = w.edit.draft.document.root.id;
    w.edit.change(Edit::Add(id, Some(Field::Size)));
    assert_eq!(w.edit.text, "");
    assert!(w.edit.preview.is_err());
    assert!(!w.edit.showing_previous());
}

#[test]
fn opening_a_group_then_correcting_an_empty_value_keeps_sibling_clauses() {
    let mut w = TestWindow::new("ext:png size:>1mb", true);
    let root = w.edit.draft.document.root.id;
    w.edit.change(Edit::Add(root, None));
    let group = w.edit.draft.chips()[2].id;
    w.edit.change(Edit::Collapse(group));
    assert_eq!(w.edit.text, "ext:png size:>1mb");
    assert!(w.edit.showing_previous());
    assert_eq!(w.render(key(Key::Enter, Modifiers::COMMAND)), None);
    assert!(!w.edit.collapsed.contains(&group));
    w.edit.change(Edit::Remove(group));
    assert_eq!(w.edit.text, "ext:png size:>1mb");
    assert!(w.edit.preview.is_ok());
}
