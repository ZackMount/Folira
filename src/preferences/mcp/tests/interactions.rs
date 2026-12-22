use super::{
    Configuration, Connection, Draft, Language, Locale, Look, Palette, Permissions, PrefsNav,
    Settings, tokens,
};
use crate::preferences::{Edit, McpEdit, Page, nav::PrefsZone};
use egui::{Context, Event, Key, Modifiers, Pos2, Rect, vec2};
use ui_kit::text;

struct Harness {
    ctx: Context,
    nav: PrefsNav,
    draft: Draft,
    settings: Settings,
    time: f64,
    width: f32,
    height: f32,
    words: Vec<String>,
    frame_ink: Vec<egui::epaint::ClippedShape>,
}

fn grant(name: &str) -> Connection {
    let (mut grant, _) = Connection::issue(Permissions::default(), Configuration::Json).unwrap();
    grant.name = name.into();
    grant
}

fn key(key: Key) -> Vec<Event> {
    [true, false]
        .into_iter()
        .map(|pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        })
        .collect()
}

impl Harness {
    fn new(reduce_motion: bool, n: usize) -> Self {
        let ctx = Context::default();
        let look = Look {
            reduce_motion,
            ..Look::default()
        };
        tokens::apply(&ctx, look, Palette::new(false, look.accent));
        let mut settings = Settings {
            locale: Language::Fixed(Locale::EN),
            look,
            ..Settings::default()
        };
        settings.mcp.enabled = true;
        settings.mcp.connections = (0..n).map(|i| grant(&format!("Test {i}"))).collect();
        Self {
            ctx,
            nav: PrefsNav::default(),
            draft: Draft::default(),
            settings,
            time: 1.,
            width: 480.,
            height: 0.,
            words: Vec::new(),
            frame_ink: Vec::new(),
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> Vec<McpEdit> {
        self.time += 1. / 60.;
        let mut edits = Vec::new();
        let mut page = Page::Mcp;
        text::begin_capture(&self.ctx);
        let output = self.ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 3000.))),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ctx| {
                let closing =
                    self.nav
                        .begin_frame(ctx, &mut page, false, self.draft.has_subpanel(), || {
                            self.draft.dismiss();
                        });
                assert!(!closing);
                egui::CentralPanel::default().show(ctx, |ui| {
                    let area = ui.scope(|ui| {
                        self.draft
                            .show(ui, &self.settings, &mut self.nav, &mut edits);
                    });
                    self.height = area.response.rect.height();
                    assert!(
                        area.response.rect.width() <= self.width,
                        "width={} rect={:?}",
                        self.width,
                        area.response.rect
                    );
                    for r in self.nav.slot_rects() {
                        assert!(
                            ui.clip_rect()
                                .contains_rect(r.expand(tokens::FOCUS_RING_BLEED)),
                            "clip {:?} row {r:?}",
                            ui.clip_rect()
                        );
                    }
                });
                self.nav.end_frame();
            },
        );
        assert_ne!(output.shapes.len(), 0);
        self.frame_ink = output.shapes;
        self.words = text::take_captured(&self.ctx);
        edits
            .into_iter()
            .map(|edit| match edit {
                Edit::Mcp(action) => action,
                _ => unreachable!(),
            })
            .collect()
    }

    fn slots(&self) -> Vec<Rect> {
        self.nav.last_slot_rects()
    }

    fn idle(&mut self, n: usize) {
        for _ in 0..n {
            assert!(self.frame(vec![]).is_empty());
        }
    }

    fn click(&mut self, idx: usize) -> Vec<McpEdit> {
        let pos = self.slots()[idx].center();
        self.click_pos(pos)
    }

    fn click_pos(&mut self, pos: Pos2) -> Vec<McpEdit> {
        let pointer = |pressed| {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]
        };
        assert!(self.frame(pointer(true)).is_empty());
        self.frame(pointer(false))
    }

    fn painted(&self, name: &str) -> bool {
        !text::frame_text_bounds(&self.ctx, &self.frame_ink, name).is_empty()
    }

    fn saw(&self, name: &str) -> bool {
        self.words.iter().any(|s| s == name)
    }
}

