use super::{
    Align, Color32, Icon, Radius, Rect, ScalarTrack, Sense, Space, TextRole, Ui, icon, mix,
    palette, pos2, text, vec2,
};

/// Keep one fixed icon column so changing the active completion never moves its text.
pub fn suggestion_row(
    ui: &mut Ui,
    label: &str,
    desc: &str,
    color: Color32,
    leading: Option<Icon>,
    hint: Option<Icon>,
) -> egui::Response {
    let p = palette(ui.ctx());
    let row_w = ui.available_width();
    let selected = hint.is_some();
    let row_h = (text::line_height(ui.ctx(), TextRole::Body, false).ceil() + 8.).max(26.);
    let (rect, res) = ui.allocate_exact_size(vec2(row_w, row_h), Sense::click());
    let res = res.on_hover_cursor(egui::CursorIcon::PointingHand);
    let hot = ScalarTrack::hover(ui.ctx(), res.id.with("ac-hot"), selected || res.hovered());
    if hot > 0.01 {
        let fill = if selected {
            mix(p.surface0, p.accent[0], 0.14)
        } else {
            p.surface0
        };
        ui.painter()
            .rect_filled(rect, Radius::CONTROL, fill.gamma_multiply(hot));
    }
    let left_pad = Space::SM + 20.;
    if let Some(glyph) = hint.or(leading) {
        icon(
            ui.painter(),
            Rect::from_center_size(
                pos2(rect.left() + Space::SM + 8., rect.center().y),
                egui::Vec2::splat(16.),
            ),
            glyph,
            if selected { p.accent[0] } else { p.subtext },
        );
    }
    let label_w = text::measure_line(ui.ctx(), label, TextRole::Mono, true)
        .width_pt
        .ceil()
        .min((row_w * 0.55).max(80.));
    let label_rect = Rect::from_min_max(
        pos2(rect.left() + left_pad, rect.top()),
        pos2(rect.left() + left_pad + label_w, rect.bottom()),
    );
    text::paint_truncated(
        ui.painter(),
        label_rect,
        Align::Min,
        label,
        TextRole::Mono,
        true,
        color,
    );
    let desc_left = label_rect.right() + Space::MD;
    let desc_right = rect.right() - Space::SM;
    if desc_right > desc_left + 8. {
        let desc_rect =
            Rect::from_min_max(pos2(desc_left, rect.top()), pos2(desc_right, rect.bottom()));
        text::paint_truncated(
            ui.painter(),
            desc_rect,
            Align::Max,
            desc,
            TextRole::Caption,
            false,
            p.subtext,
        );
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_key_and_history_share_the_left_column_without_a_trailing_keycap() {
        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::tokens::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let mut rows = Vec::new();
        text::begin_capture(&ctx);
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.set_width(300.);
                for hint in [Some(Icon::Tab), Some(Icon::Return), None] {
                    rows.push(
                        suggestion_row(
                            ui,
                            "Report",
                            "History",
                            palette(ctx).text,
                            Some(Icon::History),
                            hint,
                        )
                        .rect,
                    );
                }
            });
        });
        assert!(
            text::take_captured(&ctx)
                .iter()
                .all(|t| t != "Tab" && t != "↩")
        );
        for row in rows {
            let icons = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Mesh(mesh) => Some(mesh.calc_bounds()),
                    _ => None,
                })
                .filter(|r| row.contains(r.center()) && r.center().x < row.left() + 24.)
                .collect::<Vec<_>>();
            assert_eq!(icons.len(), 1);
            assert!(icons[0].right() <= row.left() + 26.);
        }
    }
}
