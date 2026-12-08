use super::{Accent, ThemeMode};
use egui::Color32;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

mod extensions;
mod treemap;

pub use extensions::{format_extensions, parse_extensions, preview_extension_tokens};
pub use treemap::{
    CUSTOM_CATEGORY_DEFAULTS, CustomTreemapCategory, TreemapCategory, TreemapColorTable,
    TreemapColors, TreemapPalette,
};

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
