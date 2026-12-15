use super::HexColor;
use super::extensions::{
    EXT_AI_MODEL, EXT_APP_BINARY, EXT_CODE, EXT_DISK_IMAGE, EXT_GAME_PACK, EXT_VIRTUAL_DISK,
    format_extensions, parse_extensions, preview_extension_tokens,
};
use crate::file_types::{EXT_ARCHIVE, EXT_AUDIO, EXT_DOCUMENT, EXT_IMAGE, EXT_VIDEO};
use egui::Color32;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Semantic file categories used by both Treemap blocks and the Extensions panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

    /// Canonical built-in extension list (lowercase, without leading dot) for each category.
    #[must_use]
    pub const fn default_extensions(self) -> &'static [&'static str] {
        match self {
            Self::Video => EXT_VIDEO,
            Self::Audio => EXT_AUDIO,
            Self::Image => EXT_IMAGE,
            Self::Archive => EXT_ARCHIVE,
            Self::Code => EXT_CODE,
            Self::Document => EXT_DOCUMENT,
            Self::DiskImage => EXT_DISK_IMAGE,
            Self::VirtualDisk => EXT_VIRTUAL_DISK,
            Self::AiModel => EXT_AI_MODEL,
            Self::AppBinary => EXT_APP_BINARY,
            Self::GamePack => EXT_GAME_PACK,
            Self::Other => &[],
        }
    }

    #[must_use]
    pub fn default_extensions_text(self) -> String {
        format_extensions(self.default_extensions())
    }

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

/// Curated vibrant defaults cycled when the user adds new custom Treemap categories.
pub const CUSTOM_CATEGORY_DEFAULTS: [HexColor; 8] = [
    HexColor(0x06, 0xB6, 0xD4),
    HexColor(0xEC, 0x48, 0x99),
    HexColor(0x84, 0xCC, 0x16),
    HexColor(0xF5, 0x9E, 0x0B),
    HexColor(0x8B, 0x5C, 0xF6),
    HexColor(0x14, 0xB8, 0xA6),
    HexColor(0xF4, 0x3F, 0x5E),
    HexColor(0x3B, 0x82, 0xF6),
];

/// User-defined Treemap color category with custom display name, color, and free-form extensions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomTreemapCategory {
    pub name: String,
    pub color: HexColor,
    #[serde(default)]
    pub extensions: String,
}

/// Optional per-category overrides, custom extension lists, and user-defined Treemap categories.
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub category_extensions: BTreeMap<TreemapCategory, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_categories: Vec<CustomTreemapCategory>,
}

impl TreemapColors {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    #[must_use]
    pub fn effective_extensions_text(&self, cat: TreemapCategory) -> String {
        self.category_extensions
            .get(&cat)
            .cloned()
            .unwrap_or_else(|| cat.default_extensions_text())
    }

    #[must_use]
    pub fn has_custom_extensions(&self, cat: TreemapCategory) -> bool {
        self.category_extensions.contains_key(&cat)
    }

    #[must_use]
    pub fn is_category_customized(&self, cat: TreemapCategory) -> bool {
        self.get(cat).is_some() || self.has_custom_extensions(cat)
    }

    #[must_use]
    pub fn preview_for(&self, cat: TreemapCategory) -> String {
        let parsed = if let Some(raw) = self.category_extensions.get(&cat) {
            parse_extensions(raw)
        } else {
            cat.default_extensions()
                .iter()
                .map(|s| (*s).to_owned())
                .collect()
        };
        let fallback = if cat == TreemapCategory::Other {
            cat.sample_exts()
        } else {
            "—"
        };
        preview_extension_tokens(&parsed, fallback)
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

/// Precompiled `O(1)` extension -> `Color32` lookup table for Treemap & Extensions hot paths.
///
/// Priority order (highest first):
/// 1. User-created `custom_categories` (in list order)
/// 2. User-edited built-in `category_extensions`
/// 3. Built-in `TreemapCategory::default_extensions`
/// 4. Deterministic FNV-1a ring across resolved palette colors
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreemapColorTable {
    by_ext: HashMap<Box<[u8]>, Color32>,
    other: Color32,
    ring: Vec<Color32>,
}

impl TreemapColorTable {
    #[must_use]
    pub fn from_palette(palette: TreemapPalette, rules: &TreemapColors) -> Self {
        let mut by_ext: HashMap<Box<[u8]>, Color32> = HashMap::with_capacity(384);
        // Pass 1: unedited built-in categories.
        for cat in TreemapCategory::ALL {
            if !rules.category_extensions.contains_key(&cat) {
                let color = palette.get(cat);
                for &ext in cat.default_extensions() {
                    by_ext.insert(ext.as_bytes().into(), color);
                }
            }
        }
        // Pass 2: user-edited built-in category extensions override unedited built-ins.
        for cat in TreemapCategory::ALL {
            if let Some(raw) = rules.category_extensions.get(&cat) {
                let color = palette.get(cat);
                for ext in parse_extensions(raw) {
                    by_ext.insert(ext.into_bytes().into_boxed_slice(), color);
                }
            }
        }
        // Pass 3: user-created custom categories take highest priority (earlier rows win).
        for custom in rules.custom_categories.iter().rev() {
            let color = custom.color.to_color32();
            for ext in parse_extensions(&custom.extensions) {
                by_ext.insert(ext.into_bytes().into_boxed_slice(), color);
            }
        }
        let mut ring = Vec::with_capacity(12 + rules.custom_categories.len());
        ring.extend_from_slice(&palette.as_array());
        ring.extend(rules.custom_categories.iter().map(|c| c.color.to_color32()));
        Self {
            by_ext,
            other: palette.other,
            ring,
        }
    }

    /// Resolve a folded lowercase extension (without leading dot) to its display `Color32`.
    #[must_use]
    pub fn color_for(&self, ext: &[u8]) -> Color32 {
        if ext.is_empty() {
            return self.other;
        }
        if let Some(&color) = self.by_ext.get(ext) {
            return color;
        }
        let hash = ext.iter().fold(0x811c_9dc5_u32, |h, b| {
            (h ^ u32::from(*b)).wrapping_mul(0x0100_0193)
        });
        self.ring[hash as usize % self.ring.len()]
    }

    #[must_use]
    pub fn strip_colors(&self) -> &[Color32] {
        &self.ring
    }
}
