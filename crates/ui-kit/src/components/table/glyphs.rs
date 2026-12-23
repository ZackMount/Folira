//! A table can replace every visible label on each frame. Keep the system's
//! line layout but reuse glyph coverage instead of uploading entire lines.
use super::super::sprites::SpriteAtlas;
use crate::{
    macos::text::{self as native, FontStyle, glyphs},
    text,
    tokens::{self, TextRole},
};
use egui::{Align, Color32, ColorImage, Id, Mesh, Painter, Rect, Shape, TextureId, Vec2, vec2};
use rustc_hash::FxHashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct GlyphKey {
    face: u64,
    glyph: u16,
    scale: u32,
    phase: u8,
    dark: bool,
}
const SIDE: usize = 1024;
const PHASES: i32 = 8;
type Atlas = SpriteAtlas<GlyphKey, Vec2, SIDE>;

#[derive(Hash, PartialEq, Eq)]
struct Key {
    text: String,
    style: FontStyle,
    size: u32,
    system: bool,
    limit: Option<u32>,
    dark: bool,
    scale: u32,
}

struct Position {
    base: Vec2,
    color: Color32,
    mesh: Option<Arc<Mesh>>,
}

struct Line {
    last: Mutex<Option<Position>>,
    quads: Vec<(Rect, Rect)>,
    width: f32,
    above_baseline: f32,
    texture: TextureId,
}

#[derive(Default)]
struct Lines {
    entries: FxHashMap<Key, Arc<Line>>,
    quads: usize,
}

impl Line {
    fn new(ctx: &egui::Context, atlas: &mut Atlas, key: &Key) -> Option<Self> {
        let scale = f32::from_bits(key.scale);
        let line = glyphs::shape(
            &key.text,
            key.style,
            f32::from_bits(key.size),
            key.system,
            key.limit.map(f32::from_bits),
        )?;
        let texture = atlas.texture_id();
        let mut quads = Vec::with_capacity(key.text.len().min(96));
        for run in &line.runs {
            for (glyph, x, y) in run.placements() {
                // Whole lines have a one-point left bearing before the origin
                // snaps to device pixels. Preserve it on fractional display scales.
                let subpixel = ((x + 1.) * scale * PHASES as f32).round() as i32;
                let phase = subpixel.rem_euclid(PHASES) as u8;
                let k = GlyphKey {
                    face: run.font_id(),
                    glyph,
                    scale: key.scale,
                    phase,
                    dark: key.dark,
                };
                let Some((_, uv, bearing)) = atlas.lookup(ctx, k, None, || {
                    let mask = run.mask(glyph, scale, f32::from(phase) / PHASES as f32)?;
                    let pixels = mask
                        .alpha
                        .into_iter()
                        .map(|a| {
                            let alpha = if key.dark {
                                let c = f32::from(a) / 255.;
                                ((2. * c - c * c) * 255.).round() as u8
                            } else {
                                a
                            };
                            Color32::from_white_alpha(alpha)
                        })
                        .collect();
                    Some((ColorImage::new(mask.size, pixels), Vec2::from(mask.origin)))
                }) else {
                    continue;
                };
                let origin =
                    vec2(subpixel.div_euclid(PHASES) as f32, -(y * scale).round()) + bearing;
                let rect = Rect::from_min_size(
                    (origin / scale).to_pos2(),
                    uv.size() * (SIDE as f32 / scale),
                );
                quads.push((rect, uv));
            }
        }
        // Rollover changes the texture ID. Never submit a line containing
        // UVs from two different pages to a single mesh.
        (texture == atlas.texture_id()).then_some(Self {
            quads,
            last: Mutex::default(),
            texture,
            width: line.width,
            above_baseline: line.above_baseline,
        })
    }

    fn draw(&self, paint: &Painter, rect: Rect, align: Align, scale: f32, color: Color32) {
        if self.quads.is_empty() {
            return;
        }
        let x = match align {
            Align::Min => rect.left(),
            Align::Max => rect.right() - self.width,
            Align::Center => rect.center().x - self.width * 0.5,
        };
        let y = rect.center().y + self.above_baseline;
        let base = (vec2(x - 1., y) * scale).round() / scale;
        paint.add(Shape::Mesh(self.mesh(base, color)));
    }

