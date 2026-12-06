use super::*;

#[test]
fn form_controls_share_the_same_column() {
    let ctx = egui::Context::default();
    tokens::apply(
        &ctx,
        tokens::Look::default(),
        tokens::Palette::new(true, tokens::Accent::Aurora),
    );
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(416., 500.))),
            ..egui::RawInput::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.set_width(400.);
                let origin = ui.available_rect_before_wrap().left();
                for label in ["A", "A longer label", "中文"] {
                    let x = key_value_row(ui, label, |ui| ui.available_rect_before_wrap().left());
                    assert!((x - origin - 136.).abs() < 1., "{x} {origin}");
                }
            });
        },
    );
    drop(output);
}

fn test_context(system: bool, reduce_motion: bool) -> egui::Context {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx, system).unwrap();
    tokens::apply(
        &ctx,
        tokens::Look {
            reduce_motion,
            ..tokens::Look::default()
        },
        tokens::Palette::new(false, tokens::Accent::Aurora),
    );
    ctx
}

fn screen(width: f32, scale: f32, time: f64) -> egui::RawInput {
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 600.))),
        time: Some(time),
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .native_pixels_per_point = Some(scale);
    input
}

fn textured_quads(shapes: &[egui::epaint::ClippedShape]) -> Vec<(Rect, Rect)> {
    shapes
        .iter()
        .filter_map(|item| match &item.shape {
            egui::Shape::Mesh(m) if m.texture_id != egui::TextureId::default() => {
                Some((item.clip_rect, m.calc_bounds()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn pills_and_badges_center_ink_vertically() {
    for system in [true, false] {
        let ctx = test_context(system, true);
        for scale in [1., 2.] {
            for label in [
                "Disk",
                "Aa",
                ".*",
                "外观",
                "简体中文",
                "极光",
                "深度 I/O（管理员）",
            ] {
                let mut rects = vec![];
                let output = ctx.run(screen(560., scale, 0.), |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            rects.push(pill(ui, label, true).rect);
                            rects.push(badge(ui, label, Tone::Info).rect);
                            let workspace = workspace_pill(ui, 0, label, true).rect;
                            rects.extend([workspace, workspace]);
                            rects.push(secondary(ui, label).rect);
                            rects.push(mono_pill(ui, label, true).rect);
                        });
                });
                let quads = textured_quads(&output.shapes);
                assert_eq!(quads.len(), rects.len(), "{label}");
                for ((clip, quad), r) in quads.into_iter().zip(rects) {
                    assert!(
                        (quad.min.y * scale).fract().abs() < 1e-3,
                        "pixel snap failed: {label} scale={scale} quad={quad:?}"
                    );
                    assert!(
                        (quad.center().y - r.center().y).abs() <= 2.5,
                        "vertical centering drift: {label} scale={scale} quad={quad:?} rect={r:?}"
                    );
                    assert!(clip.intersect(quad).is_positive());
                }
            }
        }
    }
}

#[test]
fn banner_wraps_without_vertical_clipping() {
    let ctx = test_context(true, true);
    let message = "部分位置可能未收录。请检查完全磁盘访问权限并重新扫描。授予权限后请重新启动应用，以便索引受保护的文件夹。".repeat(2);
    for width in [460., 480.] {
        let mut bottom = 0.;
        let output = ctx.run(screen(width, 2., 0.), |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    banner(ui, Tone::Warning, &message, Some("打开隐私设置"), true);
                    bottom = ui.cursor().top();
                });
        });
        let quads = textured_quads(&output.shapes);
        let (clip, quad) = quads
            .into_iter()
            .max_by(|a, b| a.1.height().total_cmp(&b.1.height()))
            .expect("wrapped banner text quad");
        assert!(quad.height() > 28., "expected multi-line wrap: {quad:?}");
        assert!(
            clip.contains_rect(quad.shrink(1.))
                && quad.bottom() <= bottom + 2.
                && quad.right() <= width + 2.,
            "{clip:?} {quad:?} {bottom}"
        );
    }
}

#[test]
fn compact_value_keeps_both_endpoints() {
    let ctx = test_context(true, true);
    for width in [114., 185.] {
        let output = ctx.run(screen(width, 2., 0.), |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    single_line_value(ui, "63.4 GB free / 926.3 GB", "63.4G free/926.3G");
                });
        });
        let quads = textured_quads(&output.shapes);
        assert_eq!(quads.len(), 1);
        let (clip, quad) = quads[0];
        assert!(quad.width() <= width + 3., "{width} {quad:?}");
        assert!(clip.intersect(quad).is_positive());
    }
}

