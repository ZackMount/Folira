use super::super::{Focus, RowKey};
use super::*;
use crate::unified::Definition;

fn state(name: &str) -> SearchState {
    SearchState {
        text: name.to_owned(),
        ..Default::default()
    }
}

fn setup(n: usize, tool: Tool, reduced: bool) -> (tempfile::TempDir, Store, Harness) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path());
    for i in 0..n {
        let name = format!("Report {i}");
        let item = state(&name);
        store
            .apply(if tool == Tool::History {
                Edit::Record(item)
            } else {
                Edit::CreateBookmark { name, state: item }
            })
            .unwrap();
    }
    let mut h = Harness::new();
    h.width = 760.;
    theme::apply(
        &h.ctx,
        Look {
            reduce_motion: reduced,
            ..Default::default()
        },
        Palette::new(false, Accent::Monochrome),
    );
    h.library = store.data().clone();
    h.win.show_page(tool, &h.model, &h.library, &EN);
    h.frame(&EN, vec![]);
    (dir, store, h)
}

fn accept(h: &mut Harness, store: &mut Store, edit: Edit) {
    let created = matches!(
        edit,
        Edit::CreateFilter { .. } | Edit::CreateBookmark { .. }
    );
    store.apply(edit).unwrap();
    h.library = store.data().clone();
    h.win.committed(&h.library, created);
}
fn remove(h: &mut Harness, store: &mut Store) {
    assert!(h.frame(&EN, tap(Key::Delete)).is_none());
    assert!(h.win.confirm.is_some());
    let Some(Change::Edit(edit)) = h.frame(&EN, tap(Key::Enter)) else {
        panic!("delete must be confirmed once")
    };
    accept(h, store, edit);
}

#[test]
fn delete_collapses_rows_then_settles_and_reduced_motion_skips_it() {
    for reduced in [false, true] {
        let (_dir, mut store, mut h) = setup(4, Tool::Bookmarks, reduced);
        let next = RowKey::Bookmark(h.library.bookmarks()[1].id);
        remove(&mut h, &mut store);
        ui_kit::text::begin_capture(&h.ctx);
        h.frame(&EN, vec![]);
        let words = ui_kit::text::take_captured(&h.ctx);
        let (y, _) = h.win.rows_motion.position(next).unwrap();
        assert_eq!(words.iter().any(|s| s == "Report 0"), !reduced);
        assert_eq!(h.win.rows_motion.outgoing(), usize::from(!reduced));
        assert_eq!(y > 0. && y < 1., !reduced);
        for _ in 0..60 {
            h.frame(&EN, vec![]);
        }
        assert_eq!(h.win.rows_motion.position(next), Some((0., 1.)));
        assert_eq!(h.win.rows_motion.outgoing(), 0);
        assert_eq!(h.win.cursor, 0);
    }
}

#[test]
fn interrupted_deletes_reorder_and_clearing_a_last_item_leave_no_stale_action() {
    let (_dir, mut store, mut h) = setup(5, Tool::Bookmarks, false);
    let first = h.library.bookmarks()[0].id;
    let second = h.library.bookmarks()[1].id;
    h.win.focus = Focus::MoveDown;
    let Some(Change::Edit(edit)) = h.frame(&EN, tap(Key::Enter)) else {
        panic!("reorder")
    };
    accept(&mut h, &mut store, edit);
    h.frame(&EN, vec![]);
    let row = |id| h.win.rows_motion.position(RowKey::Bookmark(id)).unwrap().0;
    assert!(row(first) > 0. && row(first) < 1. && row(second) > 0. && row(second) < 1.);
    remove(&mut h, &mut store);
    assert_eq!(h.library.bookmarks()[0].id, second);
    assert_eq!(h.library.bookmarks()[1].name, "Report 2");
    remove(&mut h, &mut store);
    h.frame(&EN, tap(Key::End));
    remove(&mut h, &mut store);
    remove(&mut h, &mut store);
    remove(&mut h, &mut store);
    assert_eq!(h.library.bookmarks(), []);
    assert_eq!(h.win.focus, Focus::Add);
    assert_eq!(h.win.cursor, 0);
    let (_, transition) = h.render(&EN, vec![], None);
    for _ in 0..40 {
        h.frame(&EN, vec![]);
    }
    let (_, empty) = h.render(&EN, vec![], None);
    assert!(transition.shapes.len() > empty.shapes.len());
    assert!(h.win.confirm.is_none());
    assert_eq!(h.win.rows_motion.outgoing(), 0);
}