    // A fast scroll visits most names just once. Retain a single positioned
    // mesh only after seeing the same line at the same position twice.
    fn mesh(&self, base: Vec2, color: Color32) -> Arc<Mesh> {
        let mut recent = self.last.lock().expect("positioned glyphs");
        let hit = recent
            .as_mut()
            .filter(|hit| hit.base == base && hit.color == color);
        if let Some(mesh) = hit.as_ref().and_then(|hit| hit.mesh.as_ref()) {
            return Arc::clone(mesh);
        }
        let mut mesh = Mesh::with_texture(self.texture);
        mesh.reserve_vertices(self.quads.len() * 4);
        mesh.reserve_triangles(self.quads.len() * 2);
        for &(r, uv) in &self.quads {
            mesh.add_rect_with_uv(r.translate(base), uv, color);
        }
        let mesh = Arc::new(mesh);
        if let Some(hit) = hit {
            hit.mesh = Some(Arc::clone(&mesh));
        } else {
            *recent = Some(Position {
                base,
                color,
                mesh: None,
            });
        }
        mesh
    }
}

fn cached(ctx: &egui::Context, key: Key) -> Option<Arc<Line>> {
    let cache = ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Arc<Mutex<Lines>>>(Id::new("table-glyph-lines"))
            .clone()
    });
    Atlas::with(ctx, "folira-table-glyphs", |atlas| {
        let mut lines = cache.lock().expect("table glyph cache");
        if let Some(line) = lines.entries.get(&key)
            && line.texture == atlas.texture_id()
        {
            return Some(Arc::clone(line));
        }
        let line = Arc::new(Line::new(ctx, atlas, &key)?);
        if lines.entries.len() >= 1024 || lines.quads + line.quads.len() > 64 * 1024 {
            lines.entries.clear();
            lines.quads = 0;
        }
        lines.quads += line.quads.len();
        lines.entries.insert(key, Arc::clone(&line));
        Some(line)
    })
}

fn prepare(
    ctx: &egui::Context,
    label: &str,
    role: TextRole,
    limit: Option<f32>,
) -> Option<Arc<Line>> {
    // Standalone punctuation uses the measured optical midpoint of all ink.
    if label.is_empty()
        || label.len() > 4096
        || native::may_contain_color_emoji(label)
        || !label.chars().any(char::is_alphanumeric)
    {
        return None;
    }
    let (style, size, system) = text::resolve_role(ctx, role, false);
    let scale = ctx.pixels_per_point().clamp(1., 4.);
    let key = Key {
        text: label.to_owned(),
        style,
        size: size.to_bits(),
        system,
        limit: limit.map(|w| w.floor().to_bits()),
        dark: tokens::palette(ctx).dark,
        scale: scale.to_bits(),
    };
    cached(ctx, key)
}

/// Horizontal name panning and painting can share the same shaped line.
#[must_use]
pub fn table_name_width(ctx: &egui::Context, label: &str) -> f32 {
    prepare(ctx, label, TextRole::Body, None).map_or_else(
        || text::measure_line(ctx, label, TextRole::Body, false).width_pt,
        |line| line.width,
    )
}

