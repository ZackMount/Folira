use crate::i18n::{Locale, Strings};
use muda::accelerator::{Accelerator, Code, Modifiers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ui_kit::{
    components::Icon,
    tiles::{Axis, Node, Tiles},
};

pub type ShortcutMap = BTreeMap<String, Option<Binding>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Panel {
    Volumes,
    Search,
    Inspector,
    Tree,
    Extensions,
    Map,
    Events,
    Server,
    Transfers,
}

impl Panel {
    pub const ALL: [Self; 9] = [
        Self::Volumes,
        Self::Search,
        Self::Inspector,
        Self::Tree,
        Self::Extensions,
        Self::Map,
        Self::Events,
        Self::Server,
        Self::Transfers,
    ];
    pub fn describe(self, s: &Strings) -> (&'static str, Icon) {
        match self {
            Self::Volumes => (s.volumes, Icon::Stack),
            Self::Search => (s.search, Icon::Search),
            Self::Inspector => (s.inspector, Icon::Info),
            Self::Tree => (s.tree, Icon::Folder),
            Self::Extensions => (s.extensions, Icon::Stack),
            Self::Map => (s.map, Icon::Grid),
            Self::Events => (s.events, Icon::Pulse),
            Self::Server => (s.server, Icon::Globe),
            Self::Transfers => (s.transfers, Icon::Share),
        }
    }
}

pub fn defaults() -> Tiles<Panel> {
    use Axis::{Across, Down};
    use Panel::{Events, Extensions, Inspector, Map, Search, Server, Transfers, Tree, Volumes};
    let t = Node::tile;
    let split = Node::split;
    Tiles::new([
        (
            split(
                Across,
                0.165,
                t(Volumes),
                split(Across, 0.765, t(Search), t(Inspector)),
            ),
            Search,
        ),
        (
            split(
                Across,
                0.78,
                split(
                    Down,
                    0.48,
                    split(Across, 0.705, t(Tree), t(Extensions)),
                    t(Map),
                ),
                t(Inspector),
            ),
            Tree,
        ),
        (t(Events), Events),
        (split(Across, 0.36, t(Server), t(Transfers)), Server),
    ])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    ToggleHttpServer,
    ShareFolder,
    EventPause,
    EventFollow,
    EventClear,
    ExportCsv,
    ExportJson,
    Deep,
    FocusSearch,
    Rescan,
    DiskBack,
    DiskForward,
    DiskUp,
    JumpTop,
    JumpBottom,
    ExpandSubtree,
    FocusEventFilter,
    FocusPaneUp,
    FocusPaneDown,
    FocusPaneLeft,
    FocusPaneRight,
    NextPane,
    PrevPane,
    ResizePaneUp,
    ResizePaneDown,
    ResizePaneLeft,
    ResizePaneRight,
    PrevTab,
    NextTab,
    NextWorkspace,
    PrevWorkspace,
    SelectAll,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    OpenItem,
    Reveal,
    CopyFiles,
    CopyPaths,
    QuickLook,
    Trash,
    Analyze,
    Summon,
    Hide,
    Quit,
    About,
    CheckUpdates,
    Preferences,
    Theme,
    Notifications,
    Clear,
    Workspace(usize),
    Open(Panel),
    Maximize,
    Detach,
    Close,
    DockAll,
    Reset,
    Probe,
    Privacy,
    PermissionGuide,
    NewWorkspace,
}

impl Command {
    pub const FILE: [Self; 8] = [
        Self::ShareFolder,
        Self::OpenItem,
        Self::Reveal,
        Self::QuickLook,
        Self::CopyFiles,
        Self::CopyPaths,
        Self::Analyze,
        Self::Trash,
    ];
    pub fn file(self) -> bool {
        Self::FILE.contains(&self)
    }
    pub fn is_pane_nav(self) -> bool {
        matches!(
            self,
            Self::FocusPaneUp
                | Self::FocusPaneDown
                | Self::FocusPaneLeft
                | Self::FocusPaneRight
                | Self::NextPane
                | Self::PrevPane
                | Self::ResizePaneUp
                | Self::ResizePaneDown
                | Self::ResizePaneLeft
                | Self::ResizePaneRight
                | Self::PrevTab
                | Self::NextTab
        )
    }
    /// Commands dispatched directly by the context-aware keyboard navigator rather than the
    /// generic fallback pass in [`pressed`].
    pub fn handled_by_navigation(self) -> bool {
        self.is_pane_nav() || matches!(self, Self::JumpTop | Self::JumpBottom | Self::ExpandSubtree)
    }
    /// Commands whose shortcuts overlap standard macOS text-editing keys (`⌘A`, `⌘C`, `⌘↑`,
    /// `Enter`, `Space`, `⌘⌫`, `⌥Arrows`) and therefore yield whenever a text field has focus
    /// (and are not registered as `AppKit` menu bar accelerators).
    pub fn yields_to_text_input(self) -> bool {
        self.file()
            || self.is_pane_nav()
            || matches!(
                self,
                Self::SelectAll
                    | Self::DiskUp
                    | Self::JumpTop
                    | Self::JumpBottom
                    | Self::ExpandSubtree
            )
    }
    /// Whether this command may be bound to a bare key (or Shift+key without Cmd/Opt/Ctrl).
    pub fn allows_bare_key(self) -> bool {
        self.file()
            || matches!(
                self,
                Self::DiskUp
                    | Self::JumpTop
                    | Self::JumpBottom
                    | Self::ExpandSubtree
                    | Self::EventPause
            )
    }
    /// Whether two commands can fire in overlapping UI contexts and therefore cannot share a binding.
    pub fn conflicts_with(self, other: Self) -> bool {
        if self == other {
            return false;
        }
        !matches!(
            (self, other),
            (Self::DiskUp, Self::JumpTop) | (Self::JumpTop, Self::DiskUp)
        )
    }
    pub fn shortcut_id(self) -> Option<String> {
        let name = match self {
            Self::FocusSearch => "focus_search",
            Self::ToggleHttpServer => "toggle_http",
            Self::Rescan => "rescan",
            Self::DiskBack => "disk_back",
            Self::DiskForward => "disk_forward",
            Self::DiskUp => "disk_up",
            Self::JumpTop => "jump_top",
            Self::JumpBottom => "jump_bottom",
            Self::ExpandSubtree => "expand_subtree",
            Self::FocusEventFilter => "focus_event_filter",
            Self::FocusPaneUp => "focus_pane_up",
            Self::FocusPaneDown => "focus_pane_down",
            Self::FocusPaneLeft => "focus_pane_left",
            Self::FocusPaneRight => "focus_pane_right",
            Self::NextPane => "next_pane",
            Self::PrevPane => "prev_pane",
            Self::ResizePaneUp => "resize_pane_up",
            Self::ResizePaneDown => "resize_pane_down",
            Self::ResizePaneLeft => "resize_pane_left",
            Self::ResizePaneRight => "resize_pane_right",
            Self::PrevTab => "prev_tab",
            Self::NextTab => "next_tab",
            Self::NextWorkspace => "next_workspace",
            Self::PrevWorkspace => "prev_workspace",
            Self::SelectAll => "select_all",
            Self::ZoomIn => "zoom_in",
            Self::ZoomOut => "zoom_out",
            Self::ZoomReset => "zoom_reset",
            Self::OpenItem => "open_item",
            Self::Reveal => "reveal",
            Self::QuickLook => "quick_look",
            Self::CopyFiles => "copy_files",
            Self::CopyPaths => "copy_paths",
            Self::ShareFolder => "share_folder",
            Self::Analyze => "analyze",
            Self::Trash => "trash",
            Self::Preferences => "preferences",
            Self::Theme => "theme",
            Self::Notifications => "notifications",
            Self::Clear => "clear_notices",
            Self::NewWorkspace => "new_workspace",
            Self::Maximize => "maximize",
            Self::Detach => "detach",
            Self::Close => "close",
            Self::DockAll => "dock_all",
            Self::Reset => "reset_layouts",
            Self::EventPause => "event_pause",
            Self::EventFollow => "event_follow",
            Self::EventClear => "event_clear",
            Self::ExportCsv => "export_csv",
            Self::ExportJson => "export_json",
            Self::Deep => "deep_io",
            Self::Workspace(i) if i < 9 => return Some(format!("workspace_{}", i + 1)),
            Self::Open(panel) => {
                let suffix = match panel {
                    Panel::Volumes => "volumes",
                    Panel::Search => "search",
                    Panel::Inspector => "inspector",
                    Panel::Tree => "tree",
                    Panel::Extensions => "extensions",
                    Panel::Map => "map",
                    Panel::Events => "events",
                    Panel::Server => "server",
                    Panel::Transfers => "transfers",
                };
                return Some(format!("open_panel_{suffix}"));
            }
            _ => return None,
        };
        Some(name.into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Navigation,
    Monitor,
    App,
    File,
    View,
    Panels,
    Window,
}

impl Group {
    pub const ALL: [Self; 5] = [
        Self::App,
        Self::File,
        Self::View,
        Self::Panels,
        Self::Window,
    ];
    pub const SHORTCUT_GROUPS: [Self; 7] = [
        Self::View,
        Self::Navigation,
        Self::File,
        Self::Window,
        Self::Monitor,
        Self::Panels,
        Self::App,
    ];
    pub fn title(self, s: &Strings) -> &'static str {
        match self {
            Self::Navigation => s.nav_group,
            Self::Monitor => s.events,
            Self::App => crate::NAME,
            Self::File => s.files,
            Self::View => s.view,
            Self::Panels => s.panels,
            Self::Window => s.window,
        }
    }
}

const KEY_TABLE: &[(egui::Key, &str, Code)] = &[
    (egui::Key::A, "A", Code::KeyA),
    (egui::Key::B, "B", Code::KeyB),
    (egui::Key::C, "C", Code::KeyC),
    (egui::Key::D, "D", Code::KeyD),
    (egui::Key::E, "E", Code::KeyE),
    (egui::Key::F, "F", Code::KeyF),
    (egui::Key::G, "G", Code::KeyG),
    (egui::Key::H, "H", Code::KeyH),
    (egui::Key::I, "I", Code::KeyI),
    (egui::Key::J, "J", Code::KeyJ),
    (egui::Key::K, "K", Code::KeyK),
    (egui::Key::L, "L", Code::KeyL),
    (egui::Key::M, "M", Code::KeyM),
    (egui::Key::N, "N", Code::KeyN),
    (egui::Key::O, "O", Code::KeyO),
    (egui::Key::P, "P", Code::KeyP),
    (egui::Key::Q, "Q", Code::KeyQ),
    (egui::Key::R, "R", Code::KeyR),
    (egui::Key::S, "S", Code::KeyS),
    (egui::Key::T, "T", Code::KeyT),
    (egui::Key::U, "U", Code::KeyU),
    (egui::Key::V, "V", Code::KeyV),
    (egui::Key::W, "W", Code::KeyW),
    (egui::Key::X, "X", Code::KeyX),
    (egui::Key::Y, "Y", Code::KeyY),
    (egui::Key::Z, "Z", Code::KeyZ),
    (egui::Key::Num0, "0", Code::Digit0),
    (egui::Key::Num1, "1", Code::Digit1),
    (egui::Key::Num2, "2", Code::Digit2),
    (egui::Key::Num3, "3", Code::Digit3),
    (egui::Key::Num4, "4", Code::Digit4),
    (egui::Key::Num5, "5", Code::Digit5),
    (egui::Key::Num6, "6", Code::Digit6),
    (egui::Key::Num7, "7", Code::Digit7),
    (egui::Key::Num8, "8", Code::Digit8),
    (egui::Key::Num9, "9", Code::Digit9),
    (egui::Key::F1, "F1", Code::F1),
    (egui::Key::F2, "F2", Code::F2),
    (egui::Key::F3, "F3", Code::F3),
    (egui::Key::F4, "F4", Code::F4),
    (egui::Key::F5, "F5", Code::F5),
    (egui::Key::F6, "F6", Code::F6),
    (egui::Key::F7, "F7", Code::F7),
    (egui::Key::F8, "F8", Code::F8),
    (egui::Key::F9, "F9", Code::F9),
    (egui::Key::F10, "F10", Code::F10),
    (egui::Key::F11, "F11", Code::F11),
    (egui::Key::F12, "F12", Code::F12),
    (egui::Key::Enter, "Enter", Code::Enter),
    (egui::Key::Backspace, "Backspace", Code::Backspace),
    (egui::Key::Space, "Space", Code::Space),
    (egui::Key::Tab, "Tab", Code::Tab),
    (egui::Key::Slash, "Slash", Code::Slash),
    (egui::Key::Comma, "Comma", Code::Comma),
    (egui::Key::Period, "Period", Code::Period),
    (egui::Key::Minus, "Minus", Code::Minus),
    (egui::Key::Equals, "Equals", Code::Equal),
    (egui::Key::OpenBracket, "OpenBracket", Code::BracketLeft),
    (egui::Key::CloseBracket, "CloseBracket", Code::BracketRight),
    (egui::Key::Backslash, "Backslash", Code::Backslash),
    (egui::Key::Semicolon, "Semicolon", Code::Semicolon),
    (egui::Key::Quote, "Quote", Code::Quote),
    (egui::Key::Backtick, "Backtick", Code::Backquote),
    (egui::Key::ArrowUp, "ArrowUp", Code::ArrowUp),
    (egui::Key::ArrowDown, "ArrowDown", Code::ArrowDown),
    (egui::Key::ArrowLeft, "ArrowLeft", Code::ArrowLeft),
    (egui::Key::ArrowRight, "ArrowRight", Code::ArrowRight),
    (egui::Key::Home, "Home", Code::Home),
    (egui::Key::End, "End", Code::End),
    (egui::Key::PageUp, "PageUp", Code::PageUp),
    (egui::Key::PageDown, "PageDown", Code::PageDown),
];

fn key_entry(key: egui::Key) -> Option<(egui::Key, &'static str, Code)> {
    KEY_TABLE.iter().copied().find(|(k, _, _)| *k == key)
}

fn key_from_name(name: &str) -> Option<egui::Key> {
    KEY_TABLE
        .iter()
        .find(|(_, label, _)| *label == name)
        .map(|(k, _, _)| *k)
}

const MOD_CTRL: u8 = 1 << 0;
const MOD_ALT: u8 = 1 << 1;
const MOD_SHIFT: u8 = 1 << 2;
const MOD_CMD: u8 = 1 << 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    key: egui::Key,
    mods: u8,
}

impl Serialize for Binding {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (_, name, _) = key_entry(self.key)
            .ok_or_else(|| serde::ser::Error::custom("unsupported shortcut key"))?;
        let mut parts = Vec::with_capacity(5);
        if self.mods & MOD_CTRL != 0 {
            parts.push("Ctrl");
        }
        if self.mods & MOD_ALT != 0 {
            parts.push("Alt");
        }
        if self.mods & MOD_SHIFT != 0 {
            parts.push("Shift");
        }
        if self.mods & MOD_CMD != 0 {
            parts.push("Cmd");
        }
        parts.push(name);
        serializer.serialize_str(&parts.join("+"))
    }
}