#[test]
fn insert_and_remove_keep_the_exit_visible_but_not_focusable() {
    for reduce in [false, true] {
        let mut h = Harness::new(reduce, 2);
        h.idle(2);
        let before = h.slots()[2].top();
        let original = h.height;
        h.settings.mcp.connections.push(grant("Inserted"));
        h.idle(4);
        let mid = h.height;
        assert_eq!(h.slots().len(), if reduce { 14 } else { 10 });
        assert!(h.saw("Inserted"));
        h.idle(60);
        let final_height = h.height;
        assert!(h.slots()[6].top() > before);
        if reduce {
            assert_eq!(mid, final_height);
        } else {
            assert!(
                original < mid && mid < final_height,
                "{original} -> {mid} -> {final_height}"
            );
        }
        h.settings.mcp.connections.pop().unwrap();
        h.idle(4);
        assert_eq!(h.slots().len(), 10);
        assert!(
            !h.saw("Inserted"),
            "the outgoing row must no longer run its controls"
        );
        assert_eq!(h.painted("Inserted"), !reduce);
        if !reduce {
            assert!(original < h.height && h.height < final_height);
            assert!(h.slots()[2].top() > before);
        }
        h.idle(60);
        assert!(!h.saw("Inserted") && !h.painted("Inserted"));
        assert_eq!(h.height, original);
        assert_eq!(h.slots()[2].top(), before);
    }
}

#[test]
fn first_and_last_connection_share_the_empty_state_motion() {
    let mut h = Harness::new(false, 0);
    h.idle(2);
    let empty = h.height;
    h.settings.mcp.connections.push(grant("Only"));
    h.idle(40);
    let row = h.height;
    assert!(row < empty);
    h.time += 9.;
    h.settings.mcp.connections.clear();
    let mut previous = row;
    for _ in 0..40 {
        h.idle(1);
        assert!(
            h.height >= previous - 0.5 && h.height <= empty + 0.5,
            "empty state should grow smoothly: {previous} -> {} (target {empty})",
            h.height
        );
        previous = h.height;
    }
    assert_eq!(h.height, empty);
    h.draft.start();
    h.idle(1);
    assert!(
        h.height >= empty,
        "editor moved backwards on its first frame"
    );
}

#[test]
fn confirmation_targets_the_same_credential_across_insertion_and_repeat() {
    let mut h = Harness::new(true, 2);
    h.settings.mcp.connections[0].name = "Same".into();
    h.settings.mcp.connections[1].name = "Same".into();
    let first = h.settings.mcp.connections[1].id().to_owned();
    h.idle(2);
    assert!(h.click(5).is_empty());
    h.idle(1);
    assert!(h.draft.confirming(&first));
    assert_eq!(h.nav.zone, PrefsZone::Content(6));
    assert!(h.frame(key(Key::Enter)).is_empty());
    h.idle(1);
    assert!(!h.draft.confirming(&first));
    assert!(h.click(5).is_empty());
    h.idle(1);
    h.settings.mcp.connections.push(grant("Third"));
    h.idle(1);
    assert!(h.draft.confirming(&first));
    let edits = h.click(11);
    assert!(matches!(edits.as_slice(),[McpEdit::Revoke(id)] if id==&first));
    h.settings.mcp.connections.remove(1);
    h.draft.revoked(h.settings.mcp.connections.first());
    h.idle(1);
    assert!(!h.draft.confirming(&first));
    assert_eq!(h.nav.zone, PrefsZone::Content(6));
    assert!(h.frame(key(Key::Enter)).is_empty());
}

#[test]
fn removal_during_entry_last_row_and_live_resize_settle_without_ghost_actions() {
    let mut h = Harness::new(false, 1);
    h.idle(2);
    assert!(h.click(5).is_empty());
    h.idle(50);
    let old_confirm = h.slots()[7].center();
    h.settings.mcp.connections.clear();
    h.draft.revoked(None);
    h.idle(2);
    assert!(h.painted("Test 0") && !h.saw("Test 0"));
    assert_eq!(h.slots().len(), 2);
    assert!(h.click_pos(old_confirm).is_empty());
    h.settings.mcp.connections.push(grant("New 1"));
    h.idle(2);
    h.settings.mcp.connections.push(grant("New 2"));
    h.idle(3);
    h.settings.mcp.connections.remove(0);
    h.idle(1);
    h.width = 354.;
    h.idle(1);
    assert!(!h.saw("New 1") && h.saw("New 2") && !h.saw("Test 0"));
    assert!(!h.painted("New 1") && !h.painted("Test 0"));
    assert_eq!(h.slots().len(), 6);
    h.settings.mcp.connections.clear();
    h.idle(65);
    assert_eq!(h.slots().len(), 2);
    assert!(h.saw(h.settings.locale.strings().mcp_empty));
    assert!(!h.saw("New 2"));
}

