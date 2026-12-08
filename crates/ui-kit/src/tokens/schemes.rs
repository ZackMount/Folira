use super::{Accent, ColorScheme, ThemeColorSlot, ThemeColors, TreemapColors, TreemapPalette};
use egui::Color32;

fn rgb(n: u32) -> Color32 {
    Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Neutral,
    Accent,
    Info,
    Success,
    Warning,
    Danger,
}

#[derive(Clone, Copy, Debug)]
pub struct ToneStyle {
    pub bg: Color32,
    pub border: Color32,
    pub fg: Color32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub scrim: Color32,
    pub accent: [Color32; 2],
    pub shadow: Color32,
    pub crust: Color32,
    pub mantle: Color32,
    pub base: Color32,
    pub surface0: Color32,
    pub surface1: Color32,
    pub surface2: Color32,
    pub dim: Color32,
    pub overlay: Color32,
    pub subtext: Color32,
    pub text: Color32,
    pub on_accent: Color32,
    pub red: Color32,
    pub peach: Color32,
    pub yellow: Color32,
    pub green: Color32,
    pub teal: Color32,
    pub blue: Color32,
    pub mauve: Color32,
    pub pink: Color32,
    pub sapphire: Color32,
    pub sky: Color32,
    pub lavender: Color32,
    pub flamingo: Color32,
    pub maroon: Color32,
    pub no_extension: Color32,
    pub highlight: Color32,
    pub treemap: TreemapPalette,
    pub elevated_control: Color32,
    pub switch_knob: Color32,
    pub backdrop_top: Color32,
    pub backdrop_bottom: Color32,
    pub backdrop_glow: Color32,
}

impl Palette {
    #[must_use]
    pub fn new(dark: bool, accent: Accent) -> Self {
        Self::from_scheme(dark, accent, &ColorScheme::default())
    }

    #[must_use]
    pub fn from_scheme(dark: bool, accent: Accent, scheme: &ColorScheme) -> Self {
        let mut p = if accent == Accent::Monochrome {
            Self::monochrome(dark)
        } else {
            Self::catppuccin(dark, accent)
        };
        p.apply_theme_overrides(dark, scheme.theme(dark));
        p.apply_treemap_overrides(&scheme.treemap);
        p
    }

    fn monochrome(dark: bool) -> Self {
        let pair = |a, b| rgb(if dark { a } else { b });
        let mut p = Self::catppuccin(dark, Accent::Aurora);
        p.accent = [
            pair(0x00ff_ffff, 0x0000_0000),
            pair(0x00b8_b8c2, 0x0040_4048),
        ];
        p.crust = pair(0x0000_0000, 0x00e6_e6eb);
        p.mantle = pair(0x000a_0a0c, 0x00f4_f4f7);
        p.base = pair(0x0000_0000, 0x00ff_ffff);
        p.surface0 = pair(0x001c_1c20, 0x00e2_e2e8);
        p.surface1 = pair(0x002f_2f36, 0x00c6_c6ce);
        p.surface2 = pair(0x004c_4c56, 0x0090_909a);
        p.dim = pair(0x007c_7c86, 0x006c_6c76);
        p.overlay = pair(0x00a4_a4b0, 0x004a_4a54);
        p.subtext = pair(0x00dc_dce4, 0x0024_242a);
        p.text = pair(0x00ff_ffff, 0x0000_0000);
        p.on_accent = pair(0x0000_0000, 0x00ff_ffff);
        p.highlight = pair(0x00ff_d43b, 0x00f5_b800);
        p.elevated_control = pair(0x0024_242a, 0x00ff_ffff);
        p.switch_knob = pair(0x00ff_ffff, 0x00ff_ffff);
        p.backdrop_top = pair(0x0000_0000, 0x00f2_f2f6);
        p.backdrop_bottom = pair(0x0000_0000, 0x00e4_e4ea);
        p.backdrop_glow = pair(0x0014_1418, 0x00ff_ffff);
        p
    }