impl<'de> Deserialize<'de> for Binding {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        let mut mods = 0_u8;
        let mut key = None;
        for part in raw.split('+') {
            match part {
                "Ctrl" => mods |= MOD_CTRL,
                "Alt" => mods |= MOD_ALT,
                "Shift" => mods |= MOD_SHIFT,
                "Cmd" | "Super" => mods |= MOD_CMD,
                other => {
                    let parsed = key_from_name(other)
                        .ok_or_else(|| serde::de::Error::custom("unknown shortcut key"))?;
                    key = Some(parsed);
                }
            }
        }
        let key = key.ok_or_else(|| serde::de::Error::custom("missing shortcut key"))?;
        Ok(Self { key, mods })
    }
}

impl Binding {
    pub fn from_event(key: egui::Key, m: egui::Modifiers) -> Option<Self> {
        key_entry(key)?;
        let mut mods = 0_u8;
        if m.ctrl {
            mods |= MOD_CTRL;
        }
        if m.alt {
            mods |= MOD_ALT;
        }
        if m.shift {
            mods |= MOD_SHIFT;
        }
        if m.command {
            mods |= MOD_CMD;
        }
        Some(Self { key, mods })
    }

    pub fn is_valid_for(self, allow_bare: bool) -> bool {
        let is_special = matches!(
            self.key,
            egui::Key::F1
                | egui::Key::F2
                | egui::Key::F3
                | egui::Key::F4
                | egui::Key::F5
                | egui::Key::F6
                | egui::Key::F7
                | egui::Key::F8
                | egui::Key::F9
                | egui::Key::F10
                | egui::Key::F11
                | egui::Key::F12
                | egui::Key::Home
                | egui::Key::End
                | egui::Key::PageUp
                | egui::Key::PageDown
        );
        allow_bare || is_special || (self.mods & (MOD_CMD | MOD_ALT | MOD_CTRL)) != 0
    }

