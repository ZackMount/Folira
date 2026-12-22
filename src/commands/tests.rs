use super::{
    Binding, Command, Group, Node, Panel, ShortcutMap, defaults, format_global_hotkey, pressed,
    table,
};
use crate::i18n::Locale;
use std::collections::HashSet;

#[test]
fn menus_palette_and_keys_share_unique_commands_in_both_locales() {
    let tiles = defaults();
    assert!(tiles.valid());
    let empty = ShortcutMap::new();
    let en = table(Locale::EN, &tiles, &empty, true);
    let zh = table(
        Locale::by_code("zh-CN").expect("zh-CN"),
        &tiles,
        &empty,
        true,
    );
    assert_eq!(en.len(), zh.len());
    let mut commands = HashSet::new();
    for (i, (a, b)) in en.iter().zip(&zh).enumerate() {
        assert_eq!(a.command, b.command);
        assert!(commands.insert(a.command));
        assert_ne!(a.label, b.label);
        assert_eq!(a.hint("global"), b.hint("global"));
        if let Some(binding) = a.binding {
            for other in &en[..i] {
                if a.command.conflicts_with(other.command) {
                    assert_ne!(
                        other.binding.map(|x| x.accelerator().id()),
                        Some(binding.accelerator().id()),
                        "default shortcut collision between {:?} and {:?}",
                        a.command,
                        other.command
                    );
                }
            }
        }
    }
    for i in 0..9 {
        assert!(commands.contains(&Command::Workspace(i)));
    }
}

#[test]
fn only_explicit_result_navigation_keeps_its_g_shortcuts() {
    use super::SearchTool;
    use egui::{Key, Modifiers};
    let specs = table(Locale::EN, &defaults(), &ShortcutMap::new(), true);
    let action = |mods| {
        specs
            .iter()
            .find(|s| s.matches_event(Key::G, mods))
            .map(|s| s.command)
    };
    assert_eq!(action(Modifiers::COMMAND), None);
    assert_eq!(
        action(Modifiers::COMMAND | Modifiers::SHIFT),
        Some(Command::SearchTool(SearchTool::Locate))
    );
    assert_eq!(
        action(Modifiers::COMMAND | Modifiers::ALT),
        Some(Command::SearchTool(SearchTool::Exact))
    );
}

#[test]
fn dynamic_workspaces_sync_commands_after_add_rename_and_delete() {
    let mut tiles = defaults();
    tiles.rename_space(0, "Finder");
    assert!(tiles.remove_space(1));
    for n in 0..10 {
        tiles.add_space(
            format!("Extra {n}"),
            Some(Node::tile(Panel::Search)),
            Some(Panel::Search),
        );
    }
    assert_eq!(tiles.len(), 13);
    let en = table(Locale::EN, &tiles, &ShortcutMap::new(), false);
    let ws_specs: Vec<_> = en
        .iter()
        .filter(|s| matches!(s.command, Command::Workspace(_)))
        .collect();
    // Fixed 9 positional slots (Layout 1..9) even when 13 layouts exist.
    assert_eq!(ws_specs.len(), 9);
    assert!(ws_specs[0].label.contains("Layout 1"));
    assert!(ws_specs[0].hint("").contains('1'));
    assert!(ws_specs[8].label.contains("Layout 9"));
    assert!(ws_specs[8].hint("").contains('9'));
    assert!(ws_specs.iter().all(|s| s.enabled));

    // When fewer than 9 layouts exist, slots beyond `tiles.len()` remain visible in settings
    // for binding customization but disabled for execution.
    let small = defaults();
    let small_table = table(Locale::EN, &small, &ShortcutMap::new(), false);
    assert!(
        small_table
            .iter()
            .any(|s| s.command == Command::Workspace(3) && s.enabled)
    );
    assert!(
        small_table
            .iter()
            .any(|s| s.command == Command::Workspace(4) && !s.enabled)
    );
}

