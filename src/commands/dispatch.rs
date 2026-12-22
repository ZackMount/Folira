use super::{Binding, Command, Group, format_global_hotkey};

pub struct Spec {
    pub command: Command,
    pub group: Group,
    pub label: String,
    pub binding: Option<Binding>,
    pub default_binding: Option<Binding>,
    pub enabled: bool,
    pub(super) alternate: Option<Binding>,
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

pub fn pressed(ctx: &egui::Context, table: &[Spec], blocked: bool) -> Vec<Command> {
    let viewport_focused = ctx.input(|i| i.focused);
    let editing = blocked
        || !viewport_focused
        || ctx.wants_keyboard_input()
        || ui_kit::components::is_text_input_focused(ctx);
    ctx.input_mut(|input| {
        let mut out = vec![];
        input.events.retain(|event| {
            let (command, repeat) = match event {
                egui::Event::Copy if !editing => (
                    table.iter().find(|s| {
                        s.enabled && s.matches_event(egui::Key::C, egui::Modifiers::COMMAND)
                    }),
                    false,
                ),
                egui::Event::Cut if !editing => (
                    table.iter().find(|s| {
                        s.enabled && s.matches_event(egui::Key::X, egui::Modifiers::COMMAND)
                    }),
                    false,
                ),
                egui::Event::Paste(_) if !editing => (
                    table.iter().find(|s| {
                        s.enabled && s.matches_event(egui::Key::V, egui::Modifiers::COMMAND)
                    }),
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
                        let yields = s.command.yields_to_text_input()
                            || s.binding
                                .is_some_and(Binding::overlaps_standard_text_editing);
                        s.enabled
                            && (viewport_focused || !s.binding.is_some_and(Binding::window_local))
                            && !s.command.handled_by_navigation()
                            && (!(editing && yields)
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

/// Use the same physical number row for workspaces and ordered sidebars.
/// A command with another modifier (e.g. Option+Command+1) keeps its binding.
pub(crate) fn take_page<T: Copy>(input: &mut egui::InputState, pages: &[T]) -> Option<T> {
    let mut picked = None;
    input.events.retain(|event| {
        if let egui::Event::Key {
            key,
            modifiers,
            pressed: true,
            repeat,
            ..
        } = event
            && modifiers.command
            && !modifiers.alt
            && !modifiers.ctrl
            && !modifiers.shift
            && let Some(index) = super::table::PAGE_KEYS.iter().position(|k| k == key)
        {
            if !repeat && let Some(&page) = pages.get(index) {
                picked = Some(page);
            }
            return false;
        }
        true
    });
    picked
}
