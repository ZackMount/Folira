use super::{Accent, ThemeMode};
use egui::Color32;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// RGB color serialized cleanly as `"#RRGGBB"` for shareable human-readable color presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HexColor(pub u8, pub u8, pub u8);

impl HexColor {
    #[must_use]
    pub const fn to_color32(self) -> Color32 {
        Color32::from_rgb(self.0, self.1, self.2)
    }

    #[must_use]
    pub const fn from_color32(c: Color32) -> Self {
        Self(c.r(), c.g(), c.b())
    }

    #[must_use]
    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }

    #[must_use]
    pub fn parse_hex(raw: &str) -> Option<Self> {
        let s = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
        match s.len() {
            6 => {
                let r = u8::from_str_radix(&s[0..2], 16).ok()?;
                let g = u8::from_str_radix(&s[2..4], 16).ok()?;
                let b = u8::from_str_radix(&s[4..6], 16).ok()?;
                Some(Self(r, g, b))
            }
            3 => {
                let r = u8::from_str_radix(&s[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&s[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&s[2..3], 16).ok()? * 17;
                Some(Self(r, g, b))
            }
            _ => None,
        }
    }
}

impl Serialize for HexColor {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for HexColor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse_hex(&text).ok_or_else(|| serde::de::Error::custom("invalid #RRGGBB color"))
    }
}

/// Optional per-mode UI theme color overrides. `None` inherits the active preset token.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeColors {
    pub accent_primary: Option<HexColor>,
    pub accent_secondary: Option<HexColor>,
    pub highlight: Option<HexColor>,
    pub window_bg: Option<HexColor>,
    pub surface_bg: Option<HexColor>,
    pub text: Option<HexColor>,
}

impl ThemeColors {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThemeColorSlot {
    AccentPrimary,
    AccentSecondary,
    Highlight,
    WindowBg,
    SurfaceBg,
    Text,
}

impl ThemeColorSlot {
    pub const ALL: [Self; 6] = [
        Self::AccentPrimary,
        Self::AccentSecondary,
        Self::Highlight,
        Self::WindowBg,
        Self::SurfaceBg,
        Self::Text,
    ];

    #[must_use]
    pub fn get(self, colors: &ThemeColors) -> Option<HexColor> {
        match self {
            Self::AccentPrimary => colors.accent_primary,
            Self::AccentSecondary => colors.accent_secondary,
            Self::Highlight => colors.highlight,
            Self::WindowBg => colors.window_bg,
            Self::SurfaceBg => colors.surface_bg,
            Self::Text => colors.text,
        }
    }

    pub fn set(self, colors: &mut ThemeColors, value: Option<HexColor>) {
        match self {
            Self::AccentPrimary => colors.accent_primary = value,
            Self::AccentSecondary => colors.accent_secondary = value,
            Self::Highlight => colors.highlight = value,
            Self::WindowBg => colors.window_bg = value,
            Self::SurfaceBg => colors.surface_bg = value,
            Self::Text => colors.text = value,
        }
    }
}

/// Semantic file categories used by both Treemap blocks and the Extensions panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TreemapCategory {
    Video,
    Audio,
    Image,
    Archive,
    Code,
    Document,
    DiskImage,
    VirtualDisk,
    AiModel,
    AppBinary,
    GamePack,
    Other,
}

impl TreemapCategory {
    pub const ALL: [Self; 12] = [
        Self::Video,
        Self::Audio,
        Self::Image,
        Self::Archive,
        Self::Code,
        Self::Document,
        Self::DiskImage,
        Self::VirtualDisk,
        Self::AiModel,
        Self::AppBinary,
        Self::GamePack,
        Self::Other,
    ];

    #[must_use]
    pub const fn sample_exts(self) -> &'static str {
        match self {
            Self::Video => ".mp4 .mov .mkv",
            Self::Audio => ".mp3 .wav .flac",
            Self::Image => ".png .jpg .heic",
            Self::Archive => ".zip .7z .tar",
            Self::Code => ".rs .ts .py .rlib",
            Self::Document => ".pdf .md .json",
            Self::DiskImage => ".dmg .iso .qcow2",
            Self::VirtualDisk => ".hds .vmdk .vdi",
            Self::AiModel => ".gguf .onnx .pt",
            Self::AppBinary => ".app .pkg .bin",
            Self::GamePack => ".pak .vpk .ucas",
            Self::Other => "(no ext)",
        }
    }
}

/// Optional per-category overrides for Treemap & Extensions colors.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TreemapColors {
    pub video: Option<HexColor>,
    pub audio: Option<HexColor>,
    pub image: Option<HexColor>,
    pub archive: Option<HexColor>,
    pub code: Option<HexColor>,
    pub document: Option<HexColor>,
    pub disk_image: Option<HexColor>,
    pub virtual_disk: Option<HexColor>,
    pub ai_model: Option<HexColor>,
    pub app_binary: Option<HexColor>,
    pub game_pack: Option<HexColor>,
    pub other: Option<HexColor>,
}