pub(super) fn paint(
    paint: &Painter,
    rect: Rect,
    align: Align,
    label: &str,
    role: TextRole,
    color: Color32,
    truncate: bool,
) -> bool {
    if rect.width() >= 1.
        && let Some(line) = prepare(paint.ctx(), label, role, truncate.then_some(rect.width()))
    {
        text::record_label(paint, label);
        let scale = paint.ctx().pixels_per_point().clamp(1., 4.);
        line.draw(paint, rect, align, scale, color);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::{Look, Palette};
    use egui::{Context, RawInput};

    #[test]
    fn names_share_coretext_width_and_fallback_across_scales() {
        let ctx = Context::default();
        for (scale, dark, system_font) in [(1., false, true), (2., true, true), (1.5, false, false)]
        {
            let look = Look {
                system_font,
                ..Look::default()
            };
            tokens::apply(&ctx, look, Palette::new(dark, look.accent));
            ctx.set_pixels_per_point(scale);
            drop(ctx.run(RawInput::default(), |ctx| {
                for name in [
                    "目录-é-e\u{301}.rs",
                    "תצוגה العربية.txt",
                    "テスト 한글",
                    "123 456 MB",
                ] {
                    let measured = text::measure_line(ctx, name, TextRole::Body, false);
                    let width = table_name_width(ctx, name);
                    assert!((measured.width_pt - width).abs() < 0.01);
                    let line = prepare(ctx, name, TextRole::Body, None).unwrap();
                    assert!(line.quads.len() > 1, "missing glyphs for {name}");
                    assert!(line.quads.iter().all(|(rect, uv)| {
                        rect.is_positive()
                            && uv.is_positive()
                            && Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.))
                                .contains_rect(*uv)
                    }));
                    assert!(Arc::ptr_eq(
                        &line,
                        &prepare(ctx, name, TextRole::Body, None).unwrap()
                    ));
                }
                for name in ["", "🎞️.jpg", "—", "👍🏽.mov", &"a".repeat(4097)] {
                    assert!(prepare(ctx, name, TextRole::Body, None).is_none());
                }
                let name = "Project 暂存文件 2026.log";
                let truncated = prepare(ctx, name, TextRole::Body, Some(62.)).unwrap();
                assert!(truncated.width <= 62.5 && truncated.width < table_name_width(ctx, name));
            }));
        }
    }

    #[test]
    fn meshes_require_a_repeat_and_never_reuse_stale_ink_or_position() {
        let ctx = Context::default();
        let look = Look::default();
        tokens::apply(&ctx, look, Palette::new(false, look.accent));
        drop(ctx.run(RawInput::default(), |ctx| {
            let line = prepare(ctx, "Project.rs", TextRole::Body, None).unwrap();
            let origin = vec2(6., 20.);
            let first = line.mesh(origin, Color32::WHITE);
            assert_eq!(Arc::strong_count(&first), 1);
            let repeated = line.mesh(origin, Color32::WHITE);
            assert!(Arc::ptr_eq(&repeated, &line.mesh(origin, Color32::WHITE)));
            let moved = line.mesh(origin + vec2(0., 28.), Color32::WHITE);
            assert!(!Arc::ptr_eq(&repeated, &moved));
            assert_eq!(
                moved.vertices[0].pos,
                repeated.vertices[0].pos + vec2(0., 28.)
            );
            let selected = line.mesh(origin, Color32::RED);
            assert!(selected.vertices.iter().all(|v| v.color == Color32::RED));
            assert!(repeated.vertices.iter().all(|v| v.color == Color32::WHITE));
        }));
    }

    #[test]
    fn rotated_atlas_never_reuses_old_uvs() {
        let ctx = Context::default();
        let look = Look::default();
        tokens::apply(&ctx, look, Palette::new(false, look.accent));
        drop(ctx.run(RawInput::default(), |ctx| {
            let get = || prepare(ctx, "Report", TextRole::Body, None);
            let line = get().unwrap();
            Atlas::with(ctx, "folira-table-glyphs", |atlas| {
                let key = GlyphKey {
                    face: 0,
                    glyph: 0,
                    scale: 0,
                    phase: 0,
                    dark: false,
                };
                let (next, _, _) = atlas
                    .lookup(ctx, key, None, || {
                        Some((
                            ColorImage::filled([SIDE - 2; 2], Color32::WHITE),
                            Vec2::ZERO,
                        ))
                    })
                    .unwrap();
                assert_ne!(line.texture, next);
            });
            // The first attempt crosses a page boundary and must take the
            // full-line paint path for this frame. Subsequent hits are safe.
            assert!(get().is_none());
            assert_ne!(get().unwrap().texture, line.texture);
        }));
    }
}