#[test]
fn confirmation_does_not_target_a_new_record_or_jump_to_another_page() {
    let (_dir, mut store, mut h) = setup(3, Tool::History, false);
    h.frame(&EN, tap(Key::ArrowDown));
    h.frame(&EN, tap(Key::Delete));
    let selected = h.library.history()[1].clone();
    store
        .apply(Edit::Record(state("Arrived during confirmation")))
        .unwrap();
    h.library = store.data().clone();
    assert!(h.frame(&EN, tap(Key::Enter)).is_none());
    assert!(h.win.confirm.is_none());
    assert_eq!(h.library.history()[h.win.cursor], selected);
    assert_eq!(h.library.history().len(), 4);
    h.frame(&EN, tap(Key::Delete));
    h.frame(&EN, tap(Key::Escape));
    assert!(h.win.confirm.is_none());
    h.win.focus = Focus::Clear;
    assert!(h.frame(&EN, tap(Key::Enter)).is_none());
    let Some(Change::Edit(Edit::ClearHistory)) = h.frame(&EN, tap(Key::Enter)) else {
        panic!("clear")
    };
    accept(&mut h, &mut store, Edit::ClearHistory);
    h.frame(&EN, vec![]);
    assert_eq!(h.win.focus, Focus::Record);
    assert_eq!(h.library.history(), []);
}

#[test]
fn duplicate_save_opens_existing_name_and_new_bookmark_keeps_original_query() {
    let (_dir, mut store, mut h) = setup(3, Tool::Bookmarks, false);
    let id = h.library.bookmarks()[1].id;
    store
        .apply(Edit::RenameBookmark(id, "Weekly".into()))
        .unwrap();
    h.library = store.data().clone();
    h.model.filter.state = state(" report   1 ");
    h.win.show_page(Tool::Save, &h.model, &h.library, &EN);
    assert_eq!(h.win.name, "Weekly");
    assert_eq!(h.win.cursor, 1);
    assert!(matches!(&h.win.draft,Some(Draft::Bookmark{id:Some(k),..}) if *k==id));
    h.model.filter.state = state("New project");
    ui_kit::text::begin_capture(&h.ctx);
    h.frame(&EN, vec![]);
    assert!(
        ui_kit::text::take_captured(&h.ctx)
            .iter()
            .any(|l| l.contains("Report 1"))
    );
    let Some(Change::Edit(edit)) = h.frame(&EN, tap(Key::Enter)) else {
        panic!("save existing")
    };
    accept(&mut h, &mut store, edit);
    assert_eq!(h.library.bookmarks().len(), 3);
    assert_eq!(h.library.bookmarks()[1].state.text, "Report 1");
    h.win.show_page(Tool::Save, &h.model, &h.library, &EN);
    h.frame(&EN, vec![]);
    h.model.filter.state = state("Further edits");
    let Some(Change::Edit(edit)) = h.frame(&EN, tap(Key::Enter)) else {
        panic!("save new")
    };
    accept(&mut h, &mut store, edit);
    assert_eq!(h.library.bookmarks()[3].state.text, "New project");
    assert_eq!(h.win.cursor, 3);
}

#[test]
fn filter_creation_reset_and_invalid_bookmark_input() {
    let (_dir, mut store, mut h) = setup(0, Tool::Filters, false);
    h.win
        .start(Draft::Filter(None), "Documents".into(), "ext:md".into());
    assert!(h.frame(&EN, tap(Key::Enter)).is_none());
    assert_eq!(h.win.error, Some(EN.library_name_taken));
    h.win
        .start(Draft::Filter(None), "Reading".into(), "ext:md".into());
    let Some(Change::Edit(edit)) = h.frame(&EN, tap(Key::Enter)) else {
        panic!("create")
    };
    accept(&mut h, &mut store, edit);
    let id = h.library.filters().last().unwrap().id;
    assert_eq!(h.win.cursor, FilterId::defaults().len());
    accept(
        &mut h,
        &mut store,
        Edit::UpdateFilter(Definition {
            preset: None,
            id: FilterId::Images,
            name: "Pictures".into(),
            expression: "ext:heic".into(),
        }),
    );
    h.win.focus = Focus::Reset;
    assert!(h.frame(&EN, tap(Key::Enter)).is_none());
    let Some(Change::Edit(Edit::ResetBuiltins)) = h.frame(&EN, tap(Key::Enter)) else {
        panic!("restore")
    };
    accept(&mut h, &mut store, Edit::ResetBuiltins);
    assert_eq!(h.library.filters()[FilterId::defaults().len()].id, id);
    assert_eq!(h.library.filters()[3].name, "Images");
    h.model.filter.state = state("ext:");
    h.win.show_page(Tool::Save, &h.model, &h.library, &EN);
    assert!(h.frame(&EN, tap(Key::Enter)).is_none());
    assert!(h.win.draft.is_some());
}

#[test]
fn fast_end_then_delete_does_not_depend_on_a_painted_row() {
    let (_dir, mut store, mut h) = setup(40, Tool::History, false);
    h.frame(&EN, tap(Key::End));
    remove(&mut h, &mut store);
    assert_eq!(h.win.cursor, 38);
    assert_eq!(h.library.history().last().unwrap().text, "Report 1");
    for _ in 0..65 {
        h.frame(&EN, vec![]);
    }
    let last = RowKey::at(&h.library, h.win.page, h.win.cursor);
    assert!(h.win.rows_motion.position(last).is_some());
    assert!(h.frame(&EN, tap(Key::Home)).is_none());
    remove(&mut h, &mut store);
    assert_eq!(h.library.history()[0].text, "Report 38");
}