#[test]
fn new_connection_flow_has_one_submit_and_clears_sensitive_settings() {
    let mut h = Harness::new(true, 0);
    h.idle(2);
    assert!(h.click(1).is_empty());
    h.idle(2);
    assert!(h.draft.composing);
    assert!(h.draft.creation().is_none());
    assert!(h.frame(key(Key::Tab)).is_empty());
    assert_eq!(h.nav.zone, PrefsZone::Content(3));
    assert!(h.frame(key(Key::ArrowRight)).is_empty());
    assert!(matches!(h.draft.form.format, Configuration::Codex));
    assert!(h.frame(key(Key::Tab)).is_empty());
    assert!(h.frame(key(Key::ArrowRight)).is_empty());
    h.idle(2);
    assert!(h.draft.form.all);
    h.draft.form.expanded = true;
    h.draft.form.rights.desktop.library = true;
    h.draft.form.rights.desktop.save = true;
    h.draft.form.rights.content = true;
    h.idle(2);
    assert!(h.click(9).is_empty());
    h.idle(2);
    assert!(!h.draft.form.rights.desktop.library && !h.draft.form.rights.desktop.save);
    h.nav.zone = PrefsZone::Content(4);
    assert!(h.frame(key(Key::ArrowLeft)).is_empty());
    h.idle(2);
    assert!(!h.draft.form.all && !h.draft.form.rights.content);
    h.nav.zone = PrefsZone::Content(4);
    assert!(h.frame(key(Key::ArrowRight)).is_empty());
    h.idle(2);
    let submit = h.slots().len() - 1;
    assert!(matches!(h.click(submit).as_slice(), [McpEdit::Submit]));
    let (access, format, _) = h.draft.creation().unwrap();
    assert_eq!(access, Permissions::default());
    assert!(matches!(format, Configuration::Codex));
    assert!(h.frame(key(Key::Enter)).is_empty());
    h.settings.mcp.connections.push(grant("First"));
    h.draft.finished(
        &h.settings.mcp.connections[0],
        super::super::Feedback::Created,
    );
    h.idle(2);
    assert!(!h.draft.composing);
    assert!(h.saw(h.settings.locale.strings().mcp_copied));
    assert!(h.draft.creation().is_none());
    h.time += 4.;
    h.idle(1);
    assert!(!h.saw(h.settings.locale.strings().mcp_copied));
}

#[test]
fn setup_picker_cancel_stale_completion_and_limit() {
    let mut h = Harness::new(true, 0);
    h.settings.mcp.enabled = false;
    h.idle(2);
    assert!(matches!(h.click(1).as_slice(), [McpEdit::Setup]));
    h.draft.start();
    h.idle(2);
    assert!(!h.settings.mcp.enabled);
    let [McpEdit::Choose(first)] = h.click(5)[..] else {
        panic!("folder picker")
    };
    assert!(h.draft.accepts_picker(first));
    h.idle(1);
    assert!(h.click(1).is_empty());
    assert!(!h.draft.accepts_picker(first));
    h.draft.start();
    h.idle(1);
    let [McpEdit::Choose(second)] = h.click(5)[..] else {
        panic!("second picker")
    };
    assert_ne!(first, second);
    h.draft.picked(first, None);
    assert!(h.draft.accepts_picker(second));
    h.draft.picked(second, None);
    assert!(h.draft.picker.is_none());
    h.settings.mcp.enabled = true;
    h.settings.mcp.connections = (0..crate::mcp::MAX_CLIENTS)
        .map(|_| grant("same"))
        .collect();
    h.idle(2);
    assert!(!h.draft.composing);
    assert_eq!(h.slots().len(), 1 + 4 * crate::mcp::MAX_CLIENTS);
    assert!(h.saw(h.settings.locale.strings().mcp_limit));
    h.settings.mcp.enabled = false;
    h.idle(1);
    assert!(h.click(4).is_empty());
    h.idle(1);
    assert!(h.saw(h.settings.locale.strings().mcp_confirm));
    assert!(h.frame(key(Key::Escape)).is_empty());
    h.idle(1);
    assert!(!h.saw(h.settings.locale.strings().mcp_confirm));
}

