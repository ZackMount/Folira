use super::{
    clear_egui_focus, consume_tab, list::accel_step, pick_control_neighbor,
    treemap::pick_treemap_neighbor,
};
use crate::{
    browser::DiskHistory,
    disk::Object,
    map::Block,
    preferences::{MiddleClickFileAction, SearchEnterMode, Settings},
};
use egui::{Event, Key, Modifiers, RawInput, Rect, pos2, vec2};
use fs_index::{EntryId, VolumeId};
use ui_kit::{
    components as c,
    tiles::{Axis, NavDir, Node, Tiles},
};

#[test]
fn disk_history_navigates_back_forward_and_caps_depth() {
    let mut h = DiskHistory::default();
    let obj = |n: u32| {
        (
            VolumeId(0),
            Object {
                id: EntryId(n),
                inode: u64::from(n),
                created: 0,
                data: false,
            },
        )
    };
    assert!(!h.can_back());
    assert!(!h.can_forward());
    h.push(obj(1));
    h.push(obj(2));
    assert!(h.can_back());
    assert_eq!(h.back(obj(3)), Some(obj(2)));
    assert!(h.can_forward());
    assert_eq!(h.back(obj(2)), Some(obj(1)));
    assert!(!h.can_back());
    assert_eq!(h.forward(obj(1)), Some(obj(2)));
    h.push(obj(2));
    assert!(!h.can_forward());

    for n in 10..200 {
        h.push(obj(n));
    }
    let mut steps = 0;
    let mut cur = obj(200);
    while let Some(prev) = h.back(cur) {
        cur = prev;
        steps += 1;
    }
    assert_eq!(steps, 64);
}

#[test]
fn keep_row_visible_moves_only_when_row_exits_viewport() {
    assert!((c::keep_row_visible(100., 200., 5, 24.) - 100.).abs() < 1e-4);
    assert!((c::keep_row_visible(100., 200., 2, 24.) - 48.).abs() < 1e-4);
    assert!((c::keep_row_visible(100., 200., 13, 24.) - 136.).abs() < 1e-4);
}

#[test]
fn settings_ignore_unknown_fields_and_recover_corrupt_files_with_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preferences.json");
    let defaults = Settings::default();
    assert_eq!(
        defaults.general.search.search_enter,
        SearchEnterMode::FocusResults
    );
    assert_eq!(
        defaults.general.middle_click_file,
        MiddleClickFileAction::QuickLook
    );
    assert!(!defaults.general.search.auto_select_first_result);
    assert!(defaults.general.search.hide_folders_in_search);
    assert!(defaults.general.search.matching.pinyin_fuzzy_search);
    assert!(!defaults.general.search.matching.typo_tolerance);
    assert!(!defaults.general.search.columns.show_created_column);
    assert_eq!(defaults.general.event_log_max_mb, 256);

    defaults.save(&path).unwrap();
    let mut val: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    val["future_v99_setting"] = serde_json::json!(true);
    std::fs::write(&path, serde_json::to_vec_pretty(&val).unwrap()).unwrap();
    let (loaded, recovered) = Settings::load_or_recover(&path);
    assert!(recovered.is_none());
    assert_eq!(loaded.general, defaults.general);

    std::fs::write(&path, b"{ \"look\": { \"accent\": \"FutureNeon\" } }").unwrap();
    let (fallback, recovered) = Settings::load_or_recover(&path);
    assert!(recovered.is_some());
    assert_eq!(fallback.look, defaults.look);
    assert!(path.with_extension("json.bak").exists());
}

