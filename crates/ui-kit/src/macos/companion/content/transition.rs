use super::{Badge, Content, Row, native, rect};
use crate::motion::{handoff_row_alpha, replacement_alpha};
use egui::{Rect, Vec2};
use objc2_foundation::{NSPoint, NSSize};

impl Content {
    pub(in crate::macos::companion) fn restore(&mut self, active: usize) {
        self.active = active;
        self.view.setAlphaValue(1.);
        if let Some(header) = &self.header {
            header.setHidden(false);
        }
        if let Some(marker) = &self.highlight {
            marker.setHidden(false);
            marker.setAlphaValue(1.);
        }
        if let Some(tile) = &self.proxy {
            tile.setHidden(false);
        }
        self.settle();
        for (idx, row) in self.rows.iter_mut().enumerate() {
            row.label.setHidden(false);
            row.badge.view.setHidden(false);
            row.start = f32::from(idx == active);
            row.badge.accent.setAlphaValue(f64::from(row.start));
        }
    }

    pub(in crate::macos::companion) fn marker(&self) -> Option<Rect> {
        self.rows.get(self.active).map(|r| r.rect)
    }

    pub(in crate::macos::companion) fn select(&mut self, active: usize) {
        for row in &mut self.rows {
            row.start = row.badge.accent.alphaValue() as f32;
        }
        self.active = active;
    }

    pub(in crate::macos::companion) fn highlight(&self, target: Rect, progress: f32) {
        if let Some(view) = &self.highlight {
            let bounds = native(self.size.y, target);
            if view.frame() != bounds {
                view.setFrame(bounds);
            }
        }
        for (i, row) in self.rows.iter().enumerate() {
            let end = f32::from(self.active == i);
            if end.to_bits() != row.start.to_bits() {
                row.badge
                    .accent
                    .setAlphaValue(f64::from(egui::lerp(row.start..=end, progress)));
            }
        }
    }

    // Matched text is painted once. Cross-fading two identical layers
    // dims the glyphs at the midpoint, especially on translucent material.
    pub(in crate::macos::companion) fn pair(&mut self, old: &mut Self) -> bool {
        if self.rows.is_empty() || old.rows.is_empty() || (self.size.x - old.size.x).abs() > 0.5 {
            return false;
        }
        if let Some(header) = &old.header {
            header.setHidden(true);
        }
        if let Some(glow) = &old.highlight {
            glow.setHidden(true);
        }
        for old_row in &mut old.rows {
            old_row.exit_alpha = old_row.view.alphaValue();
        }
        for (i, row) in self.rows.iter_mut().enumerate() {
            if let Some((j, prior)) = old.rows.iter().enumerate().find(|(_, p)| p.key == row.key) {
                let actual = prior.view.frame();
                let from = Rect::from_min_size(
                    egui::pos2(
                        actual.origin.x as f32,
                        old.size.y - (actual.origin.y + actual.size.height) as f32,
                    ),
                    egui::vec2(actual.size.width as f32, actual.size.height as f32),
                );
                row.origin = Some((j, from));
                prior.label.setHidden(true);
                // If a reversal interrupts a renumbering before the new
                // digit appears, keep the still-visible number throughout.
                if i == j || prior.badge.digits[0].alphaValue() == 0. {
                    prior.badge.view.setHidden(true);
                    row.start = prior.badge.accent.alphaValue() as f32;
                    row.badge.accent.setAlphaValue(f64::from(row.start));
                }
            }
        }
        true
    }

    // AppKit culls text using the NSView bounds before applying layer
    // transforms. Keep the visible footprint and coordinate space in sync.
    fn size_in_points(&self) -> NSSize {
        NSSize::new(f64::from(self.size.x), f64::from(self.size.y))
    }

    pub(in crate::macos::companion) fn reset_scale(&self) {
        let natural = self.size_in_points();
        if self.view.frame().size != natural {
            self.view.setFrameSize(natural);
            self.view.setBoundsSize(natural);
        }
    }

    fn scale_in(&self, frame: Vec2) -> f32 {
        (frame.x / self.size.x).min(frame.y / self.size.y).min(1.)
    }

    fn fit(&self, frame: Vec2, alpha: f32) {
        self.view.setAlphaValue(f64::from(alpha));
        if alpha == 0. {
            return;
        }
        let scale = self.scale_in(frame);
        let rect = Rect::from_center_size((frame * 0.5).to_pos2(), self.size * scale);
        let bounds = native(frame.y, rect);
        if self.view.frame() != bounds {
            self.view.setFrame(bounds);
            self.view.setBoundsSize(self.size_in_points());
        }
    }

    // A sequential fade of both entire views leaves the panel empty at
    // midpoint. Only instructions crossing the card's ink need to wait.
    fn morph(&self, card: &Self, frame: Vec2, list_weight: f32) {
        card.fit(frame, replacement_alpha(list_weight, false));
        self.fit(frame, list_weight);
        let band = card.size.y * card.scale_in(frame) / self.scale_in(frame);
        let opacity = |row: Rect| f64::from(handoff_row_alpha(list_weight, self.size.y, band, row));
        for row in &self.rows {
            row.view.setAlphaValue(opacity(row.rect));
        }
        if let Some(marker) = &self.highlight
            && let Some(active) = self.marker()
        {
            marker.setAlphaValue(opacity(active));
        }
    }