#[test]
fn segmented_thumb_glides_and_heading_aligns_numeric_columns() {
    let ctx = test_context(true, false);
    let mut choice = 0usize;
    let draw = |t: f64, val: &mut usize| {
        let mut thumb_x = 0.;
        let output = ctx.run(screen(420., 2., t), |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    segmented(ui, val, &[(0, "English"), (1, "简体中文")]);
                    let r = Rect::from_min_size(egui::pos2(0., 80.), vec2(200., 28.));
                    heading_cell(ui, r, "Name", false);
                    heading_cell(ui, r.translate(vec2(200., 0.)), "Size", true);
                });
        });
        for item in &output.shapes {
            if let egui::Shape::Rect(r) = &item.shape
                && r.fill == palette(&ctx).elevated_control
            {
                thumb_x = r.rect.left();
            }
        }
        let quads = textured_quads(&output.shapes);
        let name_q = quads[quads.len() - 2].1;
        let size_q = quads[quads.len() - 1].1;
        assert!(name_q.left() < 20., "{name_q:?}");
        assert!(size_q.right() > 380., "{size_q:?}");
        thumb_x
    };
    let start = draw(0.0, &mut choice);
    choice = 1;
    let _ = draw(0.05, &mut choice);
    let mid = draw(0.12, &mut choice);
    let end = draw(0.6, &mut choice);
    assert!(end > start + 40., "{start} {mid} {end}");
    assert!(
        mid > start && mid < end,
        "thumb should glide smoothly: {start} {mid} {end}"
    );
}

#[test]
fn status_bar_breadcrumbs_center_vertically_and_filter_chips_wrap_within_bounds() {
    let ctx = test_context(true, true);
    let bar = Rect::from_min_size(egui::pos2(6., 200.), vec2(520., tokens::STATUS));
    let mut chip_rects = vec![];
    let mut status_rects = vec![];
    let output = ctx.run(screen(600., 2., 0.), |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let wrap_box = Rect::from_min_size(egui::pos2(12., 12.), vec2(220., 160.));
                ui.scope_builder(egui::UiBuilder::new().max_rect(wrap_box), |ui| {
                    ui.set_width(wrap_box.width());
                    ui.set_max_width(wrap_box.width());
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(Space::XS, Space::XS);
                        for label in [
                            "大文件 · >100 MB",
                            "超大文件 · >1 GB",
                            "空间大户",
                            "云端占位",
                        ] {
                            chip_rects.push(filter_chip(ui, label, false).rect);
                        }
                    });
                });

                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(bar)
                        .layout(egui::Layout::left_to_right(Align::Center)),
                    |ui| {
                        path_breadcrumbs(
                            ui,
                            &[
                                ("/", true),
                                ("Users", true),
                                ("Aether-Windows-x64-20261120.zip", false),
                            ],
                            360.,
                            "",
                        );
                        status_rects.push(
                            status_chip(
                                ui,
                                Some(Tone::Warning),
                                "需要完全磁盘访问权限",
                                Tone::Warning,
                                false,
                            )
                            .rect,
                        );
                    },
                );
            });
    });

    for r in &chip_rects {
        assert!(
            r.right() <= 12. + 220. + 0.01,
            "filter chip overflowed container right edge: {r:?}"
        );
    }
    for r in &status_rects {
        assert!(
            (r.center().y - bar.center().y).abs() < 0.01
                && r.top() >= bar.top() + 2.
                && r.bottom() <= bar.bottom() - 2.,
            "status chip not centered inside 24pt bar: bar={bar:?} r={r:?}"
        );
    }
    let bar_quads: Vec<Rect> = textured_quads(&output.shapes)
        .into_iter()
        .map(|(_, q)| q)
        .filter(|q| q.top() >= bar.top() - 1. && q.bottom() <= bar.bottom() + 1.)
        .collect();
    assert!(
        bar_quads.len() >= 3,
        "expected breadcrumb quads in status bar"
    );
    for q in bar_quads {
        assert!(
            q.top() >= bar.top() + 1. && q.bottom() <= bar.bottom() - 1.,
            "breadcrumb glyph clipped against status bar edge: bar={bar:?} quad={q:?}"
        );
    }
}
