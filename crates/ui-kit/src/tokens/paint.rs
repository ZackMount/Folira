use super::{look, mix, palette};
use egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, Vec2};

#[derive(Clone, PartialEq, Eq)]
struct BackdropCacheKey {
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
    top: Color32,
    bottom: Color32,
    glow: Color32,
}

#[derive(Clone)]
struct BackdropCache {
    key: BackdropCacheKey,
    mesh: std::sync::Arc<Mesh>,
}

pub fn backdrop(ui: &egui::Ui) {
    let pal = palette(ui.ctx());
    let rect = ui.max_rect();
    if !rect.is_positive() {
        return;
    }
    let key = BackdropCacheKey {
        min_x: rect.min.x.to_bits(),
        min_y: rect.min.y.to_bits(),
        max_x: rect.max.x.to_bits(),
        max_y: rect.max.y.to_bits(),
        top: pal.backdrop_top,
        bottom: pal.backdrop_bottom,
        glow: pal.backdrop_glow,
    };
    let slot = egui::Id::new(("folira-backdrop-cache", ui.ctx().viewport_id()));
    let mesh = if let Some(hit) = ui.ctx().data(|d| d.get_temp::<BackdropCache>(slot))
        && hit.key == key
    {
        hit.mesh
    } else {
        // Build a compact 6x6 regular grid across the full opaque viewport rectangle (72 triangles)
        // instead of per-frame 576-triangle rounded fans; NSThemeFrame clips window corners in HW.
        const GRID: usize = 6;
        let mut mesh = Mesh::default();
        mesh.reserve_vertices((GRID + 1) * (GRID + 1));
        mesh.reserve_triangles(GRID * GRID * 2);
        let shade = |tu: f32, tv: f32| {
            let glow = (-3. * (tu * tu + tv * tv)).exp();
            mix(
                mix(pal.backdrop_top, pal.backdrop_bottom, tv),
                pal.backdrop_glow,
                glow * 0.72,
            )
        };
        for iy in 0..=GRID {
            let tv = iy as f32 / GRID as f32;
            let py = rect.min.y + tv * rect.height();
            for ix in 0..=GRID {
                let tu = ix as f32 / GRID as f32;
                let px = rect.min.x + tu * rect.width();
                mesh.colored_vertex(Pos2::new(px, py), shade(tu, tv));
            }
        }
        let stride = (GRID + 1) as u32;
        for iy in 0..GRID as u32 {
            for ix in 0..GRID as u32 {
                let tl = iy * stride + ix;
                let tr = tl + 1;
                let bl = tl + stride;
                let br = bl + 1;
                mesh.add_triangle(tl, tr, bl);
                mesh.add_triangle(tr, br, bl);
            }
        }
        let arc = std::sync::Arc::new(mesh);
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                slot,
                BackdropCache {
                    key,
                    mesh: arc.clone(),
                },
            );
        });
        arc
    };
    ui.painter().add(Shape::Mesh(mesh));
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

/// Points around a rounded rectangle, clockwise from the top left corner's start. Every call returns the same number
/// of points in the same order, so two outlines can be joined into a band.
pub(crate) fn outline(rect: Rect, radius: f32) -> Vec<Pos2> {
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

#[derive(Clone, PartialEq, Eq)]
struct BorderCacheKey {
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
    radius: u32,
    width: u32,
    colors: [Color32; 2],
    angle: u32,
    ppp: u32,
}

#[derive(Clone, Default)]
struct BorderCache {
    entries: Vec<(BorderCacheKey, std::sync::Arc<Mesh>)>,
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
    if colors[0] == colors[1] {
        painter.rect_stroke(rect, radius, (width, colors[0]), egui::StrokeKind::Inside);
        return;
    }
    let ppp = painter.ctx().pixels_per_point();
    let key = BorderCacheKey {
        min_x: rect.min.x.to_bits(),
        min_y: rect.min.y.to_bits(),
        max_x: rect.max.x.to_bits(),
        max_y: rect.max.y.to_bits(),
        radius: radius.to_bits(),
        width: width.to_bits(),
        colors,
        angle: angle.to_bits(),
        ppp: ppp.to_bits(),
    };
    let slot = egui::Id::new(("folira-gradient-border-cache", painter.ctx().viewport_id()));
    let cached = painter.ctx().data(|d| {
        d.get_temp::<BorderCache>(slot).and_then(|c| {
            c.entries
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, m)| m.clone())
        })
    });
    let mesh = if let Some(hit) = cached {
        hit
    } else {
        let feather = 1.0 / ppp;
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
        let arc = std::sync::Arc::new(mesh);
        painter.ctx().data_mut(|d| {
            let cache = d.get_temp_mut_or_default::<BorderCache>(slot);
            if cache.entries.len() >= 16 {
                cache.entries.remove(0);
            }
            cache.entries.push((key, arc.clone()));
        });
        arc
    };
    painter.add(Shape::Mesh(mesh));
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