    pub(in crate::macos::companion) fn transition(
        &self,
        old: Option<&Self>,
        frame: Vec2,
        fade: f32,
        paired: bool,
        from_height: f32,
    ) {
        let Some(old) = old else {
            self.fit(frame, 1.);
            return;
        };
        if old.is_card() {
            self.morph(old, frame, fade);
            return;
        }
        if self.is_card() {
            old.morph(self, frame, 1. - fade);
            return;
        }
        if !paired {
            self.fit(frame, replacement_alpha(fade, true));
            old.fit(frame, replacement_alpha(fade, false));
            return;
        }
        let dy = self.size.y - from_height;
        let travel = if dy.abs() > 0.5 {
            ((frame.y - from_height) / dy).clamp(0., 1.)
        } else {
            fade
        };
        let adding = replacement_alpha(fade, true);
        let removing = replacement_alpha(fade, false);
        self.anchor(frame.y);
        if fade < 1. {
            old.anchor(frame.y);
        }
        old.view.setAlphaValue(f64::from(1. - fade));
        let mut edge = frame.y;
        for (i, row) in self.rows.iter().enumerate().rev() {
            if let Some((prior, from)) = row.origin {
                let target = intermediate(from, row.rect, travel);
                edge = target.top();
                row.position(self.size.y, target);
                if fade < 1. {
                    old.rows[prior].position(old.size.y, target);
                }
                if prior != i && !old.rows[prior].badge.view.isHidden() {
                    // Only the numeral changes. Keep the disc present while
                    // the two labels trade places at the midpoint.
                    let leaving = &old.rows[prior].badge;
                    leaving.labels(removing.min(leaving.digits[0].alphaValue() as f32));
                    row.badge.labels(adding);
                    row.badge.view.setAlphaValue(f64::from(fade));
                }
            } else {
                row.reveal(self.size.y, edge, f64::from(adding * fade));
            }
        }
        if removing > 0. {
            for (i, row) in old.rows.iter().enumerate() {
                if row.label.isHidden() {
                    continue;
                }
                let edge = self
                    .rows
                    .iter()
                    .find_map(|next| {
                        let (j, origin) = next.origin?;
                        (j > i).then(|| intermediate(origin, next.rect, travel).top())
                    })
                    .unwrap_or(frame.y);
                row.reveal(old.size.y, edge, row.exit_alpha * f64::from(removing));
            }
        }
    }

    fn anchor(&self, h: f32) {
        let frame = native(h, rect(0., 0., self.size.x, self.size.y));
        if self.view.frame() != frame {
            self.view.setFrame(frame);
        }
    }

    pub(in crate::macos::companion) fn settle(&mut self) {
        for row in &mut self.rows {
            row.position(self.size.y, row.rect);
            row.badge.view.setAlphaValue(1.);
            row.badge.labels(1.);
            row.view.setAlphaValue(1.);
            row.origin = None;
        }
    }
}

fn intermediate(a: Rect, b: Rect, t: f32) -> Rect {
    Rect::from_min_max(a.min.lerp(b.min, t), a.max.lerp(b.max, t))
}

fn exposed(mut bounds: Rect, edge: f32) -> Option<Rect> {
    bounds.max.y = bounds.max.y.min(edge);
    bounds.is_positive().then_some(bounds)
}

impl Row {
    // Preserve the incoming row's top and never let it paint through the
    // nearest retained row as the space between them expands or closes.
    fn reveal(&self, height: f32, edge: f32, opacity: f64) {
        if let Some(frame) = exposed(self.rect, edge) {
            self.position(height, frame);
            self.view.setAlphaValue(opacity);
        } else {
            self.view.setAlphaValue(0.);
        }
    }

    fn position(&self, height: f32, frame: Rect) {
        let destination = native(height, frame);
        if self.view.frame() != destination {
            self.view.setFrame(destination);
            let offset = f64::from(self.rect.height() - frame.height());
            if (self.view.bounds().origin.y - offset).abs() > f64::EPSILON {
                self.view.setBoundsOrigin(NSPoint::new(0., offset));
            }
        }
    }
}

impl Badge {
    fn labels(&self, alpha: f32) {
        for label in &self.digits {
            label.setAlphaValue(f64::from(alpha));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversing_insertions_never_cover_the_next_instruction() {
        let inserted = rect(8., 146., 336., 87.);
        let below = rect(8., 280., 336., 50.);
        let closed = rect(8., 146., 336., 50.);
        let midway = intermediate(closed, below, 0.6);
        for (start, end) in [
            (closed, below),
            (below, closed),
            (midway, closed),
            (midway, below),
        ] {
            for t in 0..=100 {
                let row = intermediate(start, end, t as f32 / 100.);
                if let Some(visible) = exposed(inserted, row.top()) {
                    assert!(!visible.intersect(row).is_positive());
                    assert!(inserted.contains_rect(visible));
                    assert_eq!(visible.top().to_bits(), inserted.top().to_bits());
                }
            }
        }
        assert_eq!(exposed(inserted, below.top()), Some(inserted));
        assert_eq!(exposed(inserted, closed.top()), None);
    }
}
