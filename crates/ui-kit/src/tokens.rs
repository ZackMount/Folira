mod colors;

pub use colors::{
    ColorPresetFile, ColorScheme, HexColor, SavedColorPreset, ThemeColorSlot, ThemeColors,
    TreemapCategory, TreemapColors, TreemapPalette,
};

pub const QR_PAPER: Color32 = Color32::WHITE;
pub const QR_INK: Color32 = Color32::BLACK;

use egui::{Color32, Context, Mesh, Painter, Pos2, Rect, Shape, Vec2};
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
fn rgb(n: u32) -> Color32 {
    Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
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
        p.highlight = pair(0x00ff_ffff, 0x0000_0000);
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
            highlight: pair(0x00ff_c857, 0x00df_8e1d),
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
}
const fn default_enter_scale() -> f32 {
    0.95
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Look {
    pub mode: ThemeMode,
    pub accent: Accent,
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
}
impl Default for Look {
    fn default() -> Self {
        Self {
            mode: ThemeMode::System,
            accent: Accent::Monochrome,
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
        }
    }
}
/// # Panics
/// Call after installing the theme in this context.
#[must_use]
pub fn look(ctx: &Context) -> Look {
    ctx.data(|d| d.get_temp(egui::Id::new("look")))
        .expect("theme installed before drawing")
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
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        s.spacing.item_spacing = egui::vec2(8., Space::SM);
        s.spacing.button_padding = egui::vec2(9., 5.);
        s.animation_time = 0.;
    });
}
pub fn backdrop(ui: &egui::Ui) {
    let p = palette(ui.ctx());
    let r = ui.max_rect();
    if !r.is_positive() {
        return;
    }
    let mut mesh = Mesh::default();
    let shade = |pos: Pos2| {
        let uv = (pos - r.min) / r.size();
        let glow = (-3. * uv.length_sq()).exp();
        mix(
            mix(p.backdrop_top, p.backdrop_bottom, uv.y),
            p.backdrop_glow,
            glow * 0.72,
        )
    };
    mesh.colored_vertex(r.center(), shade(r.center()));
    let points = outline(r, Radius::WINDOW);
    let count = points.len() as u32;
    for ring in 1..=8 {
        let start = 1 + (ring - 1) * count;
        for (i, point) in points.iter().enumerate() {
            let pos = r.center() + (*point - r.center()) * (ring as f32 / 8.);
            mesh.colored_vertex(pos, shade(pos));
            let first = start + i as u32;
            let next = start + (i as u32 + 1) % count;
            if ring == 1 {
                mesh.add_triangle(0, first, next);
            } else {
                mesh.add_triangle(first - count, first, next);
                mesh.add_triangle(first - count, next, next - count);
            }
        }
    }
    ui.painter().add(mesh);
}
pub fn shadow(painter: &Painter, r: Rect) {
    let l = look(painter.ctx());
    painter.add(
        egui::epaint::Shadow {
            offset: [0, 2],
            blur: 9,
            spread: 0,
            color: palette(painter.ctx()).shadow,
        }
        .as_shape(r, l.rounding),
    );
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

/// Points around a rounded rectangle, clockwise from the top left corner's start. Every call returns the same number
/// of points in the same order, so two outlines can be joined into a band.
fn outline(rect: Rect, radius: f32) -> Vec<Pos2> {
    const STEPS: usize = 8;
    let radius = radius.clamp(0.0, rect.width().min(rect.height()) * 0.5);
    let corners = [
        (rect.left_top() + Vec2::splat(radius), std::f32::consts::PI),
        (
            rect.right_top() + Vec2::new(-radius, radius),
            1.5 * std::f32::consts::PI,
        ),
        (rect.right_bottom() - Vec2::splat(radius), 0.0),
        (
            rect.left_bottom() + Vec2::new(radius, -radius),
            0.5 * std::f32::consts::PI,
        ),
    ];
    let mut points = Vec::with_capacity(4 * (STEPS + 1));
    for (center, start) in corners {
        for step in 0..=STEPS {
            let angle = start + step as f32 / STEPS as f32 * std::f32::consts::FRAC_PI_2;
            points.push(center + Vec2::new(angle.cos(), angle.sin()) * radius);
        }
    }
    points
}

/// A border inside the edge of `rect` whose colour runs from `colors[0]` to `colors[1]` along `angle`, like a CSS
/// linear gradient. Its edges fade over one pixel.
pub fn gradient_border(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    width: f32,
    colors: [Color32; 2],
    angle: f32,
) {
    if rect.width().min(rect.height()) <= 2.0 * (width + 1.0) {
        return;
    }
    let feather = 1.0 / painter.ctx().pixels_per_point();
    let direction = Vec2::new(angle.cos(), angle.sin());
    let extent = rect.width() * direction.x.abs() + rect.height() * direction.y.abs();
    let color = |point: Pos2| {
        let along = (point - rect.center()).dot(direction) / extent.max(1.0) + 0.5;
        mix(colors[0], colors[1], along)
    };
    // From outside in: transparent, solid, solid, transparent.
    let insets = [0.0, feather.min(width * 0.5), width, width + feather];
    let mut mesh = Mesh::default();
    let loops: Vec<Vec<Pos2>> = insets
        .iter()
        .map(|inset| outline(rect.shrink(*inset), radius - inset))
        .collect();
    let count = loops[0].len() as u32;
    for (index, points) in loops.iter().enumerate() {
        let solid = index == 1 || index == 2;
        for point in points {
            let color = color(*point);
            mesh.colored_vertex(*point, if solid { color } else { Color32::TRANSPARENT });
        }
    }
    for band in 0..3 {
        for point in 0..count {
            let next = (point + 1) % count;
            let (a, b) = (band * count + point, band * count + next);
            let (c, d) = ((band + 1) * count + point, (band + 1) * count + next);
            mesh.add_triangle(a, b, c);
            mesh.add_triangle(b, d, c);
        }
    }
    painter.add(Shape::mesh(mesh));
}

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
impl Palette {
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
    pub fn cushion(self, category: Color32, muted: bool) -> [Color32; 4] {
        let fill = mix(
            self.base,
            category,
            if muted {
                0.14
            } else if self.dark {
                0.80
            } else {
                0.86
            },
        );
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
pub fn rounded_gradient(painter: &Painter, r: Rect, radius: f32, colors: [Color32; 2]) {
    if !r.is_positive() {
        return;
    }
    let mut mesh = Mesh::default();
    let points = outline(r, radius);
    let n = points.len() as u32;
    mesh.colored_vertex(r.center(), mix(colors[0], colors[1], 0.5));
    for (i, point) in points.into_iter().enumerate() {
        mesh.colored_vertex(
            point,
            mix(colors[0], colors[1], (point.x - r.left()) / r.width()),
        );
        mesh.add_triangle(0, i as u32 + 1, (i as u32 + 1) % n + 1);
    }
    painter.add(mesh);
}
#[must_use]
pub fn contrast_ink(fill: Color32) -> Color32 {
    let linear = egui::Rgba::from(fill);
    let luminance = 0.2126 * linear.r() + 0.7152 * linear.g() + 0.0722 * linear.b();
    if luminance > 0.179 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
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
}