    fn code(self) -> Code {
        key_entry(self.key).expect("validated shortcut key").2
    }

    pub fn accelerator(self) -> Accelerator {
        let mut m = Modifiers::empty();
        if self.mods & MOD_CTRL != 0 {
            m |= Modifiers::CONTROL;
        }
        if self.mods & MOD_ALT != 0 {
            m |= Modifiers::ALT;
        }
        if self.mods & MOD_SHIFT != 0 {
            m |= Modifiers::SHIFT;
        }
        if self.mods & MOD_CMD != 0 {
            m |= Modifiers::SUPER;
        }
        Accelerator::new((!m.is_empty()).then_some(m), self.code())
    }

    pub fn text(self) -> String {
        format!(
            "{}{}{}{}{}",
            if self.mods & MOD_CTRL != 0 { "⌃" } else { "" },
            if self.mods & MOD_ALT != 0 { "⌥" } else { "" },
            if self.mods & MOD_SHIFT != 0 {
                "⇧"
            } else {
                ""
            },
            if self.mods & MOD_CMD != 0 { "⌘" } else { "" },
            self.key.symbol_or_name()
        )
    }

    pub fn has_modifier(self) -> bool {
        self.mods != 0
    }

    /// Format in the portable syntax parsed by `global_hotkey::HotKey` (`Alt+Space`, `Ctrl+Shift+F`, `Super+K`).
    pub fn to_global_hotkey_string(self) -> String {
        let mut parts = Vec::with_capacity(5);
        if self.mods & MOD_CTRL != 0 {
            parts.push("Ctrl");
        }
        if self.mods & MOD_ALT != 0 {
            parts.push("Alt");
        }
        if self.mods & MOD_SHIFT != 0 {
            parts.push("Shift");
        }
        if self.mods & MOD_CMD != 0 {
            parts.push("Super");
        }
        let key = match self.key {
            egui::Key::Num0 => "Digit0",
            egui::Key::Num1 => "Digit1",
            egui::Key::Num2 => "Digit2",
            egui::Key::Num3 => "Digit3",
            egui::Key::Num4 => "Digit4",
            egui::Key::Num5 => "Digit5",
            egui::Key::Num6 => "Digit6",
            egui::Key::Num7 => "Digit7",
            egui::Key::Num8 => "Digit8",
            egui::Key::Num9 => "Digit9",
            egui::Key::Equals => "Equal",
            egui::Key::OpenBracket => "BracketLeft",
            egui::Key::CloseBracket => "BracketRight",
            egui::Key::Backtick => "Backquote",
            other => key_entry(other).expect("validated shortcut key").1,
        };
        parts.push(key);
        parts.join("+")
    }

