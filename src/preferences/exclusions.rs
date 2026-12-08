use super::nav::PrefsNav;
use super::spotlight::SettingTarget as ST;
use super::{Edit, Settings};
use egui::{Align, Layout, Ui};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use ui_kit::{
    components as c,
    theme::palette,
    tokens::{Radius, Space, Tone},
};

/// Built-in default paths pre-filled into the exclusion text box (master switch defaults to OFF).
pub const DEFAULT_EXCLUSIONS: &[&str] = &[
    "/Volumes",
    "~/Library/CloudStorage",
    "~/Library/Biome",
    "~/Library/Caches",
    "~/Library/Logs",
    "~/Library/Metadata",
    "/Library/Caches",
    "/System/Library/Caches",
    "/private/var",
    "/private/tmp",
    "/.Spotlight-V100",
    "~/.Trash",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExclusionSettings {
    /// Master switch enabling or disabling global directory exclusion (off by default).
    pub enabled: bool,
    /// Free-form newline-separated directory list; invalid or non-existent lines are ignored.
    pub text: String,
}

impl Default for ExclusionSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            text: DEFAULT_EXCLUSIONS.join("\n"),
        }
    }
}

impl ExclusionSettings {
    /// Append a directory line to the text box (normalizing under `~/` when inside `home`).
    pub fn append_path(&mut self, raw: &str, home: &Path) {
        let Some(display) = normalize_display_path(raw, home) else {
            return;
        };
        if self.text.lines().any(|line| line.trim() == display) {
            return;
        }
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push('\n');
        }
        self.text.push_str(&display);
    }

    /// Resolve all valid directory lines when enabled, silently ignoring blank, commented,
    /// malformed, or non-path lines.
    #[must_use]
    pub fn resolve(&self, home: &Path) -> Vec<PathBuf> {
        if !self.enabled {
            return Vec::new();
        }
        let mut out = Vec::new();
        for line in self.text.lines() {
            if let Some(path) = expand_exclusion_path(line, home) {
                out.push(path);
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

pub(crate) fn expand_exclusion_path(raw: &str, home: &Path) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("//") {
        return None;
    }
    let expanded = if trimmed == "~" {
        home.to_path_buf()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(trimmed)
    };
    if !expanded.is_absolute()
        || expanded
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return None;
    }
    let clean: PathBuf = expanded.components().collect();
    if clean == Path::new("/") {
        return None;
    }
    Some(clean)
}

fn normalize_display_path(raw: &str, home: &Path) -> Option<String> {
    let expanded = expand_exclusion_path(raw, home)?;
    if let Ok(rel) = expanded.strip_prefix(home) {
        if rel.as_os_str().is_empty() {
            return Some("~".into());
        }
        return Some(format!("~/{}", rel.display()));
    }
    Some(expanded.display().to_string())
}

pub(super) fn show(
    ui: &mut Ui,
    state: &mut Settings,
    home: &Path,
    active_exclusions: &[PathBuf],
    nav: &mut PrefsNav,
    edits: &mut Vec<Edit>,
) {
    let s = state.locale.strings();
    let p = palette(ui.ctx());
    let resolved = state.exclusions.resolve(home);
    let pending = resolved != active_exclusions;

    nav.spot_row(ui, ST::IndexingExclusionsToggle, |ui, nav| {
        ui.horizontal(|ui| {
            c::strong(ui, s.exclusions);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = Space::SM;
                let _ = nav.switch_slot(ui, &mut state.exclusions.enabled, s.exclusions);
                let pick = c::button(
                    ui,
                    s.exclusions_choose_folder,
                    c::ButtonSpec {
                        icon: Some(c::Icon::Folder),
                        size: c::Size::Sm,
                        ..c::ButtonSpec::variant(c::Variant::Secondary)
                    },
                );
                if nav.click_res(ui, &pick, Radius::CONTROL) {
                    edits.push(Edit::PickExclusionFolder);
                }
            });
        });
    });

    c::animated_reveal(ui, "exclusions-pending-banner", pending, |ui| {
        ui.add_space(Space::XS);
        c::surface(ui, c::SurfaceKind::Tinted(Tone::Info), Space::SM, |ui| {
            let inner_w = ui.available_width().max(120.);
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                ui.set_width(inner_w);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = Space::SM;
                    let apply_btn = c::button(
                        ui,
                        s.exclusions_apply,
                        c::ButtonSpec {
                            icon: Some(c::Icon::Refresh),
                            size: c::Size::Sm,
                            ..c::ButtonSpec::variant(c::Variant::Primary)
                        },
                    );
                    if pending && nav.click_res(ui, &apply_btn, Radius::CONTROL) {
                        edits.push(Edit::ApplyExclusions);
                    }
                    let text_w = ui.available_width().max(80.);
                    let wrap_h = ui_kit::text::measure_wrap(
                        ui.ctx(),
                        s.exclusions_pending,
                        ui_kit::tokens::TextRole::Caption,
                        false,
                        text_w,
                    )
                    .height_pt
                    .ceil();
                    ui.allocate_ui_with_layout(
                        egui::vec2(text_w, wrap_h.max(apply_btn.rect.height())),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            c::wrap_caption(ui, s.exclusions_pending, p.tone(Tone::Info).fg);
                        },
                    );
                });
            });
        });
    });

    ui.add_space(Space::SM);
    let edit = c::text_area(
        ui,
        &mut state.exclusions.text,
        c::TextAreaSpec {
            min_rows: 13,
            max_height: 320.,
            ..c::TextAreaSpec::new("exclusions-multiline")
        },
    );
    let area_rect = c::text_input_frame_rect(ui.ctx(), edit.id).unwrap_or(edit.rect);
    nav.mark_spotlight(ui, ST::IndexingExclusionsEditor, area_rect);
    nav.text_slot(ui, &edit, Radius::CONTROL);
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_EXCLUSIONS, ExclusionSettings};
    use std::path::{Path, PathBuf};

    #[test]
    fn defaults_prefill_builtin_paths_with_master_switch_off() {
        let home = Path::new("/Users/tester");
        let settings = ExclusionSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.resolve(home), Vec::<PathBuf>::new());
        for expected in [
            "/Volumes",
            "~/Library/CloudStorage",
            "~/Library/Biome",
            "~/Library/Caches",
            "~/Library/Logs",
            "~/Library/Metadata",
            "/Library/Caches",
            "/System/Library/Caches",
            "/private/var",
            "/private/tmp",
        ] {
            assert!(DEFAULT_EXCLUSIONS.contains(&expected), "missing {expected}");
            assert!(
                settings.text.lines().any(|line| line == expected),
                "default text missing {expected}"
            );
        }
    }

    #[test]
    fn freeform_lines_ignore_comments_and_invalid_entries_silently() {
        let home = Path::new("/Users/tester");
        let mut ex = ExclusionSettings {
            enabled: true,
            text: "\n# /Volumes\n// disabled note\nrelative/dir\n/Users/../etc\n/\n~/Downloads/temp/\n/nonexistent/path\n~/Downloads/temp\n"
                .into(),
        };
        assert_eq!(
            ex.resolve(home),
            vec![
                home.join("Downloads/temp"),
                Path::new("/nonexistent/path").to_path_buf(),
            ]
        );
        ex.append_path("/Users/tester/Movies/", home);
        assert!(ex.text.lines().any(|l| l == "~/Movies"));
        // Turning the master switch off disables all exclusions while preserving text intact.
        ex.enabled = false;
        assert_eq!(ex.resolve(home), Vec::<PathBuf>::new());
        assert!(ex.text.contains("# /Volumes"));
    }

    #[test]
    fn pending_apply_button_never_truncates_in_any_locale() {
        use super::{PrefsNav, show};
        use crate::preferences::Settings;
        use ui_kit::{theme, tokens};

        let ctx = egui::Context::default();
        tokens::apply(
            &ctx,
            tokens::Look::default(),
            tokens::Palette::new(false, tokens::Accent::Aurora),
        );
        let home = Path::new("/Users/tester");
        for &locale in crate::i18n::Locale::ALL {
            let mut settings = Settings {
                locale: crate::i18n::Language::Fixed(locale),
                ..Settings::default()
            };
            settings.exclusions.enabled = true;
            let mut banner_rect = egui::Rect::NOTHING;
            let mut button_w = 0.0_f32;
            let s = locale.strings();
            let expected_w = 42.0
                + ui_kit::text::measure_line(&ctx, s.exclusions_apply, theme::TextRole::Body, true)
                    .width_pt
                    .ceil();
            drop(ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(520., 460.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.set_width(460.);
                        let mut nav = PrefsNav::default();
                        let mut edits = Vec::new();
                        let before_y = ui.cursor().top();
                        show(ui, &mut settings, home, &[], &mut nav, &mut edits);
                        // Slot 0 = master switch, Slot 1 = Choose Folder, Slot 2 = Apply & Rescan.
                        let slots = nav.slot_rects();
                        assert!(slots.len() >= 3, "missing apply button slot for {locale:?}");
                        button_w = slots[2].width();
                        banner_rect = egui::Rect::from_min_max(
                            egui::pos2(0., before_y),
                            egui::pos2(460., slots[2].bottom()),
                        );
                    });
                },
            ));
            assert!(
                button_w + 0.5 >= expected_w,
                "{locale:?} Apply & Rescan button truncated: got {button_w}, need {expected_w}"
            );
            assert!(
                banner_rect.height() < 120.,
                "{locale:?} banner height expanded unexpectedly: {}",
                banner_rect.height()
            );
        }
    }
}