#[test]
fn custom_shortcuts_override_dispatch_and_round_trip_serde() {
    let mut overrides = ShortcutMap::new();
    let custom = Binding::from_event(
        egui::Key::P,
        egui::Modifiers {
            command: true,
            shift: true,
            ..Default::default()
        },
    )
    .expect("valid key");
    overrides.insert(Command::Theme.shortcut_id().expect("id"), Some(custom));
    let json = serde_json::to_string(&overrides).expect("serialize");
    let restored: ShortcutMap = serde_json::from_str(&json).expect("deserialize");
    let specs = table(Locale::EN, &defaults(), &restored, false);
    let theme = specs
        .iter()
        .find(|s| s.command == Command::Theme)
        .expect("theme");
    assert_eq!(theme.binding, Some(custom));
    assert!(theme.customized());
    assert_eq!(theme.hint(""), "⇧⌘P");
    assert_eq!(format_global_hotkey("Alt+Space"), "⌥Space");
}

#[test]
fn dispatch_consumes_a_press_once_and_ignores_repeats() {
    let ctx = egui::Context::default();
    let table = table(Locale::EN, &defaults(), &ShortcutMap::new(), false);
    let event = |repeat| egui::Event::Key {
        key: egui::Key::R,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: egui::Modifiers::COMMAND,
    };
    let input = egui::RawInput {
        events: vec![event(false), event(true)],
        ..Default::default()
    };
    let mut got = vec![];
    drop(ctx.run(input, |ctx| {
        got.extend(pressed(ctx, &table, false));
        got.extend(pressed(ctx, &table, false));
    }));
    assert_eq!(got, [Command::Rescan]);
}

#[test]
fn system_close_and_quit_shortcuts_are_not_customizable_but_stay_protected() {
    assert_eq!(Command::Hide.shortcut_id(), None);
    assert_eq!(Command::Quit.shortcut_id(), None);
    let specs = table(Locale::EN, &defaults(), &ShortcutMap::new(), false);
    let hide = specs
        .iter()
        .find(|s| s.command == Command::Hide)
        .expect("hide");
    let quit = specs
        .iter()
        .find(|s| s.command == Command::Quit)
        .expect("quit");
    assert_eq!(hide.hint(""), "⌘W");
    assert_eq!(quit.hint(""), "⌘Q");
}

#[test]
fn file_view_panels_window_and_monitor_commands_all_have_default_shortcuts() {
    let specs = table(Locale::EN, &defaults(), &ShortcutMap::new(), true);
    for spec in &specs {
        if matches!(
            spec.group,
            Group::File | Group::View | Group::Map | Group::Panels | Group::Window | Group::Monitor
        ) {
            assert!(
                spec.binding.is_some(),
                "missing default shortcut for {:?} in {:?}",
                spec.command,
                spec.group
            );
            assert!(
                spec.command.shortcut_id().is_some(),
                "missing shortcut_id for {:?}",
                spec.command
            );
        }
    }
    let open = specs
        .iter()
        .find(|s| s.command == Command::OpenItem)
        .expect("open");
    assert!(open.matches_event(egui::Key::O, egui::Modifiers::COMMAND));
    assert!(open.matches_event(egui::Key::Enter, egui::Modifiers::NONE));
    let panels: Vec<_> = specs.iter().filter(|s| s.group == Group::Panels).collect();
    assert_eq!(panels.len(), Panel::ALL.len());
    assert_eq!(panels[0].hint(""), "⌥⌘1");
    assert_eq!(panels[8].hint(""), "⌥⌘9");
}

