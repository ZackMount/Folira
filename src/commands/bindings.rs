use muda::accelerator::{Accelerator, Code, Modifiers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ui_kit::macos::menu::{MOD_ALT, MOD_CMD, MOD_CTRL, MOD_SHIFT, MenuKeyHint};

pub type ShortcutMap = BTreeMap<String, Option<Binding>>;

pub const DEFAULT_HOTKEY: &str = "Alt+Space";

const KEY_TABLE: &[(egui::Key, &str, Code, &str)] = &[
    (egui::Key::A, "A", Code::KeyA, "a"),
    (egui::Key::B, "B", Code::KeyB, "b"),
    (egui::Key::C, "C", Code::KeyC, "c"),
    (egui::Key::D, "D", Code::KeyD, "d"),
    (egui::Key::E, "E", Code::KeyE, "e"),
    (egui::Key::F, "F", Code::KeyF, "f"),
    (egui::Key::G, "G", Code::KeyG, "g"),
    (egui::Key::H, "H", Code::KeyH, "h"),
    (egui::Key::I, "I", Code::KeyI, "i"),
    (egui::Key::J, "J", Code::KeyJ, "j"),
    (egui::Key::K, "K", Code::KeyK, "k"),
    (egui::Key::L, "L", Code::KeyL, "l"),
    (egui::Key::M, "M", Code::KeyM, "m"),
    (egui::Key::N, "N", Code::KeyN, "n"),
    (egui::Key::O, "O", Code::KeyO, "o"),
    (egui::Key::P, "P", Code::KeyP, "p"),
    (egui::Key::Q, "Q", Code::KeyQ, "q"),
    (egui::Key::R, "R", Code::KeyR, "r"),
    (egui::Key::S, "S", Code::KeyS, "s"),
    (egui::Key::T, "T", Code::KeyT, "t"),
    (egui::Key::U, "U", Code::KeyU, "u"),
    (egui::Key::V, "V", Code::KeyV, "v"),
    (egui::Key::W, "W", Code::KeyW, "w"),
    (egui::Key::X, "X", Code::KeyX, "x"),
    (egui::Key::Y, "Y", Code::KeyY, "y"),
    (egui::Key::Z, "Z", Code::KeyZ, "z"),
    (egui::Key::Num0, "0", Code::Digit0, "0"),
    (egui::Key::Num1, "1", Code::Digit1, "1"),
    (egui::Key::Num2, "2", Code::Digit2, "2"),
    (egui::Key::Num3, "3", Code::Digit3, "3"),
    (egui::Key::Num4, "4", Code::Digit4, "4"),
    (egui::Key::Num5, "5", Code::Digit5, "5"),
    (egui::Key::Num6, "6", Code::Digit6, "6"),
    (egui::Key::Num7, "7", Code::Digit7, "7"),
    (egui::Key::Num8, "8", Code::Digit8, "8"),
    (egui::Key::Num9, "9", Code::Digit9, "9"),
    (egui::Key::F1, "F1", Code::F1, "\u{F704}"),
    (egui::Key::F2, "F2", Code::F2, "\u{F705}"),
    (egui::Key::F3, "F3", Code::F3, "\u{F706}"),
    (egui::Key::F4, "F4", Code::F4, "\u{F707}"),
    (egui::Key::F5, "F5", Code::F5, "\u{F708}"),
    (egui::Key::F6, "F6", Code::F6, "\u{F709}"),
    (egui::Key::F7, "F7", Code::F7, "\u{F70A}"),
    (egui::Key::F8, "F8", Code::F8, "\u{F70B}"),
    (egui::Key::F9, "F9", Code::F9, "\u{F70C}"),
    (egui::Key::F10, "F10", Code::F10, "\u{F70D}"),
    (egui::Key::F11, "F11", Code::F11, "\u{F70E}"),
    (egui::Key::F12, "F12", Code::F12, "\u{F70F}"),
    (egui::Key::Enter, "Enter", Code::Enter, "\r"),
    (
        egui::Key::Backspace,
        "Backspace",
        Code::Backspace,
        "\u{0008}",
    ),
    (egui::Key::Space, "Space", Code::Space, " "),
    (egui::Key::Tab, "Tab", Code::Tab, "\t"),
    (egui::Key::Slash, "Slash", Code::Slash, "/"),
    (egui::Key::Comma, "Comma", Code::Comma, ","),
    (egui::Key::Period, "Period", Code::Period, "."),
    (egui::Key::Minus, "Minus", Code::Minus, "-"),
    (egui::Key::Equals, "Equals", Code::Equal, "="),
    (
        egui::Key::OpenBracket,
        "OpenBracket",
        Code::BracketLeft,
        "[",
    ),
    (
        egui::Key::CloseBracket,
        "CloseBracket",
        Code::BracketRight,
        "]",
    ),
    (egui::Key::Backslash, "Backslash", Code::Backslash, "\\"),
    (egui::Key::Semicolon, "Semicolon", Code::Semicolon, ";"),
    (egui::Key::Quote, "Quote", Code::Quote, "'"),
    (egui::Key::Backtick, "Backtick", Code::Backquote, "`"),
    (egui::Key::ArrowUp, "ArrowUp", Code::ArrowUp, "\u{F700}"),
    (
        egui::Key::ArrowDown,
        "ArrowDown",
        Code::ArrowDown,
        "\u{F701}",
    ),
    (
        egui::Key::ArrowLeft,
        "ArrowLeft",
        Code::ArrowLeft,
        "\u{F702}",
    ),
    (
        egui::Key::ArrowRight,
        "ArrowRight",
        Code::ArrowRight,
        "\u{F703}",
    ),
    (egui::Key::Home, "Home", Code::Home, "\u{F729}"),
    (egui::Key::End, "End", Code::End, "\u{F72B}"),
    (egui::Key::PageUp, "PageUp", Code::PageUp, "\u{F72C}"),
    (egui::Key::PageDown, "PageDown", Code::PageDown, "\u{F72D}"),
];

fn key_entry(key: egui::Key) -> Option<(egui::Key, &'static str, Code, &'static str)> {
    KEY_TABLE.iter().copied().find(|(k, _, _, _)| *k == key)
}

fn key_from_name(name: &str) -> Option<egui::Key> {
    KEY_TABLE
        .iter()
        .find(|(_, label, _, _)| *label == name)
        .map(|(k, _, _, _)| *k)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub(super) key: egui::Key,
    mods: u8,
}

impl Serialize for Binding {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (_, name, _, _) = key_entry(self.key)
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

    /// Returns `true` for standard macOS text-editing shortcuts (`⌘C`, `⌘X`, `⌘V`, `⌘A`, `⌘Z`,
    /// `⇧⌘Z`) and bare keys so they never get registered as global `NSMenu` key equivalents or
    /// hijack input while a text field has focus.
    pub fn overlaps_standard_text_editing(self) -> bool {
        let has_accel_mod = (self.mods & (MOD_CMD | MOD_ALT | MOD_CTRL)) != 0;
        if !has_accel_mod {
            return true;
        }
        (self.mods == MOD_CMD
            && matches!(
                self.key,
                egui::Key::A | egui::Key::C | egui::Key::V | egui::Key::X | egui::Key::Z
            ))
            || (self.mods == (MOD_CMD | MOD_SHIFT) && self.key == egui::Key::Z)
    }

    // AppKit dispatches menu key equivalents before KeyDown reaches the
    // focused viewport. The same key can select a page, search, or refresh
    // in that window. Mouse menu actions still use the application table.
    pub(super) fn window_local(self) -> bool {
        self.mods == MOD_CMD
            && (super::table::PAGE_KEYS.contains(&self.key)
                || matches!(
                    self.key,
                    egui::Key::F | egui::Key::R | egui::Key::O | egui::Key::Enter
                ))
    }

    pub fn menu_key_hint(self, display_only: bool) -> MenuKeyHint {
        MenuKeyHint {
            key: key_entry(self.key).expect("validated shortcut key").3,
            mods: self.mods,
            display_only: display_only
                || self.overlaps_standard_text_editing()
                || self.window_local(),
        }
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
        let key_glyph = match self.key {
            egui::Key::Enter => "↩",
            egui::Key::Backspace => "⌫",
            egui::Key::Tab => "⇥",
            other => other.symbol_or_name(),
        };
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
            key_glyph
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

    /// Returns `true` while this binding is actively held (or pressed this frame), consuming any
    /// matching key press/repeat event so continuous hold-to-pan bindings work cleanly.
    pub fn is_held_and_consume(self, input: &mut egui::InputState) -> bool {
        let mut pressed = false;
        input.events.retain(|ev| {
            if let egui::Event::Key {
                key,
                modifiers,
                pressed: true,
                ..
            } = ev
                && self.matches(*key, *modifiers)
            {
                pressed = true;
                return false;
            }
            true
        });
        let mods_match = input.modifiers.command == (self.mods & MOD_CMD != 0)
            && input.modifiers.ctrl == (self.mods & MOD_CTRL != 0)
            && input.modifiers.alt == (self.mods & MOD_ALT != 0)
            && input.modifiers.shift == (self.mods & MOD_SHIFT != 0);
        pressed || (mods_match && input.key_down(self.key))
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

pub(super) fn binding_alt(key: egui::Key, shift: bool) -> Binding {
    let mut mods = MOD_ALT;
    if shift {
        mods |= MOD_SHIFT;
    }
    Binding { key, mods }
}

pub(super) fn binding_cmd_alt(key: egui::Key) -> Binding {
    Binding {
        key,
        mods: MOD_CMD | MOD_ALT,
    }
}

pub(super) fn binding_cmd_alt_shift(key: egui::Key) -> Binding {
    Binding {
        key,
        mods: MOD_CMD | MOD_ALT | MOD_SHIFT,
    }
}

pub(super) fn binding(key: egui::Key, shift: bool, command: bool) -> Binding {
    let mut mods = 0_u8;
    if shift {
        mods |= MOD_SHIFT;
    }
    if command {
        mods |= MOD_CMD;
    }
    Binding { key, mods }
}

pub(super) fn binding_ctrl(key: egui::Key, shift: bool) -> Binding {
    let mut mods = MOD_CTRL;
    if shift {
        mods |= MOD_SHIFT;
    }
    Binding { key, mods }
}