    fn catppuccin(dark: bool, accent: Accent) -> Self {
        let pair = |a, b| rgb(if dark { a } else { b });
        let default_accent = match accent {
            Accent::Aurora => [
                pair(0x0033_ccff, 0x0004_a5e5),
                pair(0x0000_ff99, 0x0017_9299),
            ],
            Accent::Mauve => [
                pair(0x00cb_a6f7, 0x0088_39ef),
                pair(0x0089_b4fa, 0x001e_66f5),
            ],
            Accent::Sunset => [
                pair(0x00f5_c2e7, 0x00ea_76cb),
                pair(0x00fa_b387, 0x00fe_640b),
            ],
            Accent::Ocean => [
                pair(0x0089_b4fa, 0x001e_66f5),
                pair(0x0094_e2d5, 0x0004_a5e5),
            ],
            Accent::Ember => [
                pair(0x00fa_b387, 0x00fe_640b),
                pair(0x00f3_8ba8, 0x00d2_0f39),
            ],
            Accent::Monochrome => [
                pair(0x00ff_ffff, 0x0000_0000),
                pair(0x00b8_b8c2, 0x0040_4048),
            ],
        };
        Self {
            dark,
            scrim: if dark {
                Color32::from_rgba_unmultiplied(8, 8, 14, 130)
            } else {
                Color32::from_rgba_unmultiplied(30, 32, 48, 72)
            },
            accent: default_accent,
            shadow: if dark {
                Color32::from_black_alpha(72)
            } else {
                Color32::from_rgba_unmultiplied(45, 50, 72, 22)
            },
            crust: pair(0x0011_111b, 0x00dc_e0e8),
            mantle: pair(0x0018_1825, 0x00e6_e9ef),
            base: pair(0x001e_1e2e, 0x00ef_f1f5),
            surface0: pair(0x0031_3244, 0x00cc_d0da),
            surface1: pair(0x0045_475a, 0x00bc_c0cc),
            surface2: pair(0x0058_5b70, 0x00ac_b0be),
            dim: pair(0x006c_7086, 0x008c_8fa1),
            overlay: pair(0x0093_99b2, 0x006c_6f85),
            subtext: pair(0x00ba_c2de, 0x005c_5f77),
            text: pair(0x00cd_d6f4, 0x004c_4f69),
            on_accent: pair(0x0011_111b, 0x00ef_f1f5),
            red: pair(0x00f3_8ba8, 0x00d2_0f39),
            peach: pair(0x00fa_b387, 0x00fe_640b),
            yellow: pair(0x00f9_e2af, 0x00df_8e1d),
            green: pair(0x00a6_e3a1, 0x0040_a02b),
            teal: pair(0x0094_e2d5, 0x0017_9299),
            blue: pair(0x0089_b4fa, 0x001e_66f5),
            mauve: pair(0x00cb_a6f7, 0x0088_39ef),
            sapphire: pair(0x0074_c7ec, 0x0020_9fb5),
            sky: pair(0x0089_dceb, 0x0004_a5e5),
            lavender: pair(0x00b4_befe, 0x0072_87fd),
            flamingo: pair(0x00f2_cdcd, 0x00dd_7878),
            maroon: pair(0x00eb_a0ac, 0x00e6_4561),
            no_extension: pair(0x0096_aac6, 0x0059_7998),
            highlight: pair(0x00ff_d24c, 0x00f5_b800),
            treemap: TreemapPalette {
                video: pair(0x0089_b4fa, 0x001e_66f5),
                audio: pair(0x00f2_cdcd, 0x00dd_7878),
                image: pair(0x00f5_c2e7, 0x00ea_76cb),
                archive: pair(0x00fa_b387, 0x00fe_640b),
                code: pair(0x0094_e2d5, 0x0017_9299),
                document: pair(0x00a6_e3a1, 0x0040_a02b),
                disk_image: pair(0x00f9_e2af, 0x00df_8e1d),
                virtual_disk: pair(0x0074_c7ec, 0x0020_9fb5),
                ai_model: pair(0x00b4_befe, 0x0072_87fd),
                app_binary: pair(0x00cb_a6f7, 0x0088_39ef),
                game_pack: mix(
                    pair(0x00fa_b387, 0x00fe_640b),
                    pair(0x00f9_e2af, 0x00df_8e1d),
                    0.64,
                ),
                other: pair(0x0096_aac6, 0x0059_7998),
            },
            elevated_control: pair(0x0045_475a, 0x00ff_ffff),
            switch_knob: pair(0x00ef_f1f5, 0x00ff_ffff),
            pink: pair(0x00f5_c2e7, 0x00ea_76cb),
            backdrop_top: pair(0x0014_131f, 0x00df_e4ee),
            backdrop_bottom: pair(0x000d_0e16, 0x00cf_d6e4),
            backdrop_glow: pair(0x001b_1a33, 0x00e8_eefc),
        }
    }