#[test]
fn interrupting_a_confirmation_does_not_move_focus_to_an_exiting_action() {
    let mut h = Harness::new(false, 3);
    h.idle(2);
    assert!(h.click(5).is_empty());
    h.idle(4);
    assert!(h.frame(key(Key::Escape)).is_empty());
    h.idle(4);
    assert!(!h.draft.has_subpanel());
    assert_eq!(h.slots().len(), 14);
    assert!(h.click(9).is_empty());
    h.idle(55);
    assert_eq!(h.nav.zone, PrefsZone::Content(10));
    assert!(h.frame(key(Key::ArrowRight)).is_empty());
    assert_eq!(h.nav.zone, PrefsZone::Content(11));
    let id = h.settings.mcp.connections[1].id().to_string();
    assert!(matches!(h.frame(key(Key::Enter)).as_slice(),[McpEdit::Revoke(key)] if key==&id));
    h.settings.mcp.connections.remove(1);
    h.draft.revoked(h.settings.mcp.connections.first());
    h.idle(1);
    assert_eq!(h.nav.zone, PrefsZone::Content(6));
    assert_eq!(h.slots().len(), 10);
    assert!(h.painted("Test 1") && !h.saw("Test 1"));
    assert!(!h.draft.confirming(&id));
    assert!(h.frame(key(Key::Enter)).is_empty());
    h.idle(60);
    assert!(!h.saw("Test 1") && !h.painted("Test 1"));
    assert!(h.saw("Test 0"));
}

#[test]
fn creating_from_open_editor_reveals_the_new_connection_and_hands_off_focus() {
    let mut h = Harness::new(false, 1);
    h.idle(2);
    let initial = h.height;
    assert!(h.click(1).is_empty());
    h.idle(5);
    let opening = h.height;
    h.idle(54);
    let open = h.height;
    assert!(initial < opening && opening < open);
    assert!(h.frame(key(Key::Tab)).is_empty());
    assert!(h.frame(key(Key::Tab)).is_empty());
    assert!(h.frame(key(Key::ArrowRight)).is_empty());
    h.idle(60);
    assert!(h.draft.form.all);
    let before = h.height;
    assert!(matches!(h.click(6).as_slice(), [McpEdit::Submit]));
    let new = grant("Added");
    h.draft.finished(&new, super::super::Feedback::Created);
    h.settings.mcp.connections.push(new);
    h.idle(6);
    let during = h.height;
    assert!(h.saw("Added") && h.saw("Test 0"));
    assert_eq!(
        h.slots().len(),
        6,
        "leaving form and entering row must be inert"
    );
    h.idle(60);
    assert!(
        h.height < during && during < before,
        "{} {during} {before}",
        h.height
    );
    assert_eq!(h.slots().len(), 10);
    assert_eq!(h.nav.zone, PrefsZone::Content(2));
    let banner = h.height;
    h.time += 4.;
    h.idle(3);
    assert!(h.height < banner);
    h.idle(60);
    assert!(!h.saw(h.settings.locale.strings().mcp_copied));
    assert_eq!(h.slots().len(), 10);
}

#[test]
fn disabled_list_motion_snaps_and_search_never_changes_authority() {
    use crate::preferences::spotlight::SettingTarget as T;
    let mut h = Harness::new(false, 1);
    h.settings.look.motion.lists.selection_glide = false;
    tokens::apply(
        &h.ctx,
        h.settings.look,
        Palette::new(true, h.settings.look.accent),
    );
    h.idle(2);
    h.settings.mcp.connections.push(grant("Instant"));
    h.idle(1);
    assert_eq!(h.slots().len(), 10);
    h.settings.mcp.connections.pop().unwrap();
    h.idle(1);
    assert_eq!(h.slots().len(), 6);
    assert!(!h.saw("Instant"));
    h.settings.mcp.enabled = false;
    h.draft.jump(T::McpFormat);
    h.idle(1);
    assert!(!h.draft.composing);
    assert_eq!(h.nav.spotlight.active_target(), Some(&T::McpAccess));
    h.settings.mcp.enabled = true;
    h.draft.jump(T::McpExtra);
    h.idle(1);
    assert!(h.draft.composing && h.draft.form.expanded);
    assert!(h.draft.form.permissions().is_none());
    h.draft.leave();
    assert!(!h.draft.has_subpanel());
}

