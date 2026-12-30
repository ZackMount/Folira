//! A table can replace every visible label on each frame. Keep the system's
//! line layout but reuse glyph coverage instead of uploading entire lines.
mod row;
use super::super::sprites::SpriteAtlas;
use crate::text_cache::TextCache;
use crate::{
    macos::text::{self as native, FontStyle, glyphs},
    text,
    tokens::{self, TextRole},
};
use egui::{Align, Color32, ColorImage, Id, Mesh, Painter, Rect, Shape, TextureId, Vec2, vec2};
pub use row::value_cells;
use std::{
    borrow::Cow,
    ops::Range,
    sync::{Arc, Mutex},
};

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
// Half a MiB of CPU storage retains common glyph coverage at 2×.
type Atlas = SpriteAtlas<GlyphKey, Vec2, SIDE, 128>;

#[derive(Hash, PartialEq, Eq)]
struct Key<'a> {
    text: Cow<'a, str>,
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
    entries: TextCache<Arc<Key<'static>>, Arc<Line>>,
    quads: usize,
}

impl Lines {
    // Evict a few old rows per frame. Clearing the whole table at the
    // capacity boundary would discard labels prepared for the current pass.
    fn insert(&mut self, key: Key<'_>, line: Arc<Line>) {
        let key = key.into_owned();
        self.quads += line.quads.len();
        if let Some(old) = self.entries.insert(Arc::new(key), line) {
            self.quads -= old.quads.len();
        }
        while self.entries.len() > 1024 || self.quads > 64 * 1024 {
            self.quads -= self.entries.evict().quads.len();
        }
    }
}
impl Line {
    fn new(
        ctx: &egui::Context,
        atlas: &mut Atlas,
        key: &Key<'_>,
        line: &glyphs::Line,
    ) -> Option<Self> {
        let scale = f32::from_bits(key.scale);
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
        let base = self.origin(rect, align, scale);
        paint.add(Shape::Mesh(self.mesh(base, color)));
    }
    fn origin(&self, rect: Rect, align: Align, scale: f32) -> Vec2 {
        let x = match align {
            Align::Min => rect.left(),
            Align::Max => rect.right() - self.width,
            Align::Center => rect.center().x - self.width * 0.5,
        };
        let y = rect.center().y + self.above_baseline;
        (vec2(x - 1., y) * scale).round() / scale
    }

    fn append(&self, mesh: &mut Mesh, base: Vec2, color: Color32) {
        for &(r, uv) in &self.quads {
            mesh.add_rect_with_uv(r.translate(base), uv, color);
        }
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
        self.append(&mut mesh, base, color);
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

impl Key<'_> {
    fn into_owned(self) -> Key<'static> {
        Key {
            text: Cow::Owned(self.text.into_owned()),
            ..self
        }
    }

    fn shape(&self) -> Option<glyphs::Line> {
        glyphs::shape(
            &self.text,
            self.style,
            f32::from_bits(self.size),
            self.system,
            self.limit.map(f32::from_bits),
        )
    }
}

fn cache(ctx: &egui::Context) -> Arc<Mutex<Lines>> {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Arc<Mutex<Lines>>>(Id::new("table-glyph-lines"))
            .clone()
    })
}

fn cached(ctx: &egui::Context, key: Key<'_>, drawing: bool) -> Option<Arc<Line>> {
    let cache = cache(ctx);
    Atlas::with(ctx, "folira-table-glyphs", |atlas| {
        let mut lines = cache.lock().expect("table glyph cache");
        lines.line(ctx, atlas, key, drawing)
    })
}

impl Lines {
    fn line(
        &mut self,
        ctx: &egui::Context,
        atlas: &mut Atlas,
        key: Key<'_>,
        drawing: bool,
    ) -> Option<Arc<Line>> {
        // A batch can rotate the page between shaping and painting. Draw
        // previously prepared lines with their own page for this pass only.
        // The next pass will reshape them in parallel on the current page.
        if let Some(line) = self.entries.get(&key)
            && (line.texture == atlas.texture_id() || drawing && atlas.held_for_pass(line.texture))
        {
            return Some(Arc::clone(line));
        }
        let line = Arc::new(Line::new(ctx, atlas, &key, &key.shape()?)?);
        self.insert(key, Arc::clone(&line));
        Some(line)
    }
}

