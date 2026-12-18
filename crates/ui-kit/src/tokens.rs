mod colors;
mod motion;
mod paint;
mod schemes;

pub use colors::{
    CUSTOM_CATEGORY_DEFAULTS, ColorPresetFile, ColorScheme, CustomTreemapCategory, HexColor,
    SavedColorPreset, ThemeColorSlot, ThemeColors, TreemapCategory, TreemapColorTable,
    TreemapColors, TreemapPalette, format_extensions, parse_extensions, preview_extension_tokens,
};
pub use motion::{
    FADE_BLUR_CURVE, FADE_BLUR_RADIUS, FadeBlurSettings, ListMotionSettings, MotionSettings,
    OverlayMotionSettings, PAGE_TRAVEL, PageMotionSettings, SLIDE_DISTANCE, SPRING_BOUNCE,
    SPRING_STIFFNESS, TOOLTIP_DELAY, TREEMAP_STAGGER, TreemapMotionSettings,
};
pub(crate) use paint::outline;
pub use paint::{backdrop, gradient_border, rounded_gradient, shadow};
pub use schemes::{Palette, Tone, ToneStyle, contrast_danger_ink, contrast_ink, mix};

pub const QR_PAPER: Color32 = Color32::WHITE;
pub const QR_INK: Color32 = Color32::BLACK;

use egui::{Color32, Context};
use serde::{Deserialize, Serialize};

pub const GAP: std::ops::RangeInclusive<f32> = 2.0..=24.;
pub const MARGIN: std::ops::RangeInclusive<f32> = 2.0..=24.;
pub const ROUND: std::ops::RangeInclusive<f32> = 0.0..=20.;
pub const BORDER: std::ops::RangeInclusive<f32> = 1.0..=5.;
pub const TEXT: std::ops::RangeInclusive<f32> = 11.0..=18.;
pub const DIM: std::ops::RangeInclusive<f32> = 0.0..=0.7;
pub const SPEED: std::ops::RangeInclusive<f32> = 0.25..=3.;
pub const ENTER_SCALE: std::ops::RangeInclusive<f32> = 0.80..=1.0;
pub const BAR: f32 = 36.;
pub const STATUS: f32 = 24.;
pub const HEADER: f32 = 28.;
pub const MIN_TILE: f32 = 120.;
pub const MIN_TILE_W: f32 = 200.;
pub const MIN_TILE_H: f32 = 140.;
pub const PAD: f32 = 12.;
pub const ICON: f32 = 16.;
pub const BUTTON: f32 = 26.;
pub const TITLE: f32 = 22.;
pub const LINE: f32 = 1.;
/// Minimum unclipped bleed around interactive controls for [`crate::components::focus_ring`]
/// (`2.5 pt` outset stroke plus anti-aliasing feather).
pub const FOCUS_RING_BLEED: f32 = 4.;
pub const ROW: f32 = 26.;
pub const INDENT: f32 = 15.;
pub const SWATCH: f32 = 10.;
pub const COLUMN_MAX: f32 = 1200.;
pub const COLUMN_MIN: f32 = 72.;
pub const COLUMNS: [f32; 6] = [210., 234., 92., 92., 140., 82.];

pub struct Space;
impl Space {
    pub const XS: f32 = 4.;
    pub const SM: f32 = 6.;
    pub const MD: f32 = 10.;
    pub const LG: f32 = 14.;
    pub const XL: f32 = 20.;
}

