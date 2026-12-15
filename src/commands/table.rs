use super::{
    Binding, Command, Group, Panel, ShortcutMap, Spec,
    bindings::{binding, binding_alt, binding_cmd_alt, binding_cmd_alt_shift, binding_ctrl},
};
use crate::i18n::{Locale, Strings};
use ui_kit::tiles::Tiles;

const WORKSPACE_KEYS: [egui::Key; 9] = [
    egui::Key::Num1,
    egui::Key::Num2,
    egui::Key::Num3,
    egui::Key::Num4,
    egui::Key::Num5,
    egui::Key::Num6,
    egui::Key::Num7,
    egui::Key::Num8,
    egui::Key::Num9,
];

pub fn workspace_name(tiles: &Tiles<Panel>, index: usize, s: &Strings) -> String {
    if let Some(custom) = tiles.space_name(index) {
        return custom.to_owned();
    }
    if let Some(preset) = tiles.space_preset(index)
        && let Some(&label) = s.workspaces().get(usize::from(preset))
    {
        return label.to_owned();
    }
    format!("{} {}", s.layout_prefix, index + 1)
}

fn resolve_binding(
    command: Command,
    default_binding: Option<Binding>,
    overrides: &ShortcutMap,
) -> Option<Binding> {
    if let Some(id) = command.shortcut_id()
        && let Some(&custom) = overrides.get(&id)
    {
        return custom;
    }
    default_binding
}

pub fn table(
    locale: Locale,
    tiles: &Tiles<Panel>,
    overrides: &ShortcutMap,
    selected: bool,
) -> Vec<Spec> {
    use Command::{
        About, CheckUpdates, Clear, Close, Detach, DockAll, Hide, Maximize, NewWorkspace,
        NextWorkspace, Notifications, Open, PermissionGuide, Preferences, PrevWorkspace, Privacy,
        Probe, Quit, Reset, Summon, Theme, Workspace,
    };
    use Group::{App, Panels, View, Window};
    use egui::Key;
    let s = locale.strings();
    let mut rows = vec![];
    let mut add = |command, group, label: String, default_binding| {
        let enabled = match command {
            Maximize | Detach | Close => tiles.focused().is_some(),
            DockAll => tiles.has_windows(),
            Workspace(i) => i < tiles.len(),
            NextWorkspace | PrevWorkspace => tiles.len() > 1,
            cmd if cmd.file() => selected,
            _ => true,
        };
        let active_binding = resolve_binding(command, default_binding, overrides);
        let alternate = (command == Command::FocusSearch && active_binding == default_binding)
            .then_some(binding(Key::Slash, false, false));
        rows.push(Spec {
            command,
            group,
            label,
            binding: active_binding,
            default_binding,
            enabled,
            alternate,
        });
    };
    let cmd = |key| Some(binding(key, false, true));
    let shift = |key| Some(binding(key, true, true));
    let opt_cmd = |key| Some(binding_cmd_alt(key));
    let opt_shift_cmd = |key| Some(binding_cmd_alt_shift(key));
    add(
        Command::FocusSearch,
        View,
        s.focus_search.into(),
        cmd(Key::F),
    );
    add(
        Command::ToggleHttpServer,
        View,
        s.toggle_http.into(),
        shift(Key::H),
    );
    add(Command::Rescan, View, s.rescan.into(), cmd(Key::R));
    add(About, App, s.about.into(), None);
    add(CheckUpdates, App, s.check_updates.into(), shift(Key::U));
    add(Preferences, App, s.prefs.into(), cmd(Key::Comma));
    add(Summon, App, s.summon.into(), None);
    add(Hide, App, s.hide.into(), cmd(Key::W));
    add(Quit, App, s.quit.into(), cmd(Key::Q));
    add(Theme, View, s.theme.into(), shift(Key::T));
    add(Notifications, View, s.notifications.into(), shift(Key::N));
    add(Clear, View, s.clear.into(), opt_shift_cmd(Key::N));
    // Expose fixed positional Layout 1..9 shortcut slots (⌘1..⌘9); layouts beyond 9 are
    // switched via the scrollable bar or Next/Previous layout commands without cluttering settings.
    for (i, key) in WORKSPACE_KEYS.into_iter().enumerate() {
        let slot_name = format!("{} {}", s.layout_prefix, i + 1);
        add(Workspace(i), View, locale.workspace(&slot_name), cmd(key));
    }
    add(NewWorkspace, View, s.new_workspace.into(), cmd(Key::T));
    add(Probe, View, s.probe.into(), opt_cmd(Key::R));
    add(Privacy, View, s.settings.into(), opt_cmd(Key::Comma));
    add(
        PermissionGuide,
        View,
        s.fda_guide_title.into(),
        opt_shift_cmd(Key::Comma),
    );
    for (panel, key) in Panel::ALL.into_iter().zip(WORKSPACE_KEYS) {
        add(
            Open(panel),
            Panels,
            locale.show_panel(panel.describe(s).0),
            opt_cmd(key),
        );
    }
    let maximize = if tiles.maximized() {
        s.restore
    } else {
        s.maximize
    };
    add(Maximize, Window, maximize.into(), shift(Key::F));
    add(Detach, Window, s.detach.into(), shift(Key::P));
    add(Close, Window, s.close.into(), shift(Key::W));
    add(DockAll, Window, s.dock_all.into(), shift(Key::M));
    add(Reset, Window, s.reset.into(), opt_shift_cmd(Key::R));
    rows.extend(search_commands(s, overrides, selected));
    rows.extend(nav_commands(s, overrides, tiles.len() > 1));
    rows.extend(pane_nav_commands(s, overrides));
    rows.extend(map_commands(s, overrides));
    rows.extend(file_commands(s, overrides, selected));
    rows.extend(event_commands(s, overrides));
    rows
}