fn make_key<'a>(
    ctx: &egui::Context,
    label: &'a str,
    role: TextRole,
    limit: Option<f32>,
) -> Option<Key<'a>> {
    label_key(
        label,
        text::resolve_role(ctx, role, false),
        limit,
        tokens::palette(ctx).dark,
        ctx.pixels_per_point().clamp(1., 4.),
    )
}

fn label_key(
    label: &str,
    font: (FontStyle, f32, bool),
    limit: Option<f32>,
    dark: bool,
    scale: f32,
) -> Option<Key<'_>> {
    // Standalone punctuation uses the measured optical midpoint of all ink.
    if label.is_empty()
        || label.len() > 4096
        || native::may_contain_color_emoji(label)
        || !label.chars().any(char::is_alphanumeric)
    {
        return None;
    }
    let (style, size, system) = font;
    Some(Key {
        text: Cow::Borrowed(label),
        style,
        size: size.to_bits(),
        system,
        limit: limit.map(|w| w.floor().to_bits()),
        dark,
        scale: scale.to_bits(),
    })
}

fn prepare(
    ctx: &egui::Context,
    label: &str,
    role: TextRole,
    limit: Option<f32>,
) -> Option<Arc<Line>> {
    cached(ctx, make_key(ctx, label, role, limit)?, false)
}

/// Shape the visible names together on large jumps. Small changes and repeated
/// labels stay on the normal single-cell path. A missing rectangle means that
/// the name is horizontally panned instead of truncated.
///
/// # Panics
/// Panics if the table glyph cache is poisoned.
pub fn prepare_table_labels<'a>(
    ctx: &egui::Context,
    labels: impl Iterator<Item = (&'a str, Option<Rect>)>,
) {
    prepare_table_matches(ctx, labels.map(|(s, rect)| (s, rect, &[][..])));
}

type MatchLabel<'a> = (Key<'a>, &'a [Range<usize>]);

fn measure_match((key, ranges): &MatchLabel<'_>) -> Option<glyphs::Measured> {
    glyphs::shape_matched(
        &key.text,
        key.style,
        f32::from_bits(key.size),
        key.system,
        key.limit.map(f32::from_bits),
        ranges,
    )
}