#[test]
fn held_confirmation_cannot_apply_or_delete_a_second_entry() {
    let (_dir, mut store, mut h) = setup(3, Tool::Bookmarks, false);
    h.frame(&EN, tap(Key::Delete));
    let Some(Change::Edit(edit)) = h.frame(&EN, vec![key(Key::Enter)]) else {
        panic!("confirmation")
    };
    accept(&mut h, &mut store, edit);
    for _ in 0..4 {
        assert!(h.frame(&EN, vec![key(Key::Enter)]).is_none());
        assert!(h.win.confirm.is_none());
    }
    assert_eq!(h.library.bookmarks().len(), 2);
}

fn click(h: &mut Harness, pos: egui::Pos2) -> Option<Change> {
    h.frame(&EN, vec![Event::PointerMoved(pos)]);
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    assert!(h.frame(&EN, vec![button(true)]).is_none());
    h.frame(&EN, vec![button(false)])
}

fn focus(h: &mut Harness) -> Rect {
    let (_, out) = h.render(&EN, vec![], None);
    out.shapes
        .iter()
        .find_map(|s| {
            if let egui::Shape::Rect(r) = &s.shape
                && (r.stroke.width - 2.).abs() < 0.01
                && r.stroke.color == theme::palette(&h.ctx).accent[0]
            {
                assert!(s.clip_rect.contains_rect(r.rect));
                return Some(r.rect);
            }
            None
        })
        .expect("focused row action")
}

#[test]
fn pointer_cancels_at_original_trash_position_and_explicit_confirmation_removes_one() {
    let (_dir, mut store, mut h) = setup(3, Tool::History, true);
    h.frame(&EN, tap(Key::ArrowDown));
    h.frame(&EN, tap(Key::Tab));
    let trash = focus(&mut h).center();
    assert!(click(&mut h, trash).is_none());
    assert!(h.win.confirm.is_some());
    assert!(click(&mut h, trash).is_none());
    assert!(h.win.confirm.is_none());
    h.frame(&EN, tap(Key::Delete));
    let accept_pos = focus(&mut h).center();
    assert!(accept_pos.x < trash.x);
    let Some(Change::Edit(edit @ Edit::DeleteHistory(1))) = click(&mut h, accept_pos) else {
        panic!("wrong row")
    };
    accept(&mut h, &mut store, edit);
    assert_eq!(h.library.history(), [state("Report 2"), state("Report 0")]);
}

#[test]
fn gear_reveals_the_active_row_and_restore_only_changes_the_draft_until_saved() {
    let (_home, mut store, mut h) = setup(0, Tool::Filters, true);
    let mut docs = h.library.definition(FilterId::Documents).unwrap().clone();
    let stock = docs.expression.clone();
    docs.expression = "ext:docx".into();
    docs.name = "Writing".into();
    store.apply(Edit::UpdateFilter(docs.clone())).unwrap();
    store.apply(Edit::MoveFilter(docs.id, 11)).unwrap();
    h.library = store.data().clone();
    h.model.filter.state.advanced = docs.expression.clone();
    h.win.show_page(Tool::Filters, &h.model, &h.library, &EN);
    h.frame(&EN, vec![]);
    assert_eq!(h.win.page, Page::Filters);
    assert_eq!(h.win.cursor, 11);
    h.win.edit_filter(docs.id, &h.library, &EN);
    h.frame(&EN, vec![]);
    assert_eq!(h.win.expr, "ext:docx");
    assert_eq!(h.win.original(&h.library), Some(stock.as_str()));
    h.frame(&EN, tap(Key::Tab));
    assert_eq!(h.win.focus, Focus::Expression);
    h.frame(&EN, tap(Key::Tab));
    assert_eq!(h.win.focus, Focus::RestoreExpression);
    assert!(h.frame(&EN, tap(Key::Enter)).is_none());
    assert_eq!(h.win.focus, Focus::Expression);
    assert_eq!(h.win.expr, stock);
    assert_eq!(h.library.definition(docs.id).unwrap(), &docs);
    h.frame(&EN, tap(Key::Tab));
    assert_eq!(h.win.focus, Focus::Visual);
    h.frame(&EN, tap(Key::Tab));
    let Some(Change::Edit(edit @ Edit::UpdateFilter(_))) = h.frame(&EN, tap(Key::Enter)) else {
        panic!("Expected Save")
    };
    assert!(store.apply_linked(edit, &mut h.model.filter.state).unwrap());
    assert_eq!(h.model.filter.state.text, "Aurora");
    assert_eq!(h.model.filter.state.advanced, stock);
    assert_eq!(store.data().definition(docs.id).unwrap().name, "Writing");
    assert_eq!(
        store.data().selected(&h.model.filter.state).unwrap().id,
        docs.id
    );
}