pub fn capture_label(table: &mut [Spec], s: &Strings, active: bool) {
    if active {
        table
            .iter_mut()
            .find(|spec| spec.command == Command::Deep)
            .expect("deep command")
            .label = s.stop_io.into();
    }
}

fn nav_commands(
    s: &Strings,
    overrides: &ShortcutMap,
    multi_ws: bool,
) -> impl Iterator<Item = Spec> {
    use Command::{
        DiskBack, DiskForward, DiskUp, NextWorkspace, PrevWorkspace, SelectAll, ZoomIn, ZoomOut,
        ZoomReset,
    };
    use egui::Key;
    let cmd = |key| Some(binding(key, false, true));
    [
        (
            DiskBack,
            Group::View,
            s.disk_back,
            cmd(Key::OpenBracket),
            true,
        ),
        (
            DiskForward,
            Group::View,
            s.disk_forward,
            cmd(Key::CloseBracket),
            true,
        ),
        (DiskUp, Group::View, s.disk_up, cmd(Key::ArrowUp), true),
        (
            Command::JumpTop,
            Group::Navigation,
            s.jump_top,
            cmd(Key::ArrowUp),
            true,
        ),
        (
            Command::JumpBottom,
            Group::Navigation,
            s.jump_bottom,
            cmd(Key::ArrowDown),
            true,
        ),
        (
            Command::ExpandSubtree,
            Group::Navigation,
            s.expand_subtree,
            Some(binding(Key::ArrowRight, true, false)),
            true,
        ),
        (
            NextWorkspace,
            Group::View,
            s.next_workspace,
            Some(binding_ctrl(Key::Tab, false)),
            multi_ws,
        ),
        (
            PrevWorkspace,
            Group::View,
            s.prev_workspace,
            Some(binding_ctrl(Key::Tab, true)),
            multi_ws,
        ),
        (ZoomIn, Group::View, s.zoom_in, cmd(Key::Equals), true),
        (ZoomOut, Group::View, s.zoom_out, cmd(Key::Minus), true),
        (ZoomReset, Group::View, s.zoom_reset, cmd(Key::Num0), true),
        (SelectAll, Group::File, s.select_all, cmd(Key::A), true),
    ]
    .into_iter()
    .map(
        move |(command, group, label, default_binding, enabled)| Spec {
            command,
            group,
            label: label.into(),
            binding: resolve_binding(command, default_binding, overrides),
            default_binding,
            alternate: None,
            enabled,
        },
    )
}

fn pane_nav_commands(s: &Strings, overrides: &ShortcutMap) -> impl Iterator<Item = Spec> {
    use Command::{
        FocusPaneDown, FocusPaneLeft, FocusPaneRight, FocusPaneUp, NextPane, NextTab, PrevPane,
        PrevTab, ResizePaneDown, ResizePaneLeft, ResizePaneRight, ResizePaneUp,
    };
    use egui::Key;
    [
        (
            FocusPaneUp,
            s.focus_pane_up,
            binding_alt(Key::ArrowUp, false),
        ),
        (
            FocusPaneDown,
            s.focus_pane_down,
            binding_alt(Key::ArrowDown, false),
        ),
        (
            FocusPaneLeft,
            s.focus_pane_left,
            binding_alt(Key::ArrowLeft, false),
        ),
        (
            FocusPaneRight,
            s.focus_pane_right,
            binding_alt(Key::ArrowRight, false),
        ),
        (NextPane, s.next_pane, binding_alt(Key::Tab, false)),
        (PrevPane, s.prev_pane, binding_alt(Key::Tab, true)),
        (
            ResizePaneUp,
            s.resize_pane_up,
            binding_alt(Key::ArrowUp, true),
        ),
        (
            ResizePaneDown,
            s.resize_pane_down,
            binding_alt(Key::ArrowDown, true),
        ),
        (
            ResizePaneLeft,
            s.resize_pane_left,
            binding_alt(Key::ArrowLeft, true),
        ),
        (
            ResizePaneRight,
            s.resize_pane_right,
            binding_alt(Key::ArrowRight, true),
        ),
        (PrevTab, s.prev_tab, binding_cmd_alt(Key::OpenBracket)),
        (NextTab, s.next_tab, binding_cmd_alt(Key::CloseBracket)),
    ]
    .into_iter()
    .map(move |(command, label, default_binding)| Spec {
        command,
        group: Group::Navigation,
        label: label.into(),
        binding: resolve_binding(command, Some(default_binding), overrides),
        default_binding: Some(default_binding),
        alternate: None,
        enabled: true,
    })
}