#[test]
fn v017_preferences_load_with_safe_v018_defaults_and_new_fields_round_trip() {
    use crate::preferences::{SavedSearchSort, SavedSortColumn, SavedSortOrder};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preferences.json");
    // Construct a realistic v0.1.7 preferences payload by serializing Settings and stripping
    // every field introduced in v0.1.8 (`created_width`, `typo_tolerance`, `show_created_column`,
    // `search_sort`, `last_column_sort`).
    let mut base = Settings::default();
    base.general.search.auto_select_first_result = true;
    base.general.search.hide_folders_in_search = false;
    base.save(&path).unwrap();
    let mut v017: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    v017.as_object_mut().unwrap().remove("created_width");
    let gen_obj = v017["general"].as_object_mut().unwrap();
    for key in [
        "typo_tolerance",
        "show_created_column",
        "search_sort",
        "last_column_sort",
    ] {
        gen_obj.remove(key);
    }
    std::fs::write(&path, serde_json::to_vec_pretty(&v017).unwrap()).unwrap();

    let (mut loaded, recovered) = Settings::load_or_recover(&path);
    assert!(recovered.is_none(), "unexpected recovery: {recovered:?}");
    assert!(loaded.general.search.auto_select_first_result);
    assert!(!loaded.general.search.hide_folders_in_search);
    assert!(loaded.general.search.matching.pinyin_fuzzy_search);
    assert!(!loaded.general.search.matching.typo_tolerance);
    assert!(!loaded.general.search.columns.show_created_column);
    assert_eq!(
        loaded.general.search.search_sort,
        SavedSearchSort::default()
    );
    assert!((loaded.created_width - 140.0).abs() < 0.01);

    // Mutate all v0.1.8 settings and verify flat JSON wire compatibility + round-trip.
    loaded.general.search.matching.typo_tolerance = true;
    loaded.general.search.columns.show_created_column = true;
    loaded.general.search.search_sort = SavedSearchSort::Relevance;
    loaded.general.search.last_column_sort = (SavedSortColumn::Created, SavedSortOrder::Asc);
    loaded.created_width = 176.0;
    loaded.save(&path).unwrap();

    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(raw["general"]["typo_tolerance"], true);
    assert_eq!(raw["general"]["show_created_column"], true);
    assert_eq!(raw["general"]["search_sort"], "Relevance");

    let (reloaded, recovered) = Settings::load_or_recover(&path);
    assert!(recovered.is_none(), "unexpected recovery: {recovered:?}");
    assert!(reloaded.general.search.matching.typo_tolerance);
    assert!(reloaded.general.search.columns.show_created_column);
    assert_eq!(
        reloaded.general.search.search_sort,
        SavedSearchSort::Relevance
    );
    assert_eq!(
        reloaded.general.search.last_column_sort,
        (SavedSortColumn::Created, SavedSortOrder::Asc)
    );
    assert!((reloaded.created_width - 176.0).abs() < 0.01);
}

#[test]
fn tiles_cycle_focus_wraps_forward_and_backward() {
    let mut tiles = Tiles::new([(
        Node::split(
            Axis::Across,
            0.5,
            Node::tile(1u8),
            Node::split(Axis::Down, 0.5, Node::tile(2u8), Node::tile(3u8)),
        ),
        1u8,
    )]);
    assert_eq!(tiles.focused(), Some(1));
    assert_eq!(tiles.cycle_focus(false), Some(2));
    assert_eq!(tiles.cycle_focus(false), Some(3));
    assert_eq!(tiles.cycle_focus(false), Some(1));
    assert_eq!(tiles.cycle_focus(true), Some(3));
}

#[test]
fn treemap_spatial_navigation_moves_across_grid_blocks() {
    let mk = |id, x0, y0, x1, y1| Block {
        id: EntryId(id),
        rect: Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)),
        aggregate: false,
        expanded: false,
        weight: 100,
    };
    let a = mk(1, 0., 0., 100., 50.);
    let b = mk(2, 100., 0., 200., 50.);
    let c = mk(3, 0., 50., 100., 100.);
    let d = mk(4, 100., 50., 200., 100.);
    let leaves = [a, b, c, d];
    assert_eq!(
        pick_treemap_neighbor(&leaves, a, NavDir::Right).map(|x| x.id),
        Some(b.id)
    );
    assert_eq!(
        pick_treemap_neighbor(&leaves, b, NavDir::Down).map(|x| x.id),
        Some(d.id)
    );
    assert_eq!(
        pick_treemap_neighbor(&leaves, d, NavDir::Left).map(|x| x.id),
        Some(c.id)
    );
    assert_eq!(
        pick_treemap_neighbor(&leaves, c, NavDir::Up).map(|x| x.id),
        Some(a.id)
    );
    assert!(pick_treemap_neighbor(&leaves, a, NavDir::Left).is_none());
}