impl TreemapColors {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    #[must_use]
    pub fn get(&self, cat: TreemapCategory) -> Option<HexColor> {
        match cat {
            TreemapCategory::Video => self.video,
            TreemapCategory::Audio => self.audio,
            TreemapCategory::Image => self.image,
            TreemapCategory::Archive => self.archive,
            TreemapCategory::Code => self.code,
            TreemapCategory::Document => self.document,
            TreemapCategory::DiskImage => self.disk_image,
            TreemapCategory::VirtualDisk => self.virtual_disk,
            TreemapCategory::AiModel => self.ai_model,
            TreemapCategory::AppBinary => self.app_binary,
            TreemapCategory::GamePack => self.game_pack,
            TreemapCategory::Other => self.other,
        }
    }

    pub fn set(&mut self, cat: TreemapCategory, value: Option<HexColor>) {
        match cat {
            TreemapCategory::Video => self.video = value,
            TreemapCategory::Audio => self.audio = value,
            TreemapCategory::Image => self.image = value,
            TreemapCategory::Archive => self.archive = value,
            TreemapCategory::Code => self.code = value,
            TreemapCategory::Document => self.document = value,
            TreemapCategory::DiskImage => self.disk_image = value,
            TreemapCategory::VirtualDisk => self.virtual_disk = value,
            TreemapCategory::AiModel => self.ai_model = value,
            TreemapCategory::AppBinary => self.app_binary = value,
            TreemapCategory::GamePack => self.game_pack = value,
            TreemapCategory::Other => self.other = value,
        }
    }
}

/// Resolved 12-category Treemap color palette carried on `Palette`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreemapPalette {
    pub video: Color32,
    pub audio: Color32,
    pub image: Color32,
    pub archive: Color32,
    pub code: Color32,
    pub document: Color32,
    pub disk_image: Color32,
    pub virtual_disk: Color32,
    pub ai_model: Color32,
    pub app_binary: Color32,
    pub game_pack: Color32,
    pub other: Color32,
}

impl TreemapPalette {
    #[must_use]
    pub const fn get(self, cat: TreemapCategory) -> Color32 {
        match cat {
            TreemapCategory::Video => self.video,
            TreemapCategory::Audio => self.audio,
            TreemapCategory::Image => self.image,
            TreemapCategory::Archive => self.archive,
            TreemapCategory::Code => self.code,
            TreemapCategory::Document => self.document,
            TreemapCategory::DiskImage => self.disk_image,
            TreemapCategory::VirtualDisk => self.virtual_disk,
            TreemapCategory::AiModel => self.ai_model,
            TreemapCategory::AppBinary => self.app_binary,
            TreemapCategory::GamePack => self.game_pack,
            TreemapCategory::Other => self.other,
        }
    }

    #[must_use]
    pub const fn as_array(self) -> [Color32; 12] {
        [
            self.video,
            self.audio,
            self.image,
            self.archive,
            self.code,
            self.document,
            self.disk_image,
            self.virtual_disk,
            self.ai_model,
            self.app_binary,
            self.game_pack,
            self.other,
        ]
    }
}

/// User-customizable UI & Treemap color scheme persisted in preferences and exportable to JSON.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorScheme {
    pub dark: ThemeColors,
    pub light: ThemeColors,
    pub treemap: TreemapColors,
}

impl ColorScheme {
    #[must_use]
    pub fn theme(&self, dark: bool) -> &ThemeColors {
        if dark { &self.dark } else { &self.light }
    }

    pub fn theme_mut(&mut self, dark: bool) -> &mut ThemeColors {
        if dark {
            &mut self.dark
        } else {
            &mut self.light
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.dark.is_empty() && self.light.is_empty() && self.treemap.is_empty()
    }
}

/// A named user color profile automatically forked whenever the user customizes colors
/// starting from a built-in preset, keeping built-in presets strictly immutable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedColorPreset {
    pub name: String,
    pub accent: Accent,
    #[serde(default)]
    pub colors: ColorScheme,
}

/// Versioned shareable `.json` color preset bundle for export & import.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorPresetFile {
    pub version: u32,
    pub mode: ThemeMode,
    pub accent: Accent,
    #[serde(default)]
    pub colors: ColorScheme,
}

impl ColorPresetFile {
    pub const VERSION: u32 = 1;

    #[must_use]
    pub fn new(mode: ThemeMode, accent: Accent, colors: ColorScheme) -> Self {
        Self {
            version: Self::VERSION,
            mode,
            accent,
            colors,
        }
    }

    #[must_use]
    pub fn valid(&self) -> bool {
        self.version == Self::VERSION
    }
}