/// Prepare visible table labels and the logical highlight spans on their original text.
///
/// # Panics
/// Panics if a previous panic poisoned the table glyph cache.
pub fn prepare_table_matches<'a>(
    ctx: &egui::Context,
    labels: impl Iterator<Item = (&'a str, Option<Rect>, &'a [Range<usize>])>,
) {
    const BATCH: usize = 8;
    let font = text::resolve_role(ctx, TextRole::Body, false);
    let scale = ctx.pixels_per_point().clamp(1., 4.);
    let dark = tokens::palette(ctx).dark;
    let mut missing: Vec<_> = labels
        .filter_map(|(s, rect, ranges)| {
            let limit = rect.map(|r| r.shrink2(vec2(super::cells::PADDING, 0.)).width());
            if limit.is_some_and(|w| w < 1.) {
                return None;
            }
            label_key(s, font, limit, dark, scale).map(|k| (k, ranges))
        })
        .collect();
    if missing.is_empty() {
        return;
    }
    let cache = cache(ctx);
    // Rotating the atlas retires the previous texture, including cached lines.
    Atlas::with(ctx, "folira-table-glyphs", |atlas| {
        let mut state = cache.lock().expect("table glyph cache");
        state.entries.begin_batch();
        native::highlight::begin_batch();
        missing.retain(|(k, ranges)| {
            let present = state
                .entries
                .visible(k)
                .is_some_and(|l| l.texture == atlas.texture_id());
            let spans = !native::highlight::cacheable(&k.text, ranges)
                || native::highlight::visible(
                    &k.text,
                    k.style,
                    f32::from_bits(k.size),
                    k.system,
                    ranges,
                );
            !present || !spans
        });
    });
    if missing.len() < BATCH && !missing.iter().any(|(_, r)| !r.is_empty()) {
        return;
    }
    let measured = (missing.len() >= BATCH)
        .then(|| glyphs::shape_batch(&missing, measure_match))
        .flatten()
        .unwrap_or_else(|| missing.iter().map(measure_match).collect());
    // Only copied offsets and retained run fonts cross the worker boundary.
    Atlas::with(ctx, "folira-table-glyphs", |atlas| {
        let mut state = cache.lock().expect("table glyph cache");
        for ((key, ranges), result) in missing.into_iter().zip(measured) {
            let Some(shaped) = result else { continue };
            native::highlight::remember(
                &key.text,
                key.style,
                f32::from_bits(key.size),
                key.system,
                ranges,
                shaped.spans,
            );
            if let Some(line) = Line::new(ctx, atlas, &key, &shaped.line) {
                state.insert(key, Arc::new(line));
            }
        }
    });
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
        && let Some(key) = make_key(paint.ctx(), label, role, truncate.then_some(rect.width()))
        && let Some(line) = cached(paint.ctx(), key, true)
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
    fn batched_names_match_serial_layout_with_mixed_scripts_and_clipping() {
        let ctx = Context::default();
        let names: Vec<_> = (0..45)
            .map(|i| format!("/报告/{i}/한글-العربية-e\u{301}.txt"))
            .collect();
        for system_font in [true, false] {
            let look = Look {
                system_font,
                ..Look::default()
            };
            tokens::apply(&ctx, look, Palette::new(false, look.accent));
            drop(ctx.run(RawInput::default(), |ctx| {
                let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(107., 28.));
                for cell in [Some(rect), None] {
                    prepare_table_labels(ctx, names.iter().map(|s| (s.as_str(), cell)));
                    let store = cache(ctx);
                    for text in &names {
                        let limit = cell.map(|r| r.width() - super::super::cells::PADDING * 2.);
                        let key = make_key(ctx, text, TextRole::Body, limit).unwrap();
                        let cached = store.lock().unwrap().entries.get(&key).unwrap().clone();
                        let native = key.shape().unwrap();
                        let serial = Atlas::with(ctx, "folira-table-glyphs", |atlas| {
                            Line::new(ctx, atlas, &key, &native).unwrap()
                        });
                        assert_eq!(cached.quads, serial.quads);
                        assert_eq!(cached.width.to_bits(), serial.width.to_bits());
                        assert_eq!(
                            cached.above_baseline.to_bits(),
                            serial.above_baseline.to_bits()
                        );
                    }
                }
            }));
        }
    }

    #[test]
    fn cache_limits_evict_old_lines_incrementally_and_account_for_replacements() {
        let ctx = Context::default();
        let look = Look::default();
        tokens::apply(&ctx, look, Palette::new(false, look.accent));
        drop(ctx.run(RawInput::default(), |ctx| {
            let mut entries = Lines::default();
            let short = prepare(ctx, "a", TextRole::Body, None).unwrap();
            let long = prepare(ctx, &"a".repeat(128), TextRole::Body, None).unwrap();
            let key = |n| {
                make_key(ctx, &format!("name{n}"), TextRole::Body, None)
                    .unwrap()
                    .into_owned()
            };
            for i in 0..1025 {
                entries.insert(key(i), short.clone());
            }
            assert_eq!(entries.entries.len(), 1024);
            assert!(entries.entries.get(&key(0)).is_none());
            assert!(entries.entries.get(&key(1)).is_some());
            for i in 1..=1024 {
                entries.insert(key(i), long.clone());
            }
            assert_eq!(entries.entries.len(), 512);
            assert_eq!(entries.entries.len(), 512);
            assert_eq!(entries.quads, 64 * 1024);
            assert!(entries.entries.get(&key(1024)).is_some());
        }));
    }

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
            let held = cached(
                ctx,
                make_key(ctx, "Report", TextRole::Body, None).unwrap(),
                true,
            )
            .unwrap();
            assert!(Arc::ptr_eq(&line, &held));
            assert_eq!(
                held.mesh(Vec2::ZERO, Color32::WHITE).texture_id,
                line.texture
            );
            // The first attempt crosses a page boundary and must take the
            // full-line paint path for this frame. Subsequent hits are safe.
            assert!(get().is_none());
            assert_ne!(get().unwrap().texture, line.texture);
        }));
    }
}