pub struct Radius;
impl Radius {
    pub const WINDOW: f32 = 12.;
    pub const CONTROL: f32 = 7.;
    pub const CARD: f32 = 10.;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TilePadding {
    Flush,
    Panel,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextRole {
    Heading,
    Title,
    Body,
    Caption,
    Mono,
    MonoSmall,
}

impl TextRole {
    #[must_use]
    pub fn font(self, base: f32) -> egui::FontId {
        use egui::FontId as F;
        match self {
            Self::Heading => F::proportional(base + 4.),
            Self::Title => F::proportional(base + 1.),
            Self::Body => F::proportional(base),
            Self::Caption => F::proportional(base - 1.5),
            Self::Mono => F::monospace(base - 0.5),
            Self::MonoSmall => F::monospace(base - 2.),
        }
    }

    #[must_use]
    pub fn id(self, ctx: &Context) -> egui::FontId {
        self.font(look(ctx).text_size)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Accent {
    #[default]
    Monochrome,
    Aurora,
    Mauve,
    Sunset,
    Ocean,
    Ember,
}

impl Accent {
    pub const ALL: [Self; 6] = [
        Self::Monochrome,
        Self::Aurora,
        Self::Mauve,
        Self::Sunset,
        Self::Ocean,
        Self::Ember,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileIconStyle {
    /// Native macOS file, folder, volume, and `.app` icons fetched via `AppKit` `NSWorkspace`.
    #[default]
    System,
    /// Folira's monochrome/tinted SF Symbol vector icons.
    Vector,
}

const fn default_enter_scale() -> f32 {
    0.95
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Look {
    pub mode: ThemeMode,
    pub accent: Accent,
    #[serde(default)]
    pub file_icons: FileIconStyle,
    pub gap: f32,
    pub margin: f32,
    pub rounding: f32,
    pub border: f32,
    pub text_size: f32,
    pub dim: f32,
    pub loop_border: bool,
    pub motion_speed: f32,
    #[serde(default = "default_enter_scale")]
    pub enter_scale: f32,
    pub reduce_motion: bool,
    pub system_font: bool,
    #[serde(default)]
    pub motion: MotionSettings,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            mode: ThemeMode::System,
            accent: Accent::Monochrome,
            file_icons: FileIconStyle::System,
            gap: 8.,
            margin: 6.,
            rounding: 10.,
            border: 2.,
            text_size: 13.,
            dim: 0.,
            loop_border: false,
            motion_speed: 1.,
            enter_scale: default_enter_scale(),
            reduce_motion: false,
            system_font: true,
            motion: MotionSettings::default(),
        }
    }
}

impl Look {
    #[must_use]
    pub fn is_motion_default(self) -> bool {
        let def = Self::default();
        self.reduce_motion == def.reduce_motion
            && self.loop_border == def.loop_border
            && (self.motion_speed - def.motion_speed).abs() < 1e-4
            && (self.enter_scale - def.enter_scale).abs() < 1e-4
            && self.motion.approx_eq(def.motion)
    }

    pub fn reset_motion(&mut self) {
        let def = Self::default();
        self.reduce_motion = def.reduce_motion;
        self.loop_border = def.loop_border;
        self.motion_speed = def.motion_speed;
        self.enter_scale = def.enter_scale;
        self.motion = def.motion;
    }
    #[must_use]
    pub fn row_height(self) -> f32 {
        (self.text_size * 1.35 + 6.).ceil().max(ROW)
    }

    #[must_use]
    pub fn header_height(self) -> f32 {
        (self.text_size * 1.35 + 9.).ceil().max(HEADER)
    }

    #[must_use]
    pub fn bar_height(self) -> f32 {
        (self.text_size * 1.35 + 16.).ceil().max(BAR)
    }

    #[must_use]
    pub fn status_height(self) -> f32 {
        ((self.text_size - 1.5) * 1.35 + 7.).ceil().max(STATUS)
    }
}

/// # Panics
/// Call after installing the theme in this context.
#[must_use]
pub fn look(ctx: &Context) -> Look {
    ctx.data(|d| d.get_temp(egui::Id::new("look")))
        .expect("theme installed before drawing")
}

#[must_use]
pub fn row_height(ctx: &Context) -> f32 {
    look(ctx).row_height()
}

#[must_use]
pub fn header_height(ctx: &Context) -> f32 {
    look(ctx).header_height()
}

#[must_use]
pub fn bar_height(ctx: &Context) -> f32 {
    look(ctx).bar_height()
}

#[must_use]
pub fn status_height(ctx: &Context) -> f32 {
    look(ctx).status_height()
}

#[derive(Clone)]
struct CachedTreemapTable {
    palette: TreemapPalette,
    rules: TreemapColors,
    table: std::sync::Arc<TreemapColorTable>,
}

/// Synchronize the precompiled Treemap extension lookup table in `ctx` only when the resolved
/// palette or extension rules actually change, preserving `Arc::ptr_eq` across steady frames.
pub fn sync_treemap_colors(ctx: &Context, palette: TreemapPalette, rules: &TreemapColors) {
    let key = egui::Id::new("treemap-color-table");
    let unchanged = ctx.data(|d| {
        d.get_temp::<CachedTreemapTable>(key)
            .is_some_and(|hit| hit.palette == palette && hit.rules == *rules)
    });
    if unchanged {
        return;
    }
    let table = std::sync::Arc::new(TreemapColorTable::from_palette(palette, rules));
    ctx.data_mut(|d| {
        d.insert_temp(
            key,
            CachedTreemapTable {
                palette,
                rules: rules.clone(),
                table,
            },
        );
    });
}

#[must_use]
pub fn treemap_color_table(ctx: &Context) -> std::sync::Arc<TreemapColorTable> {
    let key = egui::Id::new("treemap-color-table");
    if let Some(hit) = ctx.data(|d| d.get_temp::<CachedTreemapTable>(key)) {
        return hit.table;
    }
    let pal = palette(ctx).treemap;
    let rules = TreemapColors::default();
    let table = std::sync::Arc::new(TreemapColorTable::from_palette(pal, &rules));
    ctx.data_mut(|d| {
        d.insert_temp(
            key,
            CachedTreemapTable {
                palette: pal,
                rules,
                table: table.clone(),
            },
        );
    });
    table
}

/// # Panics
/// Call after installing the theme in this context.
#[must_use]
pub fn palette(ctx: &Context) -> Palette {
    ctx.data(|d| d.get_temp(egui::Id::new("palette")))
        .expect("theme installed before drawing")
}

pub fn apply(ctx: &Context, l: Look, p: Palette) {
    crate::macos::set_window_motion(l);
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new("look"), l);
        d.insert_temp(egui::Id::new("palette"), p);
    });
    ctx.set_theme(if p.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    ctx.style_mut(|s| {
        let v = &mut s.visuals;
        v.panel_fill = Color32::TRANSPARENT;
        // Match outset focus-ring bleed so ScrollArea never shaves 0.5 pt off rings on scroll axes.
        v.clip_rect_margin = FOCUS_RING_BLEED;
        v.window_fill = p.base;
        v.window_stroke = egui::Stroke::new(LINE, p.surface1);
        v.window_corner_radius = 12.into();
        v.menu_corner_radius = 10.into();
        v.window_shadow = egui::epaint::Shadow {
            offset: [0, 3],
            blur: 10,
            spread: 0,
            color: p.shadow,
        };
        v.popup_shadow = egui::epaint::Shadow {
            offset: [0, 4],
            blur: 12,
            spread: 0,
            color: p.shadow,
        };
        v.weak_text_color = Some(p.overlay);
        v.text_edit_bg_color = Some(p.crust);
        v.extreme_bg_color = p.crust;
        v.faint_bg_color = p.mantle;
        v.code_bg_color = p.mantle;
        v.hyperlink_color = p.blue;
        v.warn_fg_color = p.yellow;
        v.error_fg_color = p.red;
        v.selection.bg_fill = mix(p.surface0, p.accent[0], if p.dark { 0.28 } else { 0.18 });
        v.selection.stroke = egui::Stroke::new(LINE, p.accent[0]);
        for (w, bg) in [
            (&mut v.widgets.noninteractive, p.base),
            (&mut v.widgets.inactive, p.surface0),
            (&mut v.widgets.hovered, p.surface1),
            (&mut v.widgets.active, p.surface2),
            (&mut v.widgets.open, p.surface1),
        ] {
            w.bg_fill = bg;
            w.weak_bg_fill = bg;
            w.expansion = 0.;
            w.bg_stroke = egui::Stroke::NONE;
            w.fg_stroke = egui::Stroke::new(LINE, p.text);
            w.corner_radius = 7.into();
        }
        v.widgets.inactive.bg_stroke = egui::Stroke::new(LINE, p.surface1.gamma_multiply(0.55));
        v.widgets.hovered.bg_stroke = egui::Stroke::new(LINE, p.accent[0].gamma_multiply(0.45));
        v.widgets.active.bg_stroke = v.selection.stroke;
        for (kind, font) in &mut s.text_styles {
            *font = match kind {
                egui::TextStyle::Heading => TextRole::Heading,
                egui::TextStyle::Small => TextRole::Caption,
                egui::TextStyle::Monospace => TextRole::Mono,
                _ => TextRole::Body,
            }
            .font(l.text_size);
        }
        s.spacing.scroll = egui::style::ScrollStyle {
            floating: true,
            bar_width: 8.5,
            handle_min_length: 24.0,
            bar_inner_margin: 3.0,
            bar_outer_margin: 2.0,
            floating_width: 4.5,
            floating_allocated_width: 0.0,
            foreground_color: true,
            dormant_background_opacity: 0.0,
            active_background_opacity: 0.0,
            interact_background_opacity: 0.22,
            dormant_handle_opacity: 0.0,
            active_handle_opacity: 0.48,
            interact_handle_opacity: 0.80,
        };
        s.spacing.item_spacing = egui::vec2(8., Space::SM);
        s.spacing.button_padding = egui::vec2(9., 5.);
    });
    // Folira owns `Cmd+=` / `Cmd+-` / `Cmd+0` via `Look::text_size`; keep egui's viewport
    // zoom disabled so keyboard/pinch scaling never double-scales or drifts silently.
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_palettes_define_five_distinct_gradients() {
        assert_eq!(Look::default().mode, ThemeMode::System);
        assert_eq!(Look::default().accent, Accent::Monochrome);
        for dark in [true, false] {
            let mut seen = std::collections::HashSet::new();
            for accent in Accent::ALL {
                let p = Palette::new(dark, accent);
                assert!(seen.insert(p.accent));
                assert_ne!(p.accent[0], p.accent[1]);
                assert_ne!(p.accent, Palette::new(!dark, accent).accent);
                // Search highlight must always stay high-contrast warm yellow (never black/gray).
                assert!(
                    p.highlight.r() >= 220 && p.highlight.g() >= 170 && p.highlight.b() <= 100,
                    "dark={dark} accent={accent:?} highlight should be warm yellow, got {:?}",
                    p.highlight
                );
            }
        }
    }

    #[test]
    fn contrast_and_visuals() {
        let ctx = Context::default();
        let lum = |c: Color32| egui::Rgba::from(c).intensity() + 0.05;
        for dark in [true, false] {
            for accent in Accent::ALL {
                let p = Palette::new(dark, accent);
                apply(&ctx, Look::default(), p);
                let v = &ctx.style().visuals;
                assert_ne!(v.selection.bg_fill, p.accent[0]);
                assert_eq!(v.panel_fill, Color32::TRANSPARENT);
                for w in [
                    &v.widgets.noninteractive,
                    &v.widgets.inactive,
                    &v.widgets.hovered,
                    &v.widgets.active,
                    &v.widgets.open,
                ] {
                    assert!(w.expansion.abs() < f32::EPSILON);
                }
                for t in [
                    Tone::Neutral,
                    Tone::Accent,
                    Tone::Info,
                    Tone::Success,
                    Tone::Warning,
                    Tone::Danger,
                ] {
                    let style = p.tone(t);
                    let ratio = lum(style.fg) / lum(style.bg);
                    assert!(ratio.max(1. / ratio) >= 4.5, "{dark} {t:?} {ratio}");
                }
            }
        }
    }

    #[test]
    fn custom_color_scheme_and_preset_file_round_trip() {
        let mut scheme = ColorScheme::default();
        scheme.dark.accent_primary = Some(HexColor(0xFF, 0x6B, 0x35));
        scheme.dark.highlight = Some(HexColor(0x2E, 0xC4, 0xB6));
        scheme.treemap.video = Some(HexColor(0xE6, 0x39, 0x46));
        scheme.treemap.other = Some(HexColor(0x45, 0x7B, 0x9D));

        let preset = ColorPresetFile::new(ThemeMode::Dark, Accent::Aurora, scheme);
        let json = serde_json::to_string_pretty(&preset).expect("serialize preset");
        assert!(json.contains("#FF6B35"));
        assert!(json.contains("#E63946"));
        let decoded: ColorPresetFile = serde_json::from_str(&json).expect("deserialize preset");
        assert!(decoded.valid());
        assert_eq!(decoded, preset);

        let p = Palette::from_scheme(true, Accent::Aurora, &decoded.colors);
        assert_eq!(p.accent[0], Color32::from_rgb(0xFF, 0x6B, 0x35));
        assert_eq!(p.highlight, Color32::from_rgb(0x2E, 0xC4, 0xB6));
        assert_eq!(p.treemap.video, Color32::from_rgb(0xE6, 0x39, 0x46));
        assert_eq!(p.no_extension, Color32::from_rgb(0x45, 0x7B, 0x9D));
    }

    #[test]
    fn built_in_treemap_extensions_are_rich_valid_and_disjoint() {
        let mut seen = std::collections::HashMap::new();
        let mut total = 0usize;
        for cat in TreemapCategory::ALL {
            for &ext in cat.default_extensions() {
                assert!(!ext.is_empty() && !ext.starts_with('.'), "bad ext: {ext}");
                assert_eq!(ext, ext.to_ascii_lowercase(), "non-lowercase ext: {ext}");
                let prev = seen.insert(ext, cat);
                assert!(
                    prev.is_none(),
                    "duplicate built-in extension `{ext}` in both {prev:?} and {cat:?}"
                );
                total += 1;
            }
        }
        assert!(total >= 300, "expected rich extension set, got {total}");
    }

    #[test]
    fn custom_treemap_categories_and_extensions_respect_priority_and_round_trip() {
        let mut scheme = ColorScheme::default();
        scheme
            .treemap
            .category_extensions
            .insert(TreemapCategory::Video, ".mp4 .customvid # comment".into());
        scheme
            .treemap
            .custom_categories
            .push(CustomTreemapCategory {
                name: "3D".into(),
                color: HexColor(0x12, 0x34, 0x56),
                extensions: "blend, .mp4; // override built-in\n.fbx".into(),
            });

        let json = serde_json::to_string(&scheme).expect("serialize");
        let decoded: ColorScheme = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, scheme);

        let pal = Palette::from_scheme(true, Accent::Aurora, &decoded);
        let table = TreemapColorTable::from_palette(pal.treemap, &decoded.treemap);
        // Custom category wins over built-in Video even for `.mp4`.
        assert_eq!(table.color_for(b"mp4"), Color32::from_rgb(0x12, 0x34, 0x56));
        assert_eq!(
            table.color_for(b"blend"),
            Color32::from_rgb(0x12, 0x34, 0x56)
        );
        // Edited built-in category picks up added extension.
        assert_eq!(table.color_for(b"customvid"), pal.treemap.video);
        // Strip includes all 12 built-ins + 1 custom category.
        assert_eq!(table.strip_colors().len(), 13);
    }
}