#[test]
fn window_sizes_locales_and_long_values_keep_actions_inside_the_page() {
    use fs_index::{EntryFlags, EntryId, Metadata, Volume, VolumeId, VolumeIndex};
    let mount = std::path::PathBuf::from("/Users/demo/Workspace").join("文件夹-かな-𐐷".repeat(24));
    let index = VolumeIndex::new(
        Volume {
            id: VolumeId(0),
            mount,
            uuid: "test".into(),
            name: "test".into(),
        },
        Metadata {
            inode: 1,
            flags: EntryFlags::IS_DIR,
            ..Metadata::default()
        },
    )
    .unwrap();
    let folder = crate::unified::Location::at(&index, EntryId::ROOT);
    let mut h = Harness::new(true, 2);
    let name = "ä🧩路径SpecimenNoSpaces".repeat(6);
    for connection in &mut h.settings.mcp.connections {
        connection.name = name.clone();
        connection.access.folder = Some(folder.clone());
    }
    for &locale in Locale::ALL {
        h.settings.locale = Language::Fixed(locale);
        for size in [11., 18.] {
            h.settings.look.text_size = size;
            tokens::apply(
                &h.ctx,
                h.settings.look,
                Palette::new(size > 12., h.settings.look.accent),
            );
            for width in [315., 372., 516.] {
                h.width = width;
                h.draft.leave();
                h.idle(1);
                assert!(h.click(2).is_empty());
                h.idle(1);
                assert!(h.saw(&folder.display_path().to_string_lossy()));
                assert!(h.click(5).is_empty());
                h.idle(1);
                assert_eq!(h.slots().len(), 12);
                h.draft.start();
                h.draft.form.expanded = true;
                h.draft.form.rights.folder = Some(folder.clone());
                h.draft.form.name = name.clone();
                h.draft.focus = super::super::Focus::None;
                h.idle(2);
                assert!(h.draft.form.permissions().is_some());
                assert_eq!(h.slots().len(), 11);
            }
        }
    }
}

#[test]
fn typing_during_entry_keeps_the_first_character_without_arming_hidden_buttons() {
    let mut h = Harness::new(false, 0);
    h.idle(2);
    assert!(h.click(1).is_empty());
    assert!(h.frame(vec![Event::Text("Q".into())]).is_empty());
    assert_eq!(h.draft.form.name, "Q");
    assert!(h.frame(vec![Event::Text("A".into())]).is_empty());
    assert_eq!(h.draft.form.name, "QA");
    assert_eq!(h.slots().len(), 3);
    h.idle(35);
    assert_eq!(h.draft.form.name, "QA");
    assert_eq!(h.slots().len(), 7);
    assert!(h.frame(key(Key::Escape)).is_empty());
    assert!(h.frame(key(Key::Escape)).is_empty());
    assert!(!h.draft.composing);
    h.idle(30);
    assert_eq!(h.slots().len(), 2);
}

#[test]
fn existing_connection_edit_copy_and_legacy_replacement_are_explicit() {
    use crate::mcp::Operation;
    let mut h = Harness::new(true, 1);
    h.idle(2);
    let old = h.settings.mcp.connections[0].clone();
    assert!(h.click(3).is_empty());
    h.idle(1);
    assert!(h.draft.replacing(old.id()));
    assert!(!h.draft.confirming(old.id()));
    assert!(h.saw(h.settings.locale.strings().mcp_replace_confirm));
    assert!(h.frame(key(Key::Enter)).is_empty());
    h.idle(1);
    assert!(!h.draft.replacing(old.id()));
    assert!(h.click(3).is_empty());
    h.idle(1);
    assert!(matches!(h.click(7).as_slice(),[McpEdit::Replace(id)] if id==old.id()));
    assert!(h.frame(key(Key::Escape)).is_empty());
    h.idle(1);
    assert!(h.click(4).is_empty());
    h.idle(2);
    assert!(h.draft.composing);
    assert!(h.saw(h.settings.locale.strings().mcp_edit));
    assert_eq!(h.draft.form.initial.as_ref(), Some(&old));
    assert_eq!(h.draft.form.name, old.name);
    assert!(h.draft.form.all);
    assert_eq!(h.draft.form.permissions(), Some(old.access.clone()));
    h.draft.form.name = "Another name".into();
    h.draft.form.format = Configuration::Codex;
    h.idle(1);
    let last = h.slots().len() - 1;
    assert!(matches!(h.click(last).as_slice(), [McpEdit::Submit]));
    assert!(
        matches!(h.draft.operation(), Some(Operation::Update(original, change)) if original==old && change.name=="Another name" && change.format==Configuration::Codex)
    );
    h.draft.failed(super::super::Feedback::Failed);
    h.draft.form.rights.content = true;
    h.idle(2);
    assert!(h.saw(h.settings.locale.strings().mcp_replace_confirm));
    assert!(matches!(h.click(last).as_slice(), [McpEdit::Submit]));
    assert!(matches!(h.draft.operation(),Some(Operation::Replace(original,_)) if original==old));
    h.draft.dismiss();
    h.idle(2);
    assert_eq!(h.settings.mcp.connections, [old]);
    assert_eq!(h.nav.zone, PrefsZone::Content(2));
}