#[test]
fn spatial_control_navigation_handles_two_column_grid_and_wrapped_chips() {
    // Model Inspector layout: [0: Copy] above 2x2 grid [1,2; 3,4] above full-width [5: Trash].
    let rects = [
        Rect::from_min_size(pos2(0., 0.), vec2(28., 28.)),
        Rect::from_min_size(pos2(0., 60.), vec2(110., 30.)),
        Rect::from_min_size(pos2(120., 60.), vec2(110., 30.)),
        Rect::from_min_size(pos2(0., 100.), vec2(110., 30.)),
        Rect::from_min_size(pos2(120., 100.), vec2(110., 30.)),
        Rect::from_min_size(pos2(0., 140.), vec2(230., 30.)),
    ];
    assert_eq!(pick_control_neighbor(&rects, 0, NavDir::Down), Some(1));
    assert_eq!(pick_control_neighbor(&rects, 1, NavDir::Right), Some(2));
    assert_eq!(pick_control_neighbor(&rects, 2, NavDir::Down), Some(4));
    assert_eq!(pick_control_neighbor(&rects, 4, NavDir::Left), Some(3));
    assert_eq!(pick_control_neighbor(&rects, 3, NavDir::Down), Some(5));
    assert_eq!(pick_control_neighbor(&rects, 5, NavDir::Down), None);
    assert_eq!(pick_control_neighbor(&rects, 5, NavDir::Up), Some(3));
    assert_eq!(pick_control_neighbor(&rects, 2, NavDir::Right), Some(3));
    assert_eq!(pick_control_neighbor(&rects, 0, NavDir::Left), Some(5));
}

#[test]
fn repeated_tab_never_lets_egui_buttons_steal_keyboard_focus() {
    let ctx = egui::Context::default();
    let look = ui_kit::theme::Look::default();
    ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(false, look.accent));
    let mut text = String::new();
    let mut cursor = 0usize;
    let mut search_id = None;

    // Frame 0: render a TextEdit and 4 buttons, focus the TextEdit.
    let _ = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(600., 300.))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let edit = c::text_input(ui, &mut text, c::TextInputSpec::new("q"));
                edit.request_focus();
                search_id = Some(edit.id);
                for label in ["Aa", ".*", "Files", "Folders"] {
                    let _ = c::pill(ui, label, false);
                }
            });
        },
    );
    assert!(c::is_text_input_focused(&ctx));
    assert_eq!(ctx.memory(egui::Memory::focused), search_id);

    // Frames 1..=6: press Tab 6 consecutive times with our focus-disarm guard.
    // Every single Tab must advance our cursor, and egui must NEVER assign Memory::focused()
    // to any of the non-text pill buttons.
    for step in 1..=6 {
        let mut saw_tab = false;
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(600., 300.))),
                events: vec![Event::Key {
                    key: Key::Tab,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| {
                ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                if let Some(id) = ctx.memory(egui::Memory::focused)
                    && !c::is_text_input_id(ctx, id)
                {
                    clear_egui_focus(ctx);
                }
                if consume_tab(ctx).is_some() {
                    saw_tab = true;
                    clear_egui_focus(ctx);
                    cursor = (cursor + 1) % 4;
                }
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = c::text_input(ui, &mut text, c::TextInputSpec::new("q"));
                    for label in ["Aa", ".*", "Files", "Folders"] {
                        let _ = c::pill(ui, label, false);
                    }
                });
            },
        );
        assert!(saw_tab, "Tab press #{step} was dropped");
        assert_eq!(cursor, step % 4, "Tab press #{step} did not advance cursor");
        assert!(
            ctx.memory(egui::Memory::focused).is_none(),
            "Tab press #{step} leaked egui focus to a non-text widget: {:?}",
            ctx.memory(egui::Memory::focused)
        );
        assert!(!c::is_text_input_focused(&ctx));
    }
}