    fn apply_theme_overrides(&mut self, dark: bool, overrides: &ThemeColors) {
        if let Some(c) = overrides.accent_primary {
            self.accent[0] = c.to_color32();
            self.on_accent = contrast_ink(self.accent[0]);
        }
        if let Some(c) = overrides.accent_secondary {
            self.accent[1] = c.to_color32();
        }
        if let Some(c) = overrides.highlight {
            self.highlight = c.to_color32();
        }
        if let Some(c) = overrides.window_bg {
            let base = c.to_color32();
            self.base = base;
            let lift = if dark { Color32::WHITE } else { Color32::BLACK };
            let sink = if dark { Color32::BLACK } else { Color32::WHITE };
            self.surface0 = mix(base, lift, if dark { 0.10 } else { 0.12 });
            self.surface1 = mix(base, lift, if dark { 0.18 } else { 0.20 });
            self.surface2 = mix(base, lift, if dark { 0.26 } else { 0.28 });
            self.elevated_control = if dark { self.surface1 } else { Color32::WHITE };
            self.backdrop_top = mix(base, sink, 0.22);
            self.backdrop_bottom = mix(base, sink, 0.36);
            self.backdrop_glow = mix(base, self.accent[0], 0.08);
        }
        if let Some(c) = overrides.surface_bg {
            let mantle = c.to_color32();
            self.mantle = mantle;
            let sink = if dark { Color32::BLACK } else { Color32::WHITE };
            self.crust = mix(mantle, sink, 0.20);
        }
        if let Some(c) = overrides.text {
            let text = c.to_color32();
            self.text = text;
            self.subtext = mix(text, self.base, 0.22);
            self.overlay = mix(text, self.base, 0.44);
            self.dim = mix(text, self.base, 0.60);
        }
    }

    fn apply_treemap_overrides(&mut self, tm: &TreemapColors) {
        if let Some(c) = tm.video {
            self.treemap.video = c.to_color32();
        }
        if let Some(c) = tm.audio {
            self.treemap.audio = c.to_color32();
        }
        if let Some(c) = tm.image {
            self.treemap.image = c.to_color32();
        }
        if let Some(c) = tm.archive {
            self.treemap.archive = c.to_color32();
        }
        if let Some(c) = tm.code {
            self.treemap.code = c.to_color32();
        }
        if let Some(c) = tm.document {
            self.treemap.document = c.to_color32();
        }
        if let Some(c) = tm.disk_image {
            self.treemap.disk_image = c.to_color32();
        }
        if let Some(c) = tm.virtual_disk {
            self.treemap.virtual_disk = c.to_color32();
        }
        if let Some(c) = tm.ai_model {
            self.treemap.ai_model = c.to_color32();
        }
        if let Some(c) = tm.app_binary {
            self.treemap.app_binary = c.to_color32();
        }
        if let Some(c) = tm.game_pack {
            self.treemap.game_pack = c.to_color32();
        }
        if let Some(c) = tm.other {
            self.treemap.other = c.to_color32();
            self.no_extension = c.to_color32();
        }
    }