fn map_commands(s: &Strings, overrides: &ShortcutMap) -> impl Iterator<Item = Spec> {
    use Command::{
        MapPanDown, MapPanLeft, MapPanRight, MapPanUp, MapZoomIn, MapZoomOut, MapZoomReset,
    };
    use egui::Key;
    let bare = |key| binding(key, false, false);
    let shift = |key| binding(key, true, false);
    [
        (MapZoomIn, s.map_zoom_in, bare(Key::Equals)),
        (MapZoomOut, s.map_zoom_out, bare(Key::Minus)),
        (MapZoomReset, s.map_zoom_reset, bare(Key::Num0)),
        (MapPanUp, s.map_pan_up, shift(Key::ArrowUp)),
        (MapPanDown, s.map_pan_down, shift(Key::ArrowDown)),
        (MapPanLeft, s.map_pan_left, shift(Key::ArrowLeft)),
        (MapPanRight, s.map_pan_right, shift(Key::ArrowRight)),
    ]
    .into_iter()
    .map(move |(command, label, default_binding)| Spec {
        command,
        group: Group::Map,
        label: label.into(),
        binding: resolve_binding(command, Some(default_binding), overrides),
        default_binding: Some(default_binding),
        alternate: None,
        enabled: true,
    })
}

fn file_commands(
    s: &Strings,
    overrides: &ShortcutMap,
    selected: bool,
) -> impl Iterator<Item = Spec> {
    use egui::Key;
    let cmd = |key| Some(binding(key, false, true));
    let shift = |key| Some(binding(key, true, true));
    let bare = |key| Some(binding(key, false, false));
    [
        (Command::OpenItem, s.open, cmd(Key::O), selected),
        (Command::QuickLook, s.quick_look, bare(Key::Space), selected),
        (Command::Reveal, s.reveal, cmd(Key::Enter), selected),
        (Command::CopyFiles, s.copy_files, cmd(Key::C), selected),
        (Command::CutFiles, s.cut_files, cmd(Key::X), selected),
        (Command::PasteFiles, s.paste_files, cmd(Key::V), true),
        (Command::CopyPaths, s.copy_path, shift(Key::C), selected),
        (Command::Analyze, s.analyze, shift(Key::D), selected),
        (
            Command::ShareFolder,
            s.share_folder,
            shift(Key::S),
            selected,
        ),
        (
            Command::Exclude,
            s.exclude_from_index,
            shift(Key::X),
            selected,
        ),
        (
            Command::RestoreFromTrash,
            s.put_back,
            shift(Key::R),
            selected,
        ),
        (Command::Trash, s.trash, cmd(Key::Backspace), selected),
    ]
    .into_iter()
    .map(move |(command, label, default_binding, enabled)| {
        let active_binding = resolve_binding(command, default_binding, overrides);
        let alternate = (command == Command::OpenItem && active_binding == default_binding)
            .then_some(binding(Key::Enter, false, false));
        Spec {
            command,
            group: Group::File,
            label: label.into(),
            binding: active_binding,
            default_binding,
            alternate,
            enabled,
        }
    })
}

fn event_commands(s: &Strings, overrides: &ShortcutMap) -> impl Iterator<Item = Spec> {
    use egui::Key;
    let shift = |key| Some(binding(key, true, true));
    let opt_cmd = |key| Some(binding_cmd_alt(key));
    let opt_shift_cmd = |key| Some(binding_cmd_alt_shift(key));
    [
        (
            Command::FocusEventFilter,
            s.focus_event_filter,
            opt_cmd(Key::F),
        ),
        (Command::EventPause, s.toggle_pause, opt_cmd(Key::P)),
        (Command::EventFollow, s.follow, opt_cmd(Key::L)),
        (Command::EventClear, s.clear_events, opt_cmd(Key::K)),
        (Command::ExportCsv, s.export_csv, shift(Key::E)),
        (Command::ExportJson, s.export_json, opt_shift_cmd(Key::E)),
        (Command::Deep, s.deep, shift(Key::I)),
    ]
    .into_iter()
    .map(move |(command, label, default_binding)| Spec {
        command,
        label: label.into(),
        group: Group::Monitor,
        binding: resolve_binding(command, default_binding, overrides),
        default_binding,
        alternate: None,
        enabled: true,
    })
}

fn search_commands(
    s: &Strings,
    overrides: &ShortcutMap,
    selected: bool,
) -> impl Iterator<Item = Spec> {
    super::SearchTool::ALL.into_iter().map(move |tool| {
        let command = Command::SearchTool(tool);
        let default_binding = Some(tool.binding());
        Spec {
            command,
            group: if tool.needs_item() {
                Group::File
            } else {
                Group::View
            },
            label: tool.label(s).into(),
            binding: resolve_binding(command, default_binding, overrides),
            default_binding,
            enabled: !tool.needs_item() || selected,
            alternate: None,
        }
    })
}