#[test]
fn non_text_button_focus_is_cleared_while_text_input_focus_is_preserved() {
    let ctx = egui::Context::default();
    let look = ui_kit::theme::Look::default();
    ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(false, look.accent));
    let mut text = String::new();
    let mut text_id = None;
    let mut btn_id = None;

    let _ = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(400., 200.))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                text_id = Some(c::text_input(ui, &mut text, c::TextInputSpec::new("addr")).id);
                btn_id = Some(c::secondary(ui, "Detect").id);
            });
        },
    );
    let text_id = text_id.unwrap();
    let btn_id = btn_id.unwrap();

    assert!(c::is_text_input_id(&ctx, text_id));
    assert!(!c::is_text_input_id(&ctx, btn_id));
    assert!(c::text_input_frame_rect(&ctx, text_id).is_some());

    // Simulate egui giving focus to a regular button: our guard must identify and clear it.
    ctx.memory_mut(|m| m.request_focus(btn_id));
    assert!(!c::is_text_input_focused(&ctx));
    if let Some(id) = ctx.memory(egui::Memory::focused)
        && !c::is_text_input_id(&ctx, id)
    {
        clear_egui_focus(&ctx);
    }
    assert!(ctx.memory(egui::Memory::focused).is_none());

    // Real text input focus must be preserved and reported as text_input_focused.
    ctx.memory_mut(|m| m.request_focus(text_id));
    assert!(c::is_text_input_focused(&ctx));
}

#[test]
fn cmd_arrows_jump_list_top_bottom_and_open_item_ignores_repeat() {
    let table = crate::commands::table(
        crate::i18n::Locale::EN,
        &crate::commands::defaults(),
        &crate::commands::ShortcutMap::new(),
        true,
    );
    // Every pane/tab/list/tree/panel shortcut must be editable in Shortcuts settings.
    for cmd in [
        crate::commands::Command::FocusPaneUp,
        crate::commands::Command::FocusPaneDown,
        crate::commands::Command::FocusPaneLeft,
        crate::commands::Command::FocusPaneRight,
        crate::commands::Command::NextPane,
        crate::commands::Command::PrevPane,
        crate::commands::Command::ResizePaneUp,
        crate::commands::Command::ResizePaneDown,
        crate::commands::Command::ResizePaneLeft,
        crate::commands::Command::ResizePaneRight,
        crate::commands::Command::PrevTab,
        crate::commands::Command::NextTab,
        crate::commands::Command::JumpTop,
        crate::commands::Command::JumpBottom,
        crate::commands::Command::ExpandSubtree,
        crate::commands::Command::FocusEventFilter,
        crate::commands::Command::Open(crate::commands::Panel::Search),
    ] {
        assert!(
            cmd.shortcut_id().is_some(),
            "{cmd:?} missing shortcut_id for Shortcuts settings"
        );
    }

    let ctx = egui::Context::default();
    let press = |key, modifiers, repeat| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers,
    };

    // Cmd+Down in Search list jumps to bottom (End) and does NOT trigger OpenItem.
    let mut got_nav = None;
    let mut open_fired = false;
    let _ = ctx.run(
        RawInput {
            events: vec![press(Key::ArrowDown, Modifiers::COMMAND, false)],
            ..Default::default()
        },
        |ctx| {
            got_nav = super::consume_list_key(ctx, &table, crate::app::Panel::Search, true, true);
            open_fired = crate::commands::consume_command(
                ctx,
                &table,
                crate::commands::Command::OpenItem,
                false,
            );
        },
    );
    assert!(matches!(got_nav, Some(super::ListNav::End(false))));
    assert!(!open_fired);

    // Cmd+O triggers OpenItem on first press only, ignoring key auto-repeat.
    let mut first = false;
    let mut second = false;
    let _ = ctx.run(
        RawInput {
            events: vec![
                press(Key::O, Modifiers::COMMAND, false),
                press(Key::O, Modifiers::COMMAND, true),
            ],
            ..Default::default()
        },
        |ctx| {
            first = crate::commands::consume_command(
                ctx,
                &table,
                crate::commands::Command::OpenItem,
                false,
            );
            second = crate::commands::consume_command(
                ctx,
                &table,
                crate::commands::Command::OpenItem,
                false,
            );
        },
    );
    assert!(first);
    assert!(!second);
}