    #[must_use]
    pub const fn theme_slot(self, slot: ThemeColorSlot) -> Color32 {
        match slot {
            ThemeColorSlot::AccentPrimary => self.accent[0],
            ThemeColorSlot::AccentSecondary => self.accent[1],
            ThemeColorSlot::Highlight => self.highlight,
            ThemeColorSlot::WindowBg => self.base,
            ThemeColorSlot::SurfaceBg => self.mantle,
            ThemeColorSlot::Text => self.text,
        }
    }

    #[must_use]
    pub fn extension_ring(self) -> [Color32; 12] {
        [
            self.blue,
            self.peach,
            self.teal,
            self.mauve,
            self.green,
            self.pink,
            self.sapphire,
            self.yellow,
            self.lavender,
            self.maroon,
            self.sky,
            self.flamingo,
        ]
    }

    #[must_use]
    pub fn cushion_muted(self, category: Color32, mute: f32) -> [Color32; 4] {
        let active = if self.dark { 0.80 } else { 0.86 };
        let weight = active + (0.14 - active) * mute.clamp(0., 1.);
        let fill = mix(self.base, category, weight);
        let top_lit = if self.dark { 0.20 } else { 0.24 };
        let bot_shade = if self.dark { 0.34 } else { 0.26 };
        [
            mix(fill, Color32::WHITE, top_lit),
            fill,
            mix(fill, Color32::BLACK, bot_shade),
            fill,
        ]
    }

    #[must_use]
    pub fn cushion(self, category: Color32, muted: bool) -> [Color32; 4] {
        self.cushion_muted(category, f32::from(muted))
    }

    #[must_use]
    pub fn gutter(self) -> Color32 {
        if self.dark {
            self.crust
        } else {
            mix(self.mantle, self.surface2, 0.40)
        }
    }

    #[must_use]
    pub fn tone(self, t: Tone) -> ToneStyle {
        let raw = match t {
            Tone::Neutral => self.subtext,
            Tone::Accent => self.accent[0],
            Tone::Info => self.blue,
            Tone::Success => self.green,
            Tone::Warning => self.yellow,
            Tone::Danger => self.red,
        };
        let bg = mix(self.base, raw, if self.dark { 0.16 } else { 0.12 });
        let fg = if self.dark || t == Tone::Neutral {
            raw
        } else {
            mix(raw, rgb(0x0011_111b), 0.48)
        };
        ToneStyle {
            bg,
            border: mix(self.surface1, raw, 0.36),
            fg,
        }
    }
}

#[must_use]
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Color32::from_rgba_premultiplied(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
        channel(a.a(), b.a()),
    )
}

#[must_use]
fn relative_luminance(color: Color32) -> f32 {
    let linear = egui::Rgba::from(color);
    0.2126 * linear.r() + 0.7152 * linear.g() + 0.0722 * linear.b()
}

#[must_use]
pub fn contrast_ink(fill: Color32) -> Color32 {
    if relative_luminance(fill) > 0.179 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

/// Pick a clearly red, WCAG-readable label ink against any Treemap block fill color.
#[must_use]
pub fn contrast_danger_ink(fill: Color32, danger: Color32) -> Color32 {
    let bg_l = relative_luminance(fill);
    let candidates = [
        danger,
        rgb(0x00d2_0f39),
        rgb(0x00ff_6b7a),
        rgb(0x009e_001c),
        rgb(0x00ff_b4be),
        rgb(0x005e_0010),
        rgb(0x00ff_dfe3),
    ];
    let mut best = candidates[0];
    let mut best_ratio = 0.0_f32;
    for candidate in candidates {
        let l = relative_luminance(candidate);
        let ratio = (bg_l.max(l) + 0.05) / (bg_l.min(l) + 0.05);
        if ratio >= 4.5 {
            return candidate;
        }
        if ratio > best_ratio {
            best_ratio = ratio;
            best = candidate;
        }
    }
    best
}
