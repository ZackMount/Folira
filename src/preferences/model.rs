use super::{exclusions, permissions};
use crate::{
    commands::{self, Panel},
    i18n::Language,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};
use ui_kit::{
    theme::{self, BORDER, DIM, ENTER_SCALE, GAP, Look, MARGIN, ROUND, SPEED, TEXT},
    tiles::Tiles,
};

const fn default_true() -> bool {
    true
}

pub const EVENT_LOG_MIN_MB: u32 = 16;
pub const EVENT_LOG_MAX_MB: u32 = 4096;
pub const EVENT_LOG_DEFAULT_MB: u32 = 256;

const fn default_event_log_max_mb() -> u32 {
    EVENT_LOG_DEFAULT_MB
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchEnterMode {
    #[default]
    FocusResults,
    OpenFirst,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MiddleClickFileAction {
    #[default]
    QuickLook,
    Reveal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DragBehavior {
    /// Normal left drag marquee-selects a region; hold modifier + drag to drag files.
    #[default]
    MarqueeSelect,
    /// Normal left drag drags files to other apps; hold modifier + drag to marquee-select.
    DragFiles,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DragModifier {
    #[default]
    Control,
    Option,
    Shift,
    Command,
}

impl DragModifier {
    pub const ALL: [Self; 4] = [Self::Control, Self::Option, Self::Shift, Self::Command];

    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Control => "⌃",
            Self::Option => "⌥",
            Self::Shift => "⇧",
            Self::Command => "⌘",
        }
    }

    #[must_use]
    pub const fn matches(self, mods: egui::Modifiers) -> bool {
        match self {
            Self::Control => mods.ctrl,
            Self::Option => mods.alt,
            Self::Shift => mods.shift,
            Self::Command => mods.command,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DragConfig {
    pub behavior: DragBehavior,
    pub modifier: DragModifier,
}

impl DragConfig {
    #[must_use]
    pub const fn wants_file_drag(self, mods: egui::Modifiers) -> bool {
        let held = self.modifier.matches(mods);
        match self.behavior {
            DragBehavior::MarqueeSelect => held,
            DragBehavior::DragFiles => !held,
        }
    }

    /// Additive marquee modifier: `⌘` by default, or `⌥` when the user assigns `⌘` as the drag
    /// toggle modifier so marquee selection never becomes stuck in additive mode.
    #[must_use]
    pub const fn additive_marquee(self, mods: egui::Modifiers) -> bool {
        if matches!(self.modifier, DragModifier::Command) {
            mods.alt
        } else {
            mods.command
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DockSettings {
    #[serde(default = "default_true")]
    pub show_in_dock: bool,
    #[serde(default)]
    pub hide_dock_on_close: bool,
}

impl Default for DockSettings {
    fn default() -> Self {
        Self {
            show_in_dock: true,
            hide_dock_on_close: false,
        }
    }
}

pub use ui_kit::macos::drag::DragTransferMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchSettings {
    #[serde(default)]
    pub search_enter: SearchEnterMode,
    #[serde(default)]
    pub auto_select_first_result: bool,
    #[serde(default = "default_true")]
    pub hide_folders_in_search: bool,
    #[serde(default = "default_true")]
    pub pinyin_fuzzy_search: bool,
}

impl Default for SearchSettings {
    fn default() -> Self {
        Self {
            search_enter: SearchEnterMode::FocusResults,
            auto_select_first_result: false,
            hide_folders_in_search: true,
            pinyin_fuzzy_search: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneralSettings {
    #[serde(flatten)]
    pub dock: DockSettings,
    #[serde(flatten)]
    pub search: SearchSettings,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub middle_click_file: MiddleClickFileAction,
    #[serde(default)]
    pub drag_behavior: DragBehavior,
    #[serde(default)]
    pub drag_modifier: DragModifier,
    #[serde(default)]
    pub drag_transfer: DragTransferMode,
    #[serde(default = "default_event_log_max_mb")]
    pub event_log_max_mb: u32,
}

impl GeneralSettings {
    #[must_use]
    pub const fn drag_config(&self) -> DragConfig {
        DragConfig {
            behavior: self.drag_behavior,
            modifier: self.drag_modifier,
        }
    }

    #[must_use]
    pub const fn event_log_max_bytes(&self) -> usize {
        let mb = if self.event_log_max_mb < EVENT_LOG_MIN_MB {
            EVENT_LOG_MIN_MB
        } else if self.event_log_max_mb > EVENT_LOG_MAX_MB {
            EVENT_LOG_MAX_MB
        } else {
            self.event_log_max_mb
        };
        (mb as usize) * 1024 * 1024
    }
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            dock: DockSettings::default(),
            search: SearchSettings::default(),
            auto_check_updates: true,
            middle_click_file: MiddleClickFileAction::QuickLook,
            drag_behavior: DragBehavior::MarqueeSelect,
            drag_modifier: DragModifier::Control,
            drag_transfer: DragTransferMode::Copy,
            event_log_max_mb: EVENT_LOG_DEFAULT_MB,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub exclusions: exclusions::ExclusionSettings,
    #[serde(default)]
    pub locale: Language,
    pub look: Look,
    pub hotkey: String,
    pub tiles: Tiles<Panel>,
    #[serde(default = "default_widths")]
    pub widths: [f32; 6],
    #[serde(default)]
    pub tree_name_width: Option<f32>,
    #[serde(default)]
    pub permissions: permissions::PermissionSettings,
    #[serde(default = "default_true")]
    pub split_path_bar: bool,
    #[serde(default)]
    pub shortcuts: commands::ShortcutMap,
    #[serde(default)]
    pub colors: theme::ColorScheme,
    #[serde(default)]
    pub custom_colors: Vec<theme::SavedColorPreset>,
    #[serde(default)]
    pub active_color_preset: Option<usize>,
    #[serde(default)]
    pub general: GeneralSettings,
}

fn default_widths() -> [f32; 6] {
    theme::COLUMNS
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            exclusions: exclusions::ExclusionSettings::default(),
            locale: Language::System,
            look: Look::default(),
            hotkey: commands::DEFAULT_HOTKEY.into(),
            tiles: commands::defaults(),
            widths: default_widths(),
            tree_name_width: None,
            permissions: permissions::PermissionSettings::default(),
            split_path_bar: true,
            shortcuts: commands::ShortcutMap::new(),
            colors: theme::ColorScheme::default(),
            custom_colors: Vec::new(),
            active_color_preset: None,
            general: GeneralSettings::default(),
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = match fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        let mut state: Self = serde_json::from_slice(&bytes)?;
        ensure!(
            state
                .widths
                .iter()
                .all(|v| (theme::COLUMN_MIN..=theme::COLUMN_MAX).contains(v)),
            "Invalid column widths"
        );
        state.tree_name_width = state
            .tree_name_width
            .filter(|w| w.is_finite() && (120.0..=theme::COLUMN_MAX).contains(w));
        let l = state.look;
        ensure!(state.tiles.valid(), "Invalid workspace tree");
        ensure!(
            GAP.contains(&l.gap)
                && MARGIN.contains(&l.margin)
                && ROUND.contains(&l.rounding)
                && BORDER.contains(&l.border)
                && TEXT.contains(&l.text_size)
                && DIM.contains(&l.dim)
                && SPEED.contains(&l.motion_speed)
                && ENTER_SCALE.contains(&l.enter_scale),
            "Invalid appearance settings"
        );
        state.look.motion.normalize();
        state.shortcuts.remove("hide");
        state.shortcuts.remove("quit");
        state.general.event_log_max_mb = state
            .general
            .event_log_max_mb
            .clamp(EVENT_LOG_MIN_MB, EVENT_LOG_MAX_MB);
        state.normalize_color_presets();
        Ok(state)
    }
    pub fn load_or_recover(path: &Path) -> (Self, Option<String>) {
        match Self::load(path) {
            Ok(state) => (state, None),
            Err(err) => {
                let backup = path.with_extension("json.bak");
                if path.exists()
                    && let Err(copy_err) = fs::copy(path, &backup)
                {
                    crate::logging::warn("preferences", &format!("backup failed: {copy_err}"));
                }
                (Self::default(), Some(format!("{err:#}")))
            }
        }
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        use std::io::Write as _;
        let dir = path.parent().expect("settings path has parent");
        fs::create_dir_all(dir)?;
        let bytes = serde_json::to_vec_pretty(self)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_data()?;
        tmp.persist(path)?;
        Ok(())
    }
}