#[test]
fn list_arrow_hold_accelerates_smoothly_and_resets_on_release_or_reversal() {
    // Curve invariants: initial press and tiny lists stay 1-by-1; long holds ramp monotonically;
    // Shift range-selection stays capped at viewport page size.
    assert_eq!(accel_step(0.0, 0, false, 20, 100_000), 1);
    assert_eq!(accel_step(0.05, 1, false, 20, 100_000), 1);
    assert_eq!(accel_step(3.0, 90, false, 20, 20), 1);
    let s1 = accel_step(0.6, 15, false, 20, 100_000);
    let s2 = accel_step(1.4, 40, false, 20, 100_000);
    let s3 = accel_step(2.6, 80, false, 20, 100_000);
    assert!(s1 > 1 && s2 > s1 && s3 > s2, "steps: {s1}, {s2}, {s3}");
    let shift_cap = accel_step(4.0, 120, true, 20, 100_000);
    assert_eq!(shift_cap, 20);

    let ctx = egui::Context::default();
    let tiles = Tiles::new([(
        Node::tile(crate::app::Panel::Search),
        crate::app::Panel::Search,
    )]);
    let table = crate::commands::table(
        crate::i18n::Locale::EN,
        &tiles,
        &crate::commands::ShortcutMap::default(),
        true,
    );
    let key_ev = |key, pressed, repeat| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    };

    // Frame 0 (t=0.0s): initial press -> step 1, repeat = false.
    let mut step = 0;
    let mut is_rep = true;
    let _ = ctx.run(
        RawInput {
            time: Some(0.0),
            events: vec![key_ev(Key::ArrowDown, true, false)],
            ..Default::default()
        },
        |ctx| {
            super::sync_list_accel_release(ctx, Some(crate::app::Panel::Search));
            if let Some(super::ListNav::Down(mv)) =
                super::consume_list_key(ctx, &table, crate::app::Panel::Search, true, true)
            {
                step = mv.step(20, 50_000);
                is_rep = mv.repeat;
            }
        },
    );
    assert_eq!(step, 1);
    assert!(!is_rep);

    // Simulate OS InitialKeyRepeat delay (0.45s), then 45 repeats at 35 ms intervals (~1.58s).
    let mut max_step = 1;
    let mut t = 0.45;
    for _ in 0..45 {
        let _ = ctx.run(
            RawInput {
                time: Some(t),
                events: vec![key_ev(Key::ArrowDown, true, true)],
                ..Default::default()
            },
            |ctx| {
                super::sync_list_accel_release(ctx, Some(crate::app::Panel::Search));
                if let Some(super::ListNav::Down(mv)) =
                    super::consume_list_key(ctx, &table, crate::app::Panel::Search, true, true)
                {
                    let cur = mv.step(20, 50_000);
                    assert!(mv.repeat);
                    assert!(
                        cur >= max_step,
                        "expected monotonic ramp: {cur} < {max_step}"
                    );
                    max_step = cur;
                }
            },
        );
        t += 0.035;
    }
    assert!(
        max_step >= 15,
        "expected significant acceleration, got {max_step}"
    );

    // Reversing direction to ArrowUp immediately resets step back to 1.
    let mut rev_step = 0;
    let _ = ctx.run(
        RawInput {
            time: Some(t + 0.035),
            events: vec![
                key_ev(Key::ArrowDown, false, false),
                key_ev(Key::ArrowUp, true, false),
            ],
            ..Default::default()
        },
        |ctx| {
            assert!(super::sync_list_accel_release(
                ctx,
                Some(crate::app::Panel::Search)
            ));
            if let Some(super::ListNav::Up(mv)) =
                super::consume_list_key(ctx, &table, crate::app::Panel::Search, true, true)
            {
                rev_step = mv.step(20, 50_000);
            }
        },
    );
    assert_eq!(rev_step, 1);
}