#[test]
fn clipboard_events_dispatch_file_commands_only_outside_text_inputs() {
    let ctx = egui::Context::default();
    let specs = table(Locale::EN, &defaults(), &ShortcutMap::new(), true);
    let run = |blocked: bool, focused: bool| {
        let mut fired = Vec::new();
        let _ = ctx.run(
            egui::RawInput {
                focused,
                events: vec![
                    egui::Event::Copy,
                    egui::Event::Cut,
                    egui::Event::Paste("photo.png".into()),
                ],
                ..Default::default()
            },
            |ctx| {
                fired = pressed(ctx, &specs, blocked);
            },
        );
        fired
    };
    assert_eq!(
        run(false, true),
        vec![Command::CopyFiles, Command::CutFiles, Command::PasteFiles]
    );
    assert_eq!(run(true, true), Vec::new());
    // When an auxiliary window (e.g. Preferences) holds focus, the unfocused root viewport
    // must never steal clipboard events.
    assert_eq!(run(false, false), Vec::new());
    // Standard text-editing shortcuts are always display-only in NSMenu.
    for cmd in [
        Command::CopyFiles,
        Command::CutFiles,
        Command::PasteFiles,
        Command::SelectAll,
    ] {
        let spec = specs.iter().find(|s| s.command == cmd).expect("spec");
        let hint = spec
            .binding
            .expect("binding")
            .menu_key_hint(cmd.yields_to_text_input());
        assert!(
            hint.display_only,
            "{cmd:?} must stay display-only in NSMenu"
        );
    }
}

#[test]
fn map_camera_shortcuts_are_customizable_and_isolated_from_tree_expand() {
    let mut overrides = ShortcutMap::new();
    let pan_w = Binding::from_event(egui::Key::W, egui::Modifiers::NONE).expect("W");
    overrides.insert(Command::MapPanUp.shortcut_id().expect("id"), Some(pan_w));
    let specs = table(Locale::EN, &defaults(), &overrides, false);
    let map_specs: Vec<_> = specs.iter().filter(|s| s.group == Group::Map).collect();
    assert_eq!(map_specs.len(), 7);
    assert!(
        !Command::MapPanRight.conflicts_with(Command::ExpandSubtree),
        "Panel::Map pan right must not conflict with Panel::Tree expand subtree"
    );
    assert!(
        Command::MapZoomIn.conflicts_with(Command::MapZoomOut),
        "Map camera shortcuts must still conflict with one another"
    );
    let pan_up = specs
        .iter()
        .find(|s| s.command == Command::MapPanUp)
        .expect("map_pan_up");
    assert_eq!(pan_up.binding, Some(pan_w));
    assert!(pan_up.customized());
    assert!(Command::MapPanUp.allows_bare_key());
    assert!(Command::MapPanUp.handled_by_navigation());
}

#[test]
fn page_shortcuts_reach_only_the_focused_window_and_exact_binding() {
    use egui::{Event, Key, Modifiers, RawInput};
    let table = table(Locale::EN, &defaults(), &ShortcutMap::new(), true);
    let cmd = Modifiers::COMMAND;
    let option_cmd = cmd | Modifiers::ALT;
    let event = |key, modifiers| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };

    // An AppKit key equivalent fires before an auxiliary viewport sees
    // KeyDown. Verify the same hints the native menu receives.
    for spec in &table {
        if matches!(
            spec.command,
            Command::Workspace(_) | Command::Rescan | Command::FocusSearch
        ) {
            let b = spec.binding.expect("default keyboard binding");
            assert!(
                b.menu_key_hint(spec.command.yields_to_text_input())
                    .display_only
            );
        }
    }
    assert!(
        !Binding::from_event(Key::Num2, option_cmd)
            .unwrap()
            .menu_key_hint(false)
            .display_only
    );
    let run = |focused| {
        let ctx = egui::Context::default();
        let mut selected = Vec::new();
        let raw = RawInput {
            focused,
            events: vec![
                event(Key::Num2, cmd),
                event(Key::F, cmd),
                event(Key::R, cmd),
            ],
            ..RawInput::default()
        };
        drop(ctx.run(raw, |ctx| {
            selected = pressed(ctx, &table, false);
        }));
        selected
    };
    assert_eq!(
        run(true),
        [Command::Workspace(1), Command::FocusSearch, Command::Rescan]
    );
    assert_eq!(run(false), Vec::new());
    let mut input = egui::InputState::default();
    input.events = vec![
        event(Key::Num2, option_cmd),
        event(Key::Num2, cmd),
        event(Key::Num3, cmd),
    ];
    assert_eq!(super::take_page(&mut input, &["a", "b"]), Some("b"));
    assert_eq!(input.events, [event(Key::Num2, option_cmd)]);
}