#[test]
fn authentication_is_single_use_and_cancel_preserves_the_draft() {
    let mut h = Harness::new(true, 0);
    h.draft.start();
    h.draft.form.all = true;
    h.draft.form.name = "Editor".into();
    h.idle(2);
    let submit = h.slots().len() - 1;
    assert!(matches!(h.click(submit).as_slice(), [McpEdit::Submit]));
    let first = h.draft.begin_work().unwrap();
    h.draft.authenticating(true);
    h.idle(2);
    assert!(h.saw(h.settings.locale.strings().auth_waiting));
    assert!(h.draft.begin_work().is_none());
    assert!(h.frame(key(Key::Enter)).is_empty());
    assert!(h.draft.complete_work(first));
    assert_eq!(h.draft.form.name, "Editor");
    assert!(h.draft.composing && !h.draft.submitting);
    h.idle(2);
    assert!(matches!(h.click(submit).as_slice(), [McpEdit::Submit]));
    let retry = h.draft.begin_work().unwrap();
    assert_ne!(first, retry);
    assert!(!h.draft.complete_work(first));
    assert!(h.draft.working_on(retry));
    h.draft.dismiss();
    assert!(!h.draft.complete_work(retry));
    let pending = h.draft.begin_work().unwrap();
    h.draft.service_changed();
    assert!(!h.draft.complete_work(pending));
}

#[test]
fn saved_grants_support_copy_and_edit_even_at_capacity_and_while_paused() {
    let mut h = Harness::new(true, crate::mcp::MAX_CLIENTS);
    h.settings.mcp.enabled = false;
    let last = h.settings.mcp.connections.last_mut().unwrap();
    let mut json = serde_json::to_value(&*last).unwrap();
    json["account"] = serde_json::json!(last.id());
    json["format"] = serde_json::json!("Codex");
    *last = serde_json::from_value(json).unwrap();
    let id = last.id().to_string();
    h.idle(2);
    assert!(matches!(h.click(2).as_slice(),[McpEdit::Copy(key)] if key==&id));
    let ticket = h.draft.begin_work().unwrap();
    assert!(h.draft.begin_work().is_none());
    h.draft.leave();
    assert!(!h.draft.complete_work(ticket));
    h.idle(2);
    assert!(h.click(3).is_empty());
    h.idle(3);
    assert!(h.draft.composing);
    assert_eq!(h.draft.form.initial.as_ref().unwrap().id(), id);
    assert_eq!(h.draft.form.format, Configuration::Codex);
    h.draft.form.rights.events = true;
    assert!(!h.draft.form.needs_replacement());
    assert!(matches!(
        h.click(h.slots().len() - 1).as_slice(),
        [McpEdit::Submit]
    ));
    let ticket = h.draft.begin_work().unwrap();
    assert!(h.draft.complete_work(ticket));
    assert!(!h.draft.complete_work(ticket));
    h.draft.missing_key(&id);
    assert!(h.draft.form.needs_replacement());
    h.draft.dismiss();
    assert!(!h.settings.mcp.enabled);
    assert_eq!(h.settings.mcp.connections.len(), crate::mcp::MAX_CLIENTS);
}

#[test]
fn mcp_immediately_precedes_about_with_matching_keyboard_shortcuts() {
    assert_eq!(Page::ALL[6..], [Page::Mcp, Page::About]);
    for (key, page) in [(Key::Num7, Page::Mcp), (Key::Num8, Page::About)] {
        let mut input = egui::InputState::default();
        input.events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        });
        assert_eq!(
            crate::commands::take_page(&mut input, &Page::ALL),
            Some(page)
        );
    }
}