#[test]
fn fast_repeat_scroll_locks_viewport_to_selection_row() {
    let ctx = egui::Context::default();
    let look = ui_kit::theme::Look::default();
    ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(false, look.accent));
    let table = crate::commands::table(
        crate::i18n::Locale::EN,
        &crate::commands::defaults(),
        &crate::commands::ShortcutMap::new(),
        true,
    );
    let key_ev = |key: Key, pressed: bool, repeat: bool| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    };

    let list_id = egui::Id::new("fast-repeat-list");
    let spring_id = list_id.with("scroll-spring");
    let glide_id = ui_kit::components::list_selection_glide_id(list_id);
    let row_h = 28.0_f32;
    let viewport = 280.0_f32;
    let max_scroll = 500.0 * f64::from(row_h) - f64::from(viewport);
    let mut offset = 0.0_f64;
    let mut row = 8_usize;
    let mut saw_smooth_glide = false;

    for step in 0..24_usize {
        let t = step as f64 * (1.0 / 60.0);
        let repeat = step > 0;
        let _ = ctx.run(
            RawInput {
                time: Some(t),
                events: vec![key_ev(Key::ArrowDown, true, repeat)],
                ..Default::default()
            },
            |ctx| {
                let nav = super::consume_list_key(ctx, &table, crate::app::Panel::Search, true, true);
                if let Some(super::ListNav::Down(vm)) = nav {
                    row = (row + vm.step(10, 500)).min(499);
                }
                let metrics = crate::panels::ScrollMetrics {
                    offset,
                    viewport,
                    rect: Rect::from_min_size(pos2(0., 0.), vec2(500., viewport)),
                };
                crate::panels::chase_row_scroll(ctx, list_id, spring_id, metrics, row, row_h);
                if let Some(next_off) = crate::panels::step_row_scroll(
                    ctx,
                    list_id,
                    spring_id,
                    Some(row),
                    row_h,
                    viewport,
                    max_scroll,
                ) {
                    offset = next_off;
                }
                let max_jump = (f64::from(viewport) * 0.85)
                    .clamp(f64::from(row_h) * 4., f64::from(row_h) * 14.);
                let frame = ui_kit::motion::ScalarTrack::glide_list_selection(
                    ctx,
                    glide_id,
                    row as f64 * f64::from(row_h),
                    max_jump,
                );
                let sel_y = frame.y;
                let target_y = row as f64 * f64::from(row_h);
                if step >= 2 && (target_y - sel_y).abs() > 1.0 {
                    saw_smooth_glide = true;
                }
                assert!(
                    sel_y >= offset - 0.5
                        && sel_y + f64::from(row_h) <= offset + f64::from(viewport) + 0.5,
                    "step {step}: gliding selection [{sel_y}..{}] drifted outside viewport [{offset}..{}]",
                    sel_y + f64::from(row_h),
                    offset + f64::from(viewport)
                );
            },
        );
    }
    assert!(
        saw_smooth_glide,
        "held arrow repeat should glide smoothly instead of teleporting"
    );
}

#[test]
fn keyboard_skips_expired_neighbors_in_both_directions() {
    use super::list::{ListNav, VerticalMove};
    let key = VerticalMove {
        shift: true,
        repeat: false,
        events: 1,
        ramp_secs: 0.,
        repeats: 0,
    };
    let valid = |row| matches!(row, 1 | 4);
    assert_eq!(
        ListNav::Down(key).live_target(Some(1), 5, 6, valid),
        Some((4, true, false))
    );
    assert_eq!(
        ListNav::Up(key).live_target(Some(4), 5, 6, valid),
        Some((1, true, false))
    );
    assert_eq!(
        ListNav::Home(false).live_target(None, 5, 6, valid),
        Some((1, false, false))
    );
    assert_eq!(
        ListNav::End(false).live_target(None, 5, 6, valid),
        Some((4, false, false))
    );
    assert_eq!(ListNav::Down(key).live_target(None, 5, 6, |_| false), None);
    for (nav, gap, expected) in [
        (ListNav::Down(key), 3, 3),
        (ListNav::Up(key), 3, 2),
        (ListNav::Down(key), 6, 5),
        (ListNav::Up(key), 0, 0),
    ] {
        let from = nav.after_removal(gap, 6);
        assert_eq!(
            nav.live_target(from, 5, 6, |_| true),
            Some((expected, true, false))
        );
    }
}