    pub fn matches(self, key: egui::Key, m: egui::Modifiers) -> bool {
        key == self.key
            && m.command == (self.mods & MOD_CMD != 0)
            && m.ctrl == (self.mods & MOD_CTRL != 0)
            && m.alt == (self.mods & MOD_ALT != 0)
            && m.shift == (self.mods & MOD_SHIFT != 0)
    }

    pub fn matches_with_extra_shift(self, key: egui::Key, m: egui::Modifiers) -> Option<bool> {
        if key != self.key
            || m.command != (self.mods & MOD_CMD != 0)
            || m.ctrl != (self.mods & MOD_CTRL != 0)
            || m.alt != (self.mods & MOD_ALT != 0)
        {
            return None;
        }
        let expects_shift = self.mods & MOD_SHIFT != 0;
        if m.shift == expects_shift {
            Some(false)
        } else if !expects_shift && m.shift {
            Some(true)
        } else {
            None
        }
    }

    pub fn is_option_horiz_arrow(self) -> bool {
        self.mods == MOD_ALT && matches!(self.key, egui::Key::ArrowLeft | egui::Key::ArrowRight)
    }
}

pub const DEFAULT_HOTKEY: &str = "Alt+Space";

pub struct Spec {
    pub command: Command,
    pub group: Group,
    pub label: String,
    pub binding: Option<Binding>,
    pub default_binding: Option<Binding>,
    pub enabled: bool,
    alternate: Option<Binding>,
}

