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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedSortColumn {
    Name,
    Path,
    LogicalSize,
    #[default]
    AllocSize,
    Modified,
    Created,
    Extension,
}

impl From<fs_index::sort::SortColumn> for SavedSortColumn {
    fn from(col: fs_index::sort::SortColumn) -> Self {
        match col {
            fs_index::sort::SortColumn::Name => Self::Name,
            fs_index::sort::SortColumn::Path => Self::Path,
            fs_index::sort::SortColumn::LogicalSize => Self::LogicalSize,
            fs_index::sort::SortColumn::AllocSize => Self::AllocSize,
            fs_index::sort::SortColumn::Modified => Self::Modified,
            fs_index::sort::SortColumn::Created => Self::Created,
            fs_index::sort::SortColumn::Extension => Self::Extension,
        }
    }
}

impl From<SavedSortColumn> for fs_index::sort::SortColumn {
    fn from(col: SavedSortColumn) -> Self {
        match col {
            SavedSortColumn::Name => Self::Name,
            SavedSortColumn::Path => Self::Path,
            SavedSortColumn::LogicalSize => Self::LogicalSize,
            SavedSortColumn::AllocSize => Self::AllocSize,
            SavedSortColumn::Modified => Self::Modified,
            SavedSortColumn::Created => Self::Created,
            SavedSortColumn::Extension => Self::Extension,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedSortOrder {
    Asc,
    #[default]
    Desc,
}

impl From<fs_index::sort::SortOrder> for SavedSortOrder {
    fn from(order: fs_index::sort::SortOrder) -> Self {
        match order {
            fs_index::sort::SortOrder::Asc => Self::Asc,
            fs_index::sort::SortOrder::Desc => Self::Desc,
        }
    }
}

impl From<SavedSortOrder> for fs_index::sort::SortOrder {
    fn from(order: SavedSortOrder) -> Self {
        match order {
            SavedSortOrder::Asc => Self::Asc,
            SavedSortOrder::Desc => Self::Desc,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedSearchSort {
    Column {
        column: SavedSortColumn,
        order: SavedSortOrder,
    },
    Relevance,
}

impl Default for SavedSearchSort {
    fn default() -> Self {
        Self::Column {
            column: SavedSortColumn::AllocSize,
            order: SavedSortOrder::Desc,
        }
    }
}

impl From<fs_query::SearchSort> for SavedSearchSort {
    fn from(sort: fs_query::SearchSort) -> Self {
        match sort {
            fs_query::SearchSort::Column(col, ord) => Self::Column {
                column: col.into(),
                order: ord.into(),
            },
            fs_query::SearchSort::Relevance => Self::Relevance,
        }
    }
}

impl From<SavedSearchSort> for fs_query::SearchSort {
    fn from(sort: SavedSearchSort) -> Self {
        match sort {
            SavedSearchSort::Column { column, order } => Self::Column(column.into(), order.into()),
            SavedSearchSort::Relevance => Self::Relevance,
        }
    }
}

const fn default_last_column_sort() -> (SavedSortColumn, SavedSortOrder) {
    (SavedSortColumn::AllocSize, SavedSortOrder::Desc)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchColumns {
    #[serde(default)]
    pub show_created_column: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartSearchMode {
    #[serde(default = "default_true")]
    pub pinyin_fuzzy_search: bool,
    #[serde(default)]
    pub typo_tolerance: bool,
}

impl Default for SmartSearchMode {
    fn default() -> Self {
        Self {
            pinyin_fuzzy_search: true,
            typo_tolerance: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchSettings {
    #[serde(default)]
    pub search_enter: SearchEnterMode,
    #[serde(default)]
    pub auto_select_first_result: bool,
    #[serde(default = "default_true")]
    pub hide_folders_in_search: bool,
    #[serde(flatten)]
    pub matching: SmartSearchMode,
    #[serde(flatten)]
    pub columns: SearchColumns,
    #[serde(default)]
    pub search_sort: SavedSearchSort,
    #[serde(default = "default_last_column_sort")]
    pub last_column_sort: (SavedSortColumn, SavedSortOrder),
}

impl Default for SearchSettings {
    fn default() -> Self {
        Self {
            search_enter: SearchEnterMode::FocusResults,
            auto_select_first_result: false,
            hide_folders_in_search: true,
            matching: SmartSearchMode::default(),
            columns: SearchColumns::default(),
            search_sort: SavedSearchSort::default(),
            last_column_sort: default_last_column_sort(),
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

/// Anchored Disk Tree `Name` column override so a manual drag stays exact at its anchor pane width
/// while adapting cleanly when the window or split pane is resized.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TreeNameWidth {
    pub width: f32,
    pub anchor_w: f32,
}

impl TreeNameWidth {
    pub const fn new(width: f32, anchor_w: f32) -> Self {
        Self { width, anchor_w }
    }
}

fn deserialize_tree_name_width<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<TreeNameWidth>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct TreeNameWidthVisitor;

    impl<'de> serde::de::Visitor<'de> for TreeNameWidthVisitor {
        type Value = Option<TreeNameWidth>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("null, a legacy numeric width, or an anchored { width, anchor_w } object")
        }

        fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
            Ok(None)
        }

        // Legacy v0.1.7/v0.1.8 configs stored a bare pixel width without a pane anchor; drop it
        // cleanly back to auto-adaptive mode so previously stuck tables recover on upgrade.
        fn visit_f64<E>(self, _: f64) -> std::result::Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_i64<E>(self, _: i64) -> std::result::Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_u64<E>(self, _: u64) -> std::result::Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_map<A>(self, map: A) -> std::result::Result<Self::Value, A::Error>
        where
            A: serde::de::MapAccess<'de>,
        {
            TreeNameWidth::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Some)
        }
    }

    deserializer.deserialize_any(TreeNameWidthVisitor)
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
    #[serde(default = "default_created_width")]
    pub created_width: f32,
    #[serde(default, deserialize_with = "deserialize_tree_name_width")]
    pub tree_name_width: Option<TreeNameWidth>,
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

const fn default_created_width() -> f32 {
    140.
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
            created_width: default_created_width(),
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
        state.created_width = if state.created_width.is_finite() {
            state
                .created_width
                .clamp(theme::COLUMN_MIN, theme::COLUMN_MAX)
        } else {
            default_created_width()
        };
        state.tree_name_width = state.tree_name_width.filter(|w| {
            w.width.is_finite()
                && w.anchor_w.is_finite()
                && (120.0..=theme::COLUMN_MAX).contains(&w.width)
                && w.anchor_w >= 1.0
        });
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