/// Convert a persisted global hotkey string (`Alt+Space`) into native macOS symbols (`⌥Space`).
pub fn format_global_hotkey(raw: &str) -> String {
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut cmd = false;
    let mut key = "";
    for part in raw.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" => alt = true,
            "shift" => shift = true,
            "super" | "cmd" | "command" | "meta" => cmd = true,
            _ => key = part,
        }
    }
    let key_display = match key {
        "Digit0" => "0",
        "Digit1" => "1",
        "Digit2" => "2",
        "Digit3" => "3",
        "Digit4" => "4",
        "Digit5" => "5",
        "Digit6" => "6",
        "Digit7" => "7",
        "Digit8" => "8",
        "Digit9" => "9",
        "Equal" => "=",
        "Minus" => "-",
        "Comma" => ",",
        "Period" => ".",
        "Slash" => "/",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Backquote" => "`",
        other => other,
    };
    format!(
        "{}{}{}{}{}",
        if ctrl { "⌃" } else { "" },
        if alt { "⌥" } else { "" },
        if shift { "⇧" } else { "" },
        if cmd { "⌘" } else { "" },
        key_display
    )
}

impl Spec {
    pub fn customized(&self) -> bool {
        self.binding != self.default_binding
    }
    pub fn matches_event(&self, key: egui::Key, m: egui::Modifiers) -> bool {
        self.binding.is_some_and(|b| b.matches(key, m))
            || self.alternate.is_some_and(|b| b.matches(key, m))
    }
    pub fn hint(&self, global: &str) -> String {
        if let Some(other) = self.alternate
            && let Some(primary) = self.binding
        {
            return format!("{} / {}", primary.text(), other.text());
        }
        if self.command == Command::Summon {
            format_global_hotkey(global)
        } else {
            self.binding.map_or_else(String::new, Binding::text)
        }
    }
}

pub fn spec_for(table: &[Spec], cmd: Command) -> Option<&Spec> {
    table.iter().find(|s| s.command == cmd)
}

pub fn consume_command(
    ctx: &egui::Context,
    table: &[Spec],
    cmd: Command,
    allow_repeat: bool,
) -> bool {
    let Some(spec) = spec_for(table, cmd) else {
        return false;
    };
    ctx.input_mut(|i| {
        let mut matched = false;
        i.events.retain(|ev| {
            if matched {
                return true;
            }
            if let egui::Event::Key {
                key,
                modifiers,
                pressed: true,
                repeat,
                ..
            } = ev
                && (allow_repeat || !*repeat)
                && spec.matches_event(*key, *modifiers)
            {
                matched = true;
                return false;
            }
            true
        });
        matched
    })
}

fn binding_alt(key: egui::Key, shift: bool) -> Binding {
    let mut mods = MOD_ALT;
    if shift {
        mods |= MOD_SHIFT;
    }
    Binding { key, mods }
}

fn binding_cmd_alt(key: egui::Key) -> Binding {
    Binding {
        key,
        mods: MOD_CMD | MOD_ALT,
    }
}

fn binding(key: egui::Key, shift: bool, command: bool) -> Binding {
    let mut mods = 0_u8;
    if shift {
        mods |= MOD_SHIFT;
    }
    if command {
        mods |= MOD_CMD;
    }
    Binding { key, mods }
}

fn binding_ctrl(key: egui::Key, shift: bool) -> Binding {
    let mut mods = MOD_CTRL;
    if shift {
        mods |= MOD_SHIFT;
    }
    Binding { key, mods }
}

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
    add(CheckUpdates, App, s.check_updates.into(), None);
    add(Preferences, App, s.prefs.into(), cmd(Key::Comma));
    add(Summon, App, s.summon.into(), None);
    add(Hide, App, s.hide.into(), cmd(Key::W));
    add(Quit, App, s.quit.into(), cmd(Key::Q));
    add(Theme, View, s.theme.into(), shift(Key::T));
    add(Notifications, View, s.notifications.into(), None);
    add(Clear, View, s.clear.into(), None);
    // Expose fixed positional Layout 1..9 shortcut slots (⌘1..⌘9); layouts beyond 9 are
    // switched via the scrollable bar or Next/Previous layout commands without cluttering settings.
    for (i, key) in WORKSPACE_KEYS.into_iter().enumerate() {
        let slot_name = format!("{} {}", s.layout_prefix, i + 1);
        add(Workspace(i), View, locale.workspace(&slot_name), cmd(key));
    }
    add(NewWorkspace, View, s.new_workspace.into(), None);
    add(Probe, View, s.probe.into(), None);
    add(Privacy, View, s.settings.into(), None);
    add(PermissionGuide, View, s.fda_guide_title.into(), None);
    for panel in Panel::ALL {
        add(
            Open(panel),
            Panels,
            locale.show_panel(panel.describe(s).0),
            None,
        );
    }
    let maximize = if tiles.maximized() {
        s.restore
    } else {
        s.maximize
    };
    add(Maximize, Window, maximize.into(), shift(Key::F));
    add(Detach, Window, s.detach.into(), None);
    add(Close, Window, s.close.into(), None);
    add(DockAll, Window, s.dock_all.into(), None);
    add(Reset, Window, s.reset.into(), None);
    rows.extend(nav_commands(s, overrides, tiles.len() > 1));
    rows.extend(pane_nav_commands(s, overrides));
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
        (Command::OpenItem, s.open, bare(Key::Enter)),
        (Command::Reveal, s.reveal, cmd(Key::Enter)),
        (Command::QuickLook, s.quick_look, bare(Key::Space)),
        (Command::CopyFiles, s.copy_files, cmd(Key::C)),
        (Command::CopyPaths, s.copy_path, shift(Key::C)),
        (Command::ShareFolder, s.share_folder, None),
        (Command::Analyze, s.analyze, None),
        (Command::Trash, s.trash, cmd(Key::Backspace)),
    ]
    .into_iter()
    .map(move |(command, label, default_binding)| {
        let active_binding = resolve_binding(command, default_binding, overrides);
        let alternate = (command == Command::OpenItem && active_binding == default_binding)
            .then_some(binding(Key::O, false, true));
        Spec {
            command,
            group: Group::File,
            label: label.into(),
            binding: active_binding,
            default_binding,
            alternate,
            enabled: selected,
        }
    })
}

fn event_commands(s: &Strings, overrides: &ShortcutMap) -> impl Iterator<Item = Spec> {
    [
        (
            Command::FocusEventFilter,
            s.focus_event_filter,
            Some(binding_cmd_alt(egui::Key::F)),
        ),
        (Command::EventPause, s.toggle_pause, None),
        (Command::EventFollow, s.follow, None),
        (Command::EventClear, s.clear_events, None),
        (Command::ExportCsv, s.export_csv, None),
        (Command::ExportJson, s.export_json, None),
        (Command::Deep, s.deep, None),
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

pub fn pressed(ctx: &egui::Context, table: &[Spec], blocked: bool) -> Vec<Command> {
    let editing = blocked || ctx.wants_keyboard_input();
    ctx.input_mut(|input| {
        let mut out = vec![];
        input.events.retain(|event| {
            let (command, repeat) = match event {
                egui::Event::Copy if !editing => (
                    table
                        .iter()
                        .find(|s| s.enabled && s.command == Command::CopyFiles),
                    false,
                ),
                egui::Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat,
                    ..
                } => {
                    let spec = table.iter().find(|s| {
                        s.enabled
                            && !s.command.handled_by_navigation()
                            && (!(editing && s.command.yields_to_text_input())
                                && s.binding.is_some_and(|b| b.matches(*key, *modifiers))
                                || !editing
                                    && s.alternate.is_some_and(|b| b.matches(*key, *modifiers)))
                    });
                    (spec, *repeat)
                }
                egui::Event::Text(text) if !editing => {
                    return !table
                        .iter()
                        .any(|s| s.alternate.is_some_and(|b| b.key.symbol_or_name() == text));
                }
                _ => return true,
            };
            let Some(spec) = command else { return true };
            if !repeat && !out.contains(&spec.command) {
                out.push(spec.command);
            }
            false
        });
        out
    })
}

#[cfg(test)]
mod tests {
    use super::{Binding, Command, Locale, ShortcutMap, defaults, table};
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
    fn dynamic_workspaces_sync_commands_after_add_rename_and_delete() {
        let mut tiles = defaults();
        tiles.rename_space(0, "Finder");
        assert!(tiles.remove_space(1));
        for n in 0..10 {
            tiles.add_space(
                format!("Extra {n}"),
                Some(super::Node::tile(super::Panel::Search)),
                Some(super::Panel::Search),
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
        assert_eq!(super::format_global_hotkey("Alt+Space"), "⌥Space");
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
            got.extend(super::pressed(ctx, &table, false));
            got.extend(super::pressed(ctx, &table, false));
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
}
