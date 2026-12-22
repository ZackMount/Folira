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

#[test]
fn setting_row_aligns_all_controls_right_and_preserves_long_labels() {
    let ctx = test_context(false, true);
    let mut on = true;
    let mut mode = 0u8;
    let mut num = 256u32;
    let long_label = "全局拼写容错搜索（1 处编辑）";
    text::begin_capture(&ctx);
    let mut row_right = 0.0_f32;
    let mut rights = Vec::new();
    let _ = ctx.run(screen(520., 2., 1.0), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.set_width(480.);
            row_right = ui.available_rect_before_wrap().right();
            rights.push(setting_row(ui, long_label, |ui| {
                switch(ui, &mut on, "").rect.right()
            }));
            rights.push(setting_row(ui, "语言", |ui| {
                button(ui, "简体中文", ButtonSpec::default()).rect.right()
            }));
            rights.push(setting_row(ui, "拖拽传输方式", |ui| {
                let s = ui.scope(|ui| {
                    segmented(
                        ui,
                        &mut mode,
                        &[(0, "文件本身（拷贝）"), (1, "移动"), (2, "文件引用")],
                    );
                });
                s.response.rect.right()
            }));
            rights.push(setting_row(ui, "活动日志上限 (MB)", |ui| {
                let (res, _) = numeric_input_response(ui, "num-align", &mut num, 16..=4096, 110.);
                text_input_frame_rect(ui.ctx(), res.id)
                    .unwrap_or(res.rect)
                    .right()
            }));
        });
    });
    for (idx, right) in rights.iter().enumerate() {
        assert!(
            (*right - row_right).abs() < 1.0,
            "control {idx} right edge {right} did not align to row right {row_right}"
        );
    }
    let captured = text::take_captured(&ctx);
    assert!(
        captured.iter().any(|line| line == long_label),
        "expected full untruncated label '{long_label}', got {captured:?}"
    );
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
        let mut visible_rects = 0usize;
        for item in &output.shapes {
            if let egui::Shape::Rect(r) = &item.shape
                && (r.fill != Color32::TRANSPARENT || r.stroke.width > 0.)
            {
                visible_rects += 1;
                assert!(
                    r.rect.right() <= width + 0.01,
                    "banner rect overflowed right edge at width={width}: {:?}",
                    r.rect
                );
            }
        }
        assert!(visible_rects > 0, "expected painted banner frame rects");
    }
    for (action, dismissible) in [
        (None, false),
        (None, true),
        (Some("指南"), false),
        (Some("打开设置"), true),
    ] {
        let output = ctx.run(screen(440., 2., 0.), |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    surface(ui, SurfaceKind::Canvas, Space::SM, |ui| {
                        banner(ui, Tone::Warning, &message, action, dismissible);
                    });
                });
        });
        let mut banner_frame = None;
        for item in &output.shapes {
            if let egui::Shape::Rect(r) = &item.shape
                && (r.fill != Color32::TRANSPARENT || r.stroke.width > 0.)
            {
                assert!(
                    r.rect.left() >= Space::SM - 0.01 && r.rect.right() <= 440. - Space::SM + 0.01,
                    "banner overflowed canvas margin for action={action:?} dismissible={dismissible}: {:?}",
                    r.rect
                );
                if r.stroke.width > 0. {
                    banner_frame = Some(r.rect);
                }
            }
        }
        let frame = banner_frame.expect("banner tinted border rect");
        assert!(
            (frame.left() - Space::SM).abs() <= 0.5
                && (frame.right() - (440. - Space::SM)).abs() <= 0.5,
            "banner must sit symmetrically inside canvas margins for action={action:?} dismissible={dismissible}: {frame:?}"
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

#[test]
fn animated_height_glides_monotonically_on_expand_collapse_and_snaps_reduced_motion() {
    let ctx = egui::Context::default();
    let look = tokens::Look::default();
    tokens::apply(&ctx, look, tokens::Palette::new(true, look.accent));

    let run = |t: f64, target_h: f32| -> (f32, f32) {
        let mut allocated_h = 0.0_f32;
        let mut natural_h = 0.0_f32;
        let _ = ctx.run(
            egui::RawInput {
                time: Some(t),
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400., 600.))),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let r = ui.scope(|ui| {
                        let ((), nat) = animated_height_measured(ui, "test-height", |ui| {
                            if target_h > 0. {
                                let _ =
                                    ui.allocate_exact_size(vec2(200., target_h), Sense::hover());
                            }
                        });
                        natural_h = nat;
                    });
                    allocated_h = r.response.rect.height();
                });
            },
        );
        (allocated_h, natural_h)
    };

    // Initial render settles immediately at 40pt without popping from 0.
    let (h0, nat0) = run(0.0, 40.);
    assert!((h0 - 40.).abs() < 0.5 && (nat0 - 40.).abs() < 0.5);

    // Expanding 40 -> 240 reports natural=240 immediately while allocated height glides monotonically.
    let mut prev = 40.0_f32;
    let mut saw_mid = false;
    for step in 1..=35 {
        let (h, nat) = run(f64::from(step) * 0.02, 240.);
        assert!((nat - 240.).abs() < 0.5);
        assert!(
            h >= prev - 0.1 && h <= 240.5,
            "step={step} prev={prev} h={h}"
        );
        if h > 60. && h < 220. {
            saw_mid = true;
        }
        prev = h;
    }
    assert!(saw_mid, "expected smooth intermediate expansion frames");
    assert!(
        (prev - 240.).abs() < 1.0,
        "expected settled height 240, got {prev}"
    );

    // Collapsing 240 -> 0 glides smoothly back down to 0.
    for step in 36..=85 {
        let (h, nat) = run(f64::from(step) * 0.02, 0.);
        assert!(nat < 0.5);
        assert!(h <= prev + 0.1, "step={step} prev={prev} h={h}");
        prev = h;
    }
    assert!(prev < 1.0, "expected collapsed height ~0, got {prev}");

    // Reduce motion snaps instantaneously.
    let reduced = tokens::Look {
        reduce_motion: true,
        ..look
    };
    tokens::apply(&ctx, reduced, tokens::Palette::new(true, look.accent));
    let (snapped, nat) = run(2.0, 180.);
    assert!((snapped - 180.).abs() < 0.5 && (nat - 180.).abs() < 0.5);
}

#[test]
fn switch_knob_contrasts_with_off_and_on_tracks_in_both_themes() {
    let luma = |c: Color32| {
        0.2126 * f32::from(c.r()) + 0.7152 * f32::from(c.g()) + 0.0722 * f32::from(c.b())
    };
    for dark in [true, false] {
        for accent in tokens::Accent::ALL {
            let ctx = egui::Context::default();
            let look = tokens::Look {
                accent,
                reduce_motion: true,
                ..tokens::Look::default()
            };
            let p = tokens::Palette::new(dark, accent);
            tokens::apply(&ctx, look, p);
            let idle_track = if dark { p.surface0 } else { p.surface1 };
            assert!(
                (luma(p.switch_knob) - luma(idle_track)).abs() > 45.0,
                "dark={dark} accent={accent:?} knob {:?} blends into off track {:?}",
                p.switch_knob,
                idle_track
            );

            for state in [false, true] {
                let mut on = state;
                let out = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(200., 80.))),
                        ..egui::RawInput::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let _ = switch(ui, &mut on, "");
                        });
                    },
                );
                let expected_track = if state { p.accent[0] } else { idle_track };
                let knob_fill = out.shapes.iter().find_map(|item| match &item.shape {
                    egui::Shape::Rect(r)
                        if r.fill.a() == 255
                            && (r.rect.height() - 14.0).abs() < 0.5
                            && r.rect.width() >= 13.5 =>
                    {
                        Some(r.fill)
                    }
                    _ => None,
                });
                let knob_fill = knob_fill.unwrap_or_else(|| {
                    panic!(
                        "expected visible switch knob rect for dark={dark} accent={accent:?} on={state}"
                    )
                });
                assert!(
                    (luma(knob_fill) - luma(expected_track)).abs() > 45.0,
                    "dark={dark} accent={accent:?} on={state} knob {knob_fill:?} blends into track {expected_track:?}"
                );
            }
        }
    }
}

#[test]
fn overlay_header_centers_icon_vertically_with_title() {
    let ctx = egui::Context::default();
    let look = tokens::Look::default();
    tokens::apply(&ctx, look, tokens::Palette::new(true, look.accent));
    let out = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(452., 120.))),
            ..egui::RawInput::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = overlay_header(ui, Icon::Refresh, "软件更新", "关闭");
            });
        },
    );
    let mut quads = textured_quads(&out.shapes);
    quads.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
    assert!(
        quads.len() >= 2,
        "expected icon and title quads in overlay_header, got {}",
        quads.len()
    );
    let icon_q = quads[0].1;
    let title_q = quads[1].1;
    assert!(
        (icon_q.center().y - title_q.center().y).abs() <= 2.0,
        "overlay_header icon not centered with title: icon={icon_q:?} title={title_q:?}"
    );
}

#[test]
fn highlight_pill_stays_tight_without_overlapping_preceding_glyph() {
    let ctx = test_context(true, true);
    let label = "麦当劳.app";
    let start = label.find(".app").expect("match offset");
    let span = start..label.len();
    let ranges = std::slice::from_ref(&span);
    let spans = text::highlight_spans(&ctx, label, TextRole::Body, ranges);
    assert_eq!(spans.len(), 1);
    let (x0, x1) = spans[0];
    let cell = Rect::from_min_size(egui::pos2(0., 0.), vec2(220., 26.));
    let out = ctx.run(screen(300., 2., 0.), |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                highlighted_cell(ui, cell, label, ranges);
            });
    });
    let pill_rect = out
        .shapes
        .iter()
        .find_map(|item| match &item.shape {
            egui::Shape::Rect(r) if r.stroke.width > 0. => Some(r.rect),
            _ => None,
        })
        .expect("highlight pill rect");
    let inner_left = cell.left() + 6.;
    assert!(
        (pill_rect.left() - (inner_left + x0)).abs() <= 0.6,
        "pill left bled into preceding glyph: pill={pill_rect:?} x0={x0}"
    );
    assert!(
        (pill_rect.right() - (inner_left + x1)).abs() <= 0.6,
        "pill right bled too far: pill={pill_rect:?} x1={x1}"
    );
}

#[test]
fn breadcrumbs_scale_with_text_size_and_activate_by_keyboard() {
    let ctx = test_context(true, true);
    let segments = [
        ("/", true),
        ("Users", true),
        ("zack", true),
        ("file.txt", false),
    ];
    let mut small_h = 0.0_f32;
    let mut big_h = 0.0_f32;
    let mut activated = None;
    let _ = ctx.run(screen(600., 2., 0.), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let r = ui.horizontal(|ui| {
                activated = path_breadcrumbs_focused(
                    ui,
                    &segments,
                    500.,
                    "",
                    BreadcrumbFocus {
                        focused: Some(2),
                        activate: true,
                    },
                );
            });
            small_h = r.response.rect.height();
        });
    });
    assert_eq!(activated, Some(2));
    tokens::apply(
        &ctx,
        tokens::Look {
            text_size: 16.0,
            reduce_motion: true,
            ..tokens::Look::default()
        },
        tokens::Palette::new(false, tokens::Accent::Aurora),
    );
    let _ = ctx.run(screen(600., 2., 0.1), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let r = ui.horizontal(|ui| {
                let _ = path_breadcrumbs(ui, &segments, 500., "");
            });
            big_h = r.response.rect.height();
        });
    });
    assert!(
        big_h > small_h + 1.5,
        "breadcrumb bar should scale with font size: small={small_h}, big={big_h}"
    );
}

fn step_nested_list_backdrop(
    ctx: &egui::Context,
    t: f64,
    prim: Option<usize>,
    jump: bool,
) -> (Vec<(Rect, Color32, f32)>, Option<Rect>, std::time::Duration) {
    let (total_rows, v_height, row_h) = (2000usize, 240.0_f32, tokens::ROW);
    let mut target_row_rect = None;
    let out = ctx.run(screen(600., 2., t), |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("h-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_width(540.);
                        ui.spacing_mut().item_spacing.y = 0.;
                        let _ = ui.allocate_exact_size(vec2(540., tokens::HEADER), Sense::hover());
                        let scroll_id = ui.id().with("disk-tree-scroll");
                        let spring_id = scroll_id.with("scroll-spring");
                        if jump && let Some(row_idx) = prim {
                            let target_y = (row_idx as f64 * f64::from(row_h)
                                - f64::from(v_height) / 3.)
                                .max(0.);
                            ScalarTrack::chase_scroll(
                                ctx,
                                spring_id,
                                0.,
                                target_y,
                                f64::from((v_height * 2.5).max(row_h * 20.)),
                            );
                        }
                        let scroll = egui::ScrollArea::vertical()
                            .id_salt("disk-tree-rows")
                            .max_height(v_height)
                            .auto_shrink([false, false]);
                        let explicit_offset = ScalarTrack::step_scroll_spring(ctx, spring_id);
                        show_virtual_rows(
                            scroll,
                            ui,
                            scroll_id,
                            row_h,
                            total_rows,
                            explicit_offset,
                            |ui, range| {
                                let stroke = list_backdrop(
                                    ui,
                                    scroll_id,
                                    &ListBackdrop {
                                        left: ui.cursor().left(),
                                        first_row_top: ui.cursor().top(),
                                        first_row_index: range.start,
                                        width: 540.,
                                        row_h,
                                        visible: range.clone(),
                                        primary: prim,
                                        active_focus: false,
                                    },
                                );
                                for i in range {
                                    let (r, _) =
                                        ui.allocate_exact_size(vec2(540., row_h), Sense::hover());
                                    if Some(i) == prim {
                                        target_row_rect = Some(r);
                                    }
                                }
                                if let Some(stroke) = stroke {
                                    stroke.paint(ui.painter());
                                }
                            },
                        );
                    });
            });
    });
    let repaint = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    let fills: Vec<(Rect, Color32)> = out
        .shapes
        .iter()
        .filter_map(|item| match &item.shape {
            egui::Shape::Rect(r)
                if r.stroke.width == 0.
                    && r.corner_radius.nw >= 5
                    && r.fill != Color32::TRANSPARENT =>
            {
                Some((r.rect, r.fill))
            }
            _ => None,
        })
        .collect();
    let rects = out
        .shapes
        .iter()
        .filter_map(|item| match &item.shape {
            egui::Shape::Rect(r) if r.stroke.width > 0. => {
                let fill = fills
                    .iter()
                    .find(|(fr, _)| (fr.center().y - r.rect.center().y).abs() < 0.5)
                    .map_or(Color32::TRANSPARENT, |(_, c)| *c);
                Some((r.rect, fill, r.stroke.width))
            }
            _ => None,
        })
        .collect();
    (rects, target_row_rect, repaint)
}

#[test]
fn list_backdrop_paints_selection_pill_after_scroll_jump_in_nested_scroll_area() {
    let ctx = egui::Context::default();
    let p = tokens::Palette::new(false, tokens::Accent::Monochrome);
    tokens::apply(&ctx, tokens::Look::default(), p);

    let _ = step_nested_list_backdrop(&ctx, 0.0, Some(2), false);
    let _ = step_nested_list_backdrop(&ctx, 0.5, Some(2), false);
    let mut t = 5.0;
    let (mut pills, mut row_rect, mut repaint) =
        step_nested_list_backdrop(&ctx, t, Some(500), true);
    let mut frames = 0;
    while repaint < std::time::Duration::from_secs(1) && frames < 200 {
        t += 0.016;
        frames += 1;
        (pills, row_rect, repaint) = step_nested_list_backdrop(&ctx, t, Some(500), false);
    }
    let row_rect = row_rect.expect("target row 500 should be visible");
    let hit = pills
        .iter()
        .find(|(r, _, _)| (r.center().y - row_rect.center().y).abs() < 1.5)
        .expect("expected selection pill on row 500");
    assert_ne!(hit.1, p.mantle);
    assert!(hit.2 >= 1.2);
}

#[test]
fn list_backdrop_stays_pixel_aligned_at_four_million_rows_across_live_shifts() {
    let ctx = egui::Context::default();
    let p = tokens::Palette::new(true, tokens::Accent::Monochrome);
    tokens::apply(&ctx, tokens::Look::default(), p);
    let id = egui::Id::new("deep-list-4m-alignment");
    let row_h = tokens::ROW;
    let first_idx = 4_099_000usize;
    let visible = first_idx..(first_idx + 12);

    let step = |t: f64, first: usize, primary: usize| -> (Option<Rect>, Rect) {
        let mut target_row_rect = Rect::NOTHING;
        let out = ctx.run(
            egui::RawInput {
                time: Some(t),
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600., 400.))),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.;
                        ui.add_space(38.0);
                        let vis = first..(first + 12);
                        let stroke = list_backdrop(
                            ui,
                            id,
                            &ListBackdrop {
                                left: ui.cursor().left(),
                                first_row_top: ui.cursor().top(),
                                first_row_index: first,
                                width: 560.,
                                row_h,
                                visible: vis.clone(),
                                primary: Some(primary),
                                active_focus: true,
                            },
                        );
                        for i in vis {
                            let (r, _) = ui.allocate_exact_size(vec2(560., row_h), Sense::hover());
                            if i == primary {
                                target_row_rect = r;
                            }
                        }
                        if let Some(stroke) = stroke {
                            stroke.paint(ui.painter());
                        }
                    });
            },
        );
        let pill = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.stroke.width >= 1.2 => Some(r.rect),
            _ => None,
        });
        (pill, target_row_rect)
    };

    // Initial selection at row 4,099,003.
    let (pill0, row0) = step(0.0, visible.start, first_idx + 3);
    let pill0 = pill0.expect("initial selection pill");
    assert!(
        (pill0.center().y - row0.center().y).abs() < 0.05,
        "initial 4M-row drift: pill={pill0:?} row={row0:?}"
    );

    // Live index update shifts the selected item by +2 rows (4,099,003 -> 4,099,005) while
    // visible window also shifts by +1 row: pill must glide and settle with < 0.05px error!
    let mut t = 0.0;
    let mut last_pill = pill0;
    let mut last_row = row0;
    for _ in 0..45 {
        t += 0.016;
        let (pill, row) = step(t, first_idx + 1, first_idx + 5);
        last_pill = pill.expect("gliding selection pill");
        last_row = row;
    }
    assert!(
        (last_pill.center().y - last_row.center().y).abs() < 0.05,
        "post-update 4M-row drift: pill={last_pill:?} row={last_row:?}"
    );
}

#[test]
fn animated_reveal_glides_open_and_closed_with_exiting_content() {
    let ctx = egui::Context::default();
    let look = tokens::Look::default();
    tokens::apply(&ctx, look, tokens::Palette::new(false, look.accent));

    let step = |t: f64, visible: bool| -> (f32, bool) {
        let mut h = 0.0_f32;
        let mut drew_body = false;
        let _ = ctx.run(
            egui::RawInput {
                time: Some(t),
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(320., 400.))),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    h = animated_reveal(ui, "ext-bar-test", visible, |ui| {
                        drew_body = true;
                        let _ = ui.allocate_exact_size(vec2(200., 44.), Sense::click());
                    });
                });
            },
        );
        (h, drew_body)
    };

    // Initially hidden: zero height and body skipped.
    let (h0, drew0) = step(0.0, false);
    assert_eq!(h0, 0.0);
    assert!(!drew0);

    // Opening glides monotonically from 0 -> 44 with intermediate frames and zero overshoot.
    let mut prev = 0.0_f32;
    let mut saw_open_mid = false;
    for i in 1..=40 {
        let (h, drew) = step(f64::from(i) * 0.016, true);
        assert!(drew);
        assert!(
            h >= prev - 0.05 && h <= 44.1,
            "open i={i} prev={prev} h={h}"
        );
        if h > 6. && h < 38. {
            saw_open_mid = true;
        }
        prev = h;
    }
    assert!(saw_open_mid, "expected smooth open animation frames");
    assert!(
        (prev - 44.).abs() < 0.5,
        "expected settled open height 44, got {prev}"
    );

    // Closing keeps body drawn while smoothly collapsing 44 -> 0 monotonically.
    let mut saw_close_mid = false;
    for i in 41..=100 {
        let (h, drew) = step(f64::from(i) * 0.016, false);
        assert!(h <= prev + 0.05, "close i={i} prev={prev} h={h}");
        if h > 6. && h < 38. {
            assert!(drew, "exiting content must remain visible while collapsing");
            saw_close_mid = true;
        }
        prev = h;
    }
    assert!(saw_close_mid, "expected smooth close animation frames");
    assert_eq!(prev, 0.0, "expected collapsed height 0");

    // Reduced motion snaps immediately on both open and close.
    tokens::apply(
        &ctx,
        tokens::Look {
            reduce_motion: true,
            ..look
        },
        tokens::Palette::new(false, look.accent),
    );
    let (snap_open, drew_open) = step(3.0, true);
    assert!((snap_open - 44.).abs() < 0.5 && drew_open);
    let (snap_close, drew_close) = step(3.016, false);
    assert_eq!(snap_close, 0.0);
    assert!(!drew_close);
}

fn sample_reveal_endpoints(ctx: &egui::Context, t: f64, visible: bool) -> (f32, f32, f32, f32) {
    let mut out = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    let _ = ctx.run(
        egui::RawInput {
            time: Some(t),
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(420., 600.))),
            ..egui::RawInput::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                // Case 1: directly inside `CentralPanel` (`min_rect.max.y > origin.y`) with siblings.
                let _ = ui.allocate_exact_size(vec2(300., 36.), Sense::hover());
                out.1 = animated_reveal(ui, "http-banner-snap-test", visible, |ui| {
                    let _ = ui.allocate_exact_size(vec2(300., 36.), Sense::hover());
                });
                out.0 = ui
                    .allocate_exact_size(vec2(120., 30.), Sense::click())
                    .0
                    .top();

                // Case 2: inside a tight `ui.vertical` card (exact `c::surface` HTTP share layout):
                // both trailing card bottom AND a sibling below inside a card must converge smoothly.
                out.2 = ui
                    .vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        let _ = ui.allocate_exact_size(vec2(300., 30.), Sense::hover());
                        let _ = animated_reveal(ui, "trailing-reveal-snap-test", visible, |ui| {
                            let _ = ui.allocate_exact_size(vec2(300., 36.), Sense::hover());
                        });
                    })
                    .response
                    .rect
                    .bottom();

                // Case 3: leading `animated_reveal` inside a container (`gap_above == 0`).
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let _ = animated_reveal(ui, "leading-reveal-snap-test", visible, |ui| {
                        let _ = ui.allocate_exact_size(vec2(300., 36.), Sense::hover());
                    });
                    out.3 = ui
                        .allocate_exact_size(vec2(120., 28.), Sense::click())
                        .0
                        .top();
                });
            });
        },
    );
    out
}

#[test]
fn animated_reveal_matches_exact_sibling_and_card_endpoints_without_spacing_snap() {
    let ctx = egui::Context::default();
    let look = tokens::Look::default();
    tokens::apply(&ctx, look, tokens::Palette::new(false, look.accent));

    let (hidden_btn_y, h0, hidden_card_bottom, hidden_lead_y) =
        sample_reveal_endpoints(&ctx, 0.0, false);
    assert_eq!(h0, 0.0);

    let mut prev_btn_y = hidden_btn_y;
    for i in 1..=50 {
        let (btn_y, _, _, _) = sample_reveal_endpoints(&ctx, f64::from(i) * 0.016, true);
        assert!(
            btn_y >= prev_btn_y - 0.1,
            "open regressed at {i}: {prev_btn_y} -> {btn_y}"
        );
        prev_btn_y = btn_y;
    }
    assert!(
        (prev_btn_y - (hidden_btn_y + 44.0)).abs() < 0.5,
        "expected open button_y = {}, got {prev_btn_y}",
        hidden_btn_y + 44.0
    );

    let mut last_alive = None;
    let mut settled_close = None;
    for i in 51..=140 {
        let (btn_y, h, card_bottom, lead_y) =
            sample_reveal_endpoints(&ctx, f64::from(i) * 0.016, false);
        assert!(
            btn_y <= prev_btn_y + 0.1,
            "close jumped at {i}: {prev_btn_y} -> {btn_y}"
        );
        prev_btn_y = btn_y;
        if h > 0.0 {
            last_alive = Some((btn_y, h, card_bottom, lead_y));
        } else {
            settled_close = Some((btn_y, card_bottom, lead_y));
            break;
        }
    }
    let (last_btn_y, last_h, last_card_bottom, last_lead_y) =
        last_alive.expect("expected alive closing frames");
    let (final_btn_y, final_card_bottom, final_lead_y) =
        settled_close.expect("expected settled hidden frame");

    assert!((final_btn_y - hidden_btn_y).abs() < 0.1);
    assert!(
        (last_btn_y - final_btn_y).abs() < 1.0,
        "button snapped on collapse completion: last={last_btn_y} (h={last_h}) vs final={final_btn_y}"
    );
    assert!(
        (last_card_bottom - final_card_bottom).abs() < 1.0
            && (final_card_bottom - hidden_card_bottom).abs() < 0.1,
        "trailing card snapped: last={last_card_bottom}, final={final_card_bottom}, hidden={hidden_card_bottom}"
    );
    assert!(
        (last_lead_y - final_lead_y).abs() < 1.0 && (final_lead_y - hidden_lead_y).abs() < 0.1,
        "leading-reveal sibling snapped: last={last_lead_y}, final={final_lead_y}, hidden={hidden_lead_y}"
    );
}

#[test]
fn status_callout_renders_refined_tinted_container_at_narrow_and_wide_widths() {
    let ctx = egui::Context::default();
    let p = tokens::Palette::new(false, tokens::Accent::Monochrome);
    tokens::apply(&ctx, tokens::Look::default(), p);
    let danger = p.tone(tokens::Tone::Danger);

    for width in [140.0_f32, 260.0_f32] {
        let mut rect = Rect::NOTHING;
        let out = ctx.run(
            egui::RawInput {
                time: Some(0.1),
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(width + 20., 300.),
                )),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        ui.allocate_ui(vec2(width, 300.), |ui| {
                            rect = status_callout(
                                ui,
                                tokens::Tone::Danger,
                                Icon::AlertTriangle,
                                "Unsupported filesystem",
                                "This volume format does not support fast indexing.",
                            )
                            .rect;
                        });
                    });
            },
        );
        assert!(
            rect.width() <= width + 0.5 && rect.height() >= 32.,
            "rect={rect:?} width={width}"
        );
        let found_container = out.shapes.iter().any(|s| match &s.shape {
            egui::Shape::Rect(r) => {
                (r.rect.width() - rect.width()).abs() < 1.0
                    && r.fill == danger.bg
                    && r.stroke.color == danger.border
            }
            _ => false,
        });
        assert!(
            found_container,
            "expected tinted danger container at width={width}"
        );
    }
}

#[test]
fn max_font_size_keeps_text_inside_containers() {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx, true).unwrap();
    let look = tokens::Look {
        text_size: *tokens::TEXT.end(),
        reduce_motion: true,
        ..tokens::Look::default()
    };
    let p = tokens::Palette::new(false, tokens::Accent::Monochrome);
    tokens::apply(&ctx, look, p);

    // 1. Sliders at max font size (18.0 pt): value text must stay strictly inside its pill
    //    and sibling sliders must align to a consistent pill width.
    let mut v_text = 18.0_f32;
    let mut v_border = 2.0_f32;
    let mut v_dim = 0.0_f32;
    let mut v_speed = 3.0_f32;
    let out = ctx.run(screen(460., 2., 0.1), |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                ui.set_width(360.);
                let _ = setting_slider(ui, &mut v_text, tokens::TEXT, Unit::Points);
                let _ = setting_slider(ui, &mut v_border, tokens::BORDER, Unit::Points);
                let _ = setting_slider(ui, &mut v_dim, tokens::DIM, Unit::Percent);
                let _ = setting_slider(ui, &mut v_speed, tokens::SPEED, Unit::Speed);
            });
    });
    let pills: Vec<Rect> = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Rect(r)
                if r.fill == p.base && r.stroke.width > 0. && r.rect.width() >= 59. =>
            {
                Some(r.rect)
            }
            _ => None,
        })
        .collect();
    let quads = textured_quads(&out.shapes);
    assert_eq!(pills.len(), 4, "expected 4 slider value pills: {pills:?}");
    assert_eq!(quads.len(), 4, "expected 4 slider value quads: {quads:?}");
    for (pill, (_clip, quad)) in pills.iter().zip(quads.iter()) {
        assert!(
            (pill.width() - pills[0].width()).abs() < 0.5,
            "sibling slider pills should align: {pills:?}"
        );
        // CoreText atlas quads carry 1 pt transparent AA padding on all 4 sides.
        let ink = quad.shrink(1.0);
        assert!(
            ink.left() >= pill.left() + 1.0 && ink.right() <= pill.right() - 1.0,
            "slider value overflowed pill horizontally: ink={ink:?} pill={pill:?}"
        );
        assert!(
            ink.top() >= pill.top() && ink.bottom() <= pill.bottom(),
            "slider value overflowed pill vertically: ink={ink:?} pill={pill:?}"
        );
    }

    // 2. Atomic controls at max font size (18.0 pt): swatch, badge, pill, chip, shortcut recorder,
    //    status chip, and compact single_line_value must all contain their rendered text.
    let mut rects = Vec::new();
    let out = ctx.run(screen(560., 2., 0.2), |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                ui.set_width(480.);
                rects.push(
                    color_swatch_button(ui, "sw", Color32::from_rgb(0x33, 0xCC, 0xFF), false).rect,
                );
                rects.push(badge(ui, "4,899,118 项目", Tone::Neutral).rect);
                rects.push(pill(ui, "文件夹", true).rect);
                rects.push(filter_chip(ui, "大文件 · >100 MB", false).rect);
                rects.push(
                    shortcut_recorder(ui, "rec", "⌥⌘Space", false, "按下快捷键…", "未设置").rect,
                );
                rects.push(
                    status_chip(
                        ui,
                        Some(Tone::Warning),
                        "需要完全磁盘访问权限",
                        Tone::Warning,
                        false,
                    )
                    .rect,
                );
                let before = ui.cursor().min;
                single_line_value(ui, "63.4 GB 可用 / 926.3 GB", "63.4G 可用/926.3G");
                rects.push(Rect::from_min_max(
                    before,
                    egui::pos2(before.x + 480., ui.cursor().top()),
                ));
            });
    });
    for (clip, quad) in textured_quads(&out.shapes) {
        let ink = quad.shrink(1.0);
        let containing = rects.iter().any(|r| {
            ink.left() >= r.left() - 1.
                && ink.right() <= r.right() + 1.
                && ink.top() >= r.top() - 2.
                && ink.bottom() <= r.bottom() + 2.
        });
        assert!(
            containing && clip.intersect(ink).is_positive(),
            "text quad escaped its container at 18pt font: ink={ink:?} clip={clip:?} rects={rects:?}"
        );
    }
}

fn step_multi_select_rows(
    ctx: &egui::Context,
    list_id: egui::Id,
    t: f64,
    rev: u64,
    selected: &[usize],
    marquee: bool,
) -> (Vec<(Rect, u8)>, Vec<Rect>) {
    use crate::motion::{SelectionPresence, SelectionPresenceSample};
    let row_h = tokens::ROW;
    let mut row_rects = Vec::new();
    let out = ctx.run(screen(480., 2., t), |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                let per_row = marquee || selected.len() > 1;
                let single_idx = (!per_row).then(|| selected.first().copied()).flatten();
                let single_key = single_idx.map(|i| i as u64);
                let mut presence = SelectionPresence::begin(ctx, list_id, rev, single_key);
                let backdrop_stroke = list_backdrop(
                    ui,
                    list_id,
                    &ListBackdrop {
                        left: ui.cursor().left(),
                        first_row_top: ui.cursor().top(),
                        first_row_index: 0,
                        width: 440.,
                        row_h,
                        visible: 0..6,
                        primary: single_idx,
                        active_focus: true,
                    },
                );
                let mut strokes = Vec::new();
                for i in 0..6 {
                    let (r, _) = ui.allocate_exact_size(vec2(440., row_h), Sense::hover());
                    row_rects.push(r);
                    let is_single = single_idx == Some(i);
                    let sample = if is_single {
                        SelectionPresenceSample::INACTIVE
                    } else {
                        presence.sample(i as u64, selected.contains(&i))
                    };
                    if let Some(stroke) = table_row_selection_overlay(ui, r, false, sample, true) {
                        strokes.push(stroke);
                    }
                }
                if let Some(stroke) = backdrop_stroke {
                    stroke.paint(ui.painter());
                }
                for stroke in strokes {
                    stroke.paint(ui.painter());
                }
                presence.finish();
            });
    });
    let fills: Vec<(Rect, u8)> = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.stroke.width == 0. && r.corner_radius.nw >= 5 => {
                Some((r.rect, r.fill.a()))
            }
            _ => None,
        })
        .collect();
    let pills = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.stroke.width >= 1.2 => {
                let alpha = fills
                    .iter()
                    .find(|(fr, _)| (fr.center().y - r.rect.center().y).abs() < 0.5)
                    .map_or(0, |(_, a)| *a);
                Some((r.rect, alpha))
            }
            _ => None,
        })
        .collect();
    (pills, row_rects)
}

#[test]
fn multi_select_rows_animate_enter_and_exit_strictly_inside_row_bounds_without_collision() {
    let ctx = egui::Context::default();
    let p = tokens::Palette::new(false, tokens::Accent::Monochrome);
    tokens::apply(&ctx, tokens::Look::default(), p);
    let list_id = egui::Id::new("marquee-rows-test");
    let run = |t, rev, sel: &[usize], m| step_multi_select_rows(&ctx, list_id, t, rev, sel, m);

    // Frame 0: Single selection on row 1.
    let (p0, rows) = run(0.0, 1, &[1], false);
    assert_eq!(p0.len(), 1);

    // Frame 1: Marquee sweeps rows 1, 2, 3 (rev 2). Row 1 stays full; rows 2 & 3 bloom in softly.
    // Crucially: zero pills ever cross a row boundary or overlap each other!
    let (p1, _) = run(0.016, 2, &[1, 2, 3], true);
    assert_eq!(p1.len(), 3, "expected 3 non-colliding row pills: {p1:?}");
    for (idx, &(pill, alpha)) in p1.iter().enumerate() {
        let host = rows[idx + 1];
        assert!(
            pill.top() >= host.top() && pill.bottom() <= host.bottom(),
            "pill {idx} crossed row bounds: pill={pill:?}, host={host:?}"
        );
        if idx == 0 {
            assert_eq!(alpha, 255, "handed-off row 1 should stay solid");
        } else {
            assert!(
                alpha > 10 && alpha < 250,
                "newly entered row {} should animate in, got alpha={alpha}",
                idx + 1
            );
        }
    }

    // Frame 2: Settle, then pull marquee back off row 3 (rev 3) -> row 3 fades out smoothly across
    // multiple frames (still clearly visible after 60 ms).
    let (p_settled, _) = run(0.45, 2, &[1, 2, 3], true);
    assert!(p_settled.iter().all(|&(_, a)| a == 255));
    let (p_exit1, _) = run(0.49, 3, &[1, 2], true);
    assert_eq!(p_exit1.len(), 3, "exiting row 3 should still animate out");
    assert!(
        p_exit1[2].1 > 80 && p_exit1[2].1 < 250,
        "exit1 alpha={}",
        p_exit1[2].1
    );
    let (p_exit2, _) = run(0.55, 3, &[1, 2], true);
    assert_eq!(
        p_exit2.len(),
        3,
        "row 3 should still be fading smoothly at +60ms"
    );
    assert!(p_exit2[2].1 > 20 && p_exit2[2].1 < p_exit1[2].1);

    // Frame 3: After exit finishes (~0.9s), row 3 disappears cleanly.
    let (p_done, _) = run(1.10, 3, &[1, 2], false);
    assert_eq!(p_done.len(), 2);

    // Multi -> Single click on an ALREADY-selected row (row 1): row 2 visibly animates out AND
    // row 1 performs a subtle tactile focus lock-in settle!
    let (p_collapse, _) = run(1.15, 4, &[1], false);
    assert_eq!(
        p_collapse.len(),
        2,
        "departed row 2 must visibly animate out on single-click"
    );
    assert!(
        p_collapse
            .iter()
            .any(|&(r, a)| r.center().y > rows[2].top() && a > 80 && a < 250),
        "departed row 2 should visibly fade: {p_collapse:?}"
    );
    assert!(
        p_collapse
            .iter()
            .any(|&(r, a)| r.center().y < rows[2].top() && a > 120 && a < 250),
        "kept row 1 should perform tactile focus lock-in: {p_collapse:?}"
    );

    // Wait for collapse to finish, re-select multi [1, 2, 3], then single-click an UNSELECTED row 5:
    // rows 1, 2, 3 all animate out AND row 5 smoothly blooms in!
    let _ = run(1.80, 4, &[1], false);
    let _ = run(1.85, 5, &[1, 2, 3], false);
    let _ = run(2.40, 5, &[1, 2, 3], false);
    let (p_fresh, _) = run(2.45, 6, &[5], false);
    assert_eq!(
        p_fresh.len(),
        4,
        "all 3 departed rows fade out while row 5 blooms in"
    );
    let row5_alpha = p_fresh
        .iter()
        .find(|&&(r, _)| r.center().y >= rows[5].top())
        .expect("row 5 pill")
        .1;
    assert!(
        row5_alpha > 15 && row5_alpha < 200,
        "fresh single row 5 alpha={row5_alpha}"
    );
}

#[test]
fn checkbox_tristate_and_drag_app_card_center_icon_and_text() {
    let ctx = egui::Context::default();
    let look = tokens::Look::default();
    tokens::apply(&ctx, look, tokens::Palette::new(false, look.accent));

    for state in [
        CheckState::Unchecked,
        CheckState::Indeterminate,
        CheckState::Checked,
    ] {
        let out = ctx.run(screen(320., 2., 0.2), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let res = checkbox_tristate(ui, state, "Select all");
                assert!(res.rect.height() >= 20.);
            });
        });
        assert_ne!(out.shapes.len(), 0);
    }

    let app_tex = ctx.load_texture(
        "test-app-icon",
        egui::ColorImage::filled([4, 4], Color32::WHITE),
        egui::TextureOptions::LINEAR,
    );
    let mut card_rect = Rect::NOTHING;
    let out = ctx.run(screen(480., 2., 0.3), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.set_width(420.);
            let res = drag_app_card(
                ui,
                Some(&app_tex),
                "Folira.app",
                "Drag directly into System Settings → Full Disk Access",
            );
            card_rect = res.rect;
        });
    });
    assert!(card_rect.height() >= 70., "card_rect={card_rect:?}");
    let icon_rect = textured_quads(&out.shapes)
        .into_iter()
        .map(|(_, r)| r)
        .find(|r| (r.width() - 48.).abs() < 1.0 && (r.height() - 48.).abs() < 1.0)
        .expect("48x48 app icon quad");
    assert!(
        (icon_rect.center().y - card_rect.center().y).abs() <= 1.0,
        "icon not vertically centered in drag card: icon={icon_rect:?} card={card_rect:?}"
    );
}

#[test]
fn highlighted_text_input_handles_spans_and_multibyte_utf8() {
    let ctx = egui::Context::default();
    let look = tokens::Look::default();
    tokens::apply(&ctx, look, tokens::Palette::new(false, look.accent));
    let mut query = "1file: 中文 size:>mb".to_owned();
    let highlights = vec![
        InputHighlight {
            range: 0..6,
            kind: InputSpanKind::Error,
        },
        InputHighlight {
            range: 14..19,
            kind: InputSpanKind::Accent,
        },
        InputHighlight {
            range: 19..22,
            kind: InputSpanKind::Warning,
        },
        // Intentionally out-of-bounds / mid-UTF-8 span must be ignored cleanly without panicking.
        InputHighlight {
            range: 8..10,
            kind: InputSpanKind::Error,
        },
    ];
    let out = ctx.run(screen(480., 2., 0.1), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = text_input(
                ui,
                &mut query,
                TextInputSpec {
                    width: 360.,
                    leading_icon: Some(Icon::Search),
                    clearable: true,
                    border_tone: Some(Tone::Danger),
                    highlights: &highlights,
                    ..TextInputSpec::new("linted-query")
                },
            );
        });
    });
    assert_ne!(out.shapes.len(), 0);
}

#[test]
fn list_scroll_spring_stays_synced_to_gliding_selection_during_fast_hold() {
    let ctx = egui::Context::default();
    let look = tokens::Look::default();
    tokens::apply(&ctx, look, tokens::Palette::new(false, look.accent));
    let list_id = egui::Id::new("fast-hold-synced-list");
    let scroll_id = egui::Id::new("fast-hold-synced-scroll");
    let glide_id = list_selection_glide_id(list_id);
    let row_h = tokens::row_height(&ctx);
    let viewport = row_h * 10.;
    let total_rows = 400usize;
    let max_scroll = (total_rows as f64 * f64::from(row_h) - f64::from(viewport)).max(0.);
    let mut scroll_y = 0.0_f64;
    let mut primary = 9usize;
    let mut saw_smooth_glide = false;

    for frame in 0..24 {
        let t = f64::from(frame) * 0.016;
        if frame > 0 {
            primary = (primary + 4).min(total_rows - 1);
            let target_scroll = ((primary + 1) as f64 * f64::from(row_h) - f64::from(viewport))
                .clamp(0., max_scroll);
            ScalarTrack::chase_scroll_matched(
                &ctx,
                scroll_id,
                glide_id,
                scroll_y,
                target_scroll,
                f64::from(viewport) * 2.5,
            );
        }
        let mut pill_rect = None;
        let out = ctx.run(
            egui::RawInput {
                time: Some(t),
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(600., viewport + 24.),
                )),
                ..egui::RawInput::default()
            },
            |ctx| {
                if let Some(next) = ScalarTrack::step_scroll_spring_synced(
                    ctx,
                    scroll_id,
                    glide_id,
                    Some(primary),
                    row_h,
                    viewport,
                    max_scroll,
                ) {
                    scroll_y = next;
                }
                let first = (scroll_y / f64::from(row_h)).floor() as usize;
                let last = (first + 12).min(total_rows);
                let top_offset = (first as f64 * f64::from(row_h) - scroll_y) as f32;
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let clip = Rect::from_min_size(egui::Pos2::ZERO, vec2(560., viewport));
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(clip));
                        child.set_clip_rect(clip);
                        if let Some(stroke) = list_backdrop(
                            &child,
                            list_id,
                            &ListBackdrop {
                                left: 0.,
                                first_row_top: top_offset,
                                first_row_index: first,
                                width: 560.,
                                row_h,
                                visible: first..last,
                                primary: Some(primary),
                                active_focus: true,
                            },
                        ) {
                            stroke.paint(child.painter());
                        }
                    });
            },
        );
        for s in &out.shapes {
            if let egui::Shape::Rect(r) = &s.shape
                && r.stroke.width >= 1.2
            {
                pill_rect = Some(r.rect);
            }
        }
        let pill = pill_rect.expect("gliding selection pill must stay visible inside viewport");
        assert!(
            pill.top() >= -1.0 && pill.bottom() <= viewport + 1.0,
            "frame {frame}: gliding pill escaped viewport [0, {viewport}]: {pill:?} (scroll_y={scroll_y})"
        );
        let row_screen_y = (primary as f64 * f64::from(row_h) - scroll_y) as f32;
        if (row_screen_y - pill.top()).abs() > 1.5 {
            saw_smooth_glide = true;
        }
    }
    assert!(
        saw_smooth_glide,
        "expected smooth velocity-preserving glide motion instead of instant teleport"
    );
}

fn step_edge_steady_list(
    ctx: &egui::Context,
    ids: (egui::Id, egui::Id, egui::Id),
    row_h: f32,
    viewport: f32,
    t: f64,
    scroll_y: &mut f64,
    primary: usize,
) -> Rect {
    let (list_id, scroll_id, glide_id) = ids;
    let total_rows = 200_000usize;
    let max_scroll = (total_rows as f64 * f64::from(row_h) - f64::from(viewport)).max(0.);
    let mut pill_rect = None;
    let out = ctx.run(
        egui::RawInput {
            time: Some(t),
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(600., viewport + 24.),
            )),
            ..egui::RawInput::default()
        },
        |ctx| {
            if let Some(next) = ScalarTrack::step_scroll_spring_synced(
                ctx,
                scroll_id,
                glide_id,
                Some(primary),
                row_h,
                viewport,
                max_scroll,
            ) {
                *scroll_y = next;
            }
            let first = (*scroll_y / f64::from(row_h)).floor() as usize;
            let last = (first + 16).min(total_rows);
            let top_offset = (first as f64 * f64::from(row_h) - *scroll_y) as f32;
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    let clip = Rect::from_min_size(egui::Pos2::ZERO, vec2(560., viewport));
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(clip));
                    child.set_clip_rect(clip);
                    if let Some(stroke) = list_backdrop(
                        &child,
                        list_id,
                        &ListBackdrop {
                            left: 0.,
                            first_row_top: top_offset,
                            first_row_index: first,
                            width: 560.,
                            row_h,
                            visible: first..last,
                            primary: Some(primary),
                            active_focus: true,
                        },
                    ) {
                        stroke.paint(child.painter());
                    }
                });
        },
    );
    for s in &out.shapes {
        if let egui::Shape::Rect(r) = &s.shape
            && r.stroke.width >= 1.2
        {
            pill_rect = Some(r.rect);
        }
    }
    pill_rect.expect("selection pill must be rendered inside viewport")
}

fn span_f32(vals: &[f32]) -> f32 {
    vals.iter().copied().fold(f32::NEG_INFINITY, f32::max)
        - vals.iter().copied().fold(f32::INFINITY, f32::min)
}

#[test]
fn fast_accelerated_arrow_hold_keeps_selection_pill_steady_at_top_and_bottom_edges() {
    let ctx = egui::Context::default();
    let look = tokens::Look::default();
    tokens::apply(&ctx, look, tokens::Palette::new(false, look.accent));
    let list_id = egui::Id::new("edge-steady-list");
    let scroll_id = egui::Id::new("edge-steady-scroll");
    let glide_id = list_selection_glide_id(list_id);
    let ids = (list_id, scroll_id, glide_id);
    let row_h = tokens::row_height(&ctx);
    // Deliberately non-integer multiple of row_h to catch edge rounding/phase jitter.
    let viewport = row_h * 11.35;
    let total_rows = 200_000usize;
    let max_scroll = (total_rows as f64 * f64::from(row_h) - f64::from(viewport)).max(0.);
    let max_travel = f64::from((viewport * 0.85).clamp(row_h * 4., row_h * 14.));
    let mut scroll_y = 0.0_f64;
    let mut primary = 11usize;
    let mut t = 0.0_f64;

    let _ = step_edge_steady_list(&ctx, ids, row_h, viewport, t, &mut scroll_y, primary);

    // Phase 1: 120 Hz rendering while 30 Hz key-repeats ramp from 1 to 140 rows per repeat.
    let (mut bottom_tops, mut bottom_bottoms) = (Vec::new(), Vec::new());
    let mut prev_scroll = scroll_y;
    for frame in 1..=120usize {
        t += 1.0 / 120.0;
        if frame.is_multiple_of(4) {
            primary = (primary + (1 + (frame / 4) * 5).min(140)).min(total_rows - 1);
            let target = ((primary + 1) as f64 * f64::from(row_h) - f64::from(viewport))
                .clamp(0., max_scroll);
            ScalarTrack::chase_scroll_matched(
                &ctx, scroll_id, glide_id, scroll_y, target, max_travel,
            );
        }
        let pill = step_edge_steady_list(&ctx, ids, row_h, viewport, t, &mut scroll_y, primary);
        if frame >= 12 {
            assert!(scroll_y > prev_scroll, "frame {frame}: must stream down");
            bottom_tops.push(pill.top());
            bottom_bottoms.push(pill.bottom());
        }
        prev_scroll = scroll_y;
    }
    assert!(
        span_f32(&bottom_tops) <= 0.05 && span_f32(&bottom_bottoms) <= 0.05,
        "bottom-edge pill jittered: top_span={:.4}, bot_span={:.4}",
        span_f32(&bottom_tops),
        span_f32(&bottom_bottoms)
    );

    // Let settle, then hold ArrowUp at accelerating speed and verify rock-steady top-edge lock.
    for _ in 0..45 {
        t += 1.0 / 120.0;
        let _ = step_edge_steady_list(&ctx, ids, row_h, viewport, t, &mut scroll_y, primary);
    }
    let (mut top_tops, mut top_bottoms) = (Vec::new(), Vec::new());
    let mut prev_up = scroll_y;
    for frame in 1..=120usize {
        t += 1.0 / 120.0;
        if frame.is_multiple_of(4) {
            primary = primary.saturating_sub((2 + (frame / 4) * 5).min(140));
            let target = (primary as f64 * f64::from(row_h)).clamp(0., max_scroll);
            ScalarTrack::chase_scroll_matched(
                &ctx, scroll_id, glide_id, scroll_y, target, max_travel,
            );
        }
        let pill = step_edge_steady_list(&ctx, ids, row_h, viewport, t, &mut scroll_y, primary);
        if frame >= 24 && scroll_y > 1.0 {
            assert!(scroll_y < prev_up, "frame {frame}: must stream up");
            top_tops.push(pill.top());
            top_bottoms.push(pill.bottom());
        }
        prev_up = scroll_y;
    }
    assert!(top_tops.len() > 30, "expected sustained top-edge streaming");
    assert!(
        span_f32(&top_tops) <= 0.05 && span_f32(&top_bottoms) <= 0.05,
        "top-edge pill jittered: top_span={:.4}, bot_span={:.4}",
        span_f32(&top_tops),
        span_f32(&top_bottoms)
    );
}

struct VirtualRowsRig {
    ctx: egui::Context,
    v_id: egui::Id,
    spring_id: egui::Id,
    glide_id: egui::Id,
    row_h: f32,
    v_height: f32,
    total_rows: usize,
    total_with_pad: usize,
    offset: f64,
    vp: f32,
    t: f64,
}

impl VirtualRowsRig {
    fn new(start_row: usize) -> Self {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(2.0);
        let look = tokens::Look::default();
        tokens::apply(&ctx, look, tokens::Palette::new(false, look.accent));
        let v_id = egui::Id::new(("virtual-rows-list", start_row));
        let row_h = 26.0_f32;
        let v_height = 676.5_f32;
        let total_rows = 4_095_111usize;
        Self {
            ctx,
            v_id,
            spring_id: v_id.with("v-spring"),
            glide_id: list_selection_glide_id(v_id),
            row_h,
            v_height,
            total_rows,
            total_with_pad: total_rows + 2,
            offset: ((start_row + 1) as f64 * f64::from(row_h) - f64::from(v_height)).max(0.),
            vp: v_height,
            t: 0.0,
        }
    }

    fn step(
        &mut self,
        primary: usize,
        trigger: bool,
        init_off: Option<f64>,
    ) -> (Option<Rect>, Option<f32>, f32) {
        self.t += 1.0 / 60.0;
        let mut pill_rect = None;
        let mut target_row_y = None;
        let mut content_h = 0.0_f32;
        let max_scroll =
            (self.total_with_pad as f64 * f64::from(self.row_h) - f64::from(self.vp)).max(0.);
        let ctx = self.ctx.clone();
        let out = ctx.run(
            egui::RawInput {
                time: Some(self.t),
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(800., self.v_height + 40.),
                )),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.;
                        let scroll = egui::ScrollArea::vertical()
                            .id_salt(self.v_id)
                            .max_height(self.v_height)
                            .auto_shrink([false, false]);
                        let explicit =
                            self.resolve_offset(ctx, primary, trigger, init_off, max_scroll);
                        let v_out = show_virtual_rows(
                            scroll,
                            ui,
                            self.v_id,
                            self.row_h,
                            self.total_with_pad,
                            explicit,
                            |ui, range| {
                                let stroke = list_backdrop(
                                    ui,
                                    self.v_id,
                                    &ListBackdrop {
                                        left: ui.cursor().left(),
                                        first_row_top: ui.cursor().top(),
                                        first_row_index: range.start,
                                        width: 760.,
                                        row_h: self.row_h,
                                        visible: range.start..range.end.min(self.total_rows),
                                        primary: Some(primary),
                                        active_focus: true,
                                    },
                                );
                                for r in range {
                                    let (rect, _) = ui.allocate_exact_size(
                                        vec2(760., self.row_h),
                                        egui::Sense::hover(),
                                    );
                                    if r == primary {
                                        target_row_y = Some(rect.top());
                                    }
                                }
                                if let Some(stroke) = stroke {
                                    stroke.paint(ui.painter());
                                }
                            },
                        );
                        self.offset = v_out.offset;
                        self.vp = v_out.inner_rect.height();
                        content_h = v_out.content_size.y;
                    });
            },
        );
        for s in &out.shapes {
            if let egui::Shape::Rect(r) = &s.shape
                && r.stroke.width >= 1.2
            {
                pill_rect = Some(r.rect);
            }
        }
        (pill_rect, target_row_y, content_h)
    }

    fn resolve_offset(
        &self,
        ctx: &egui::Context,
        primary: usize,
        trigger: bool,
        init_off: Option<f64>,
        max_scroll: f64,
    ) -> Option<f64> {
        if let Some(o) = init_off {
            return Some(o);
        }
        if trigger {
            let anchor =
                ScalarTrack::scroll_spring_target(ctx, self.spring_id).unwrap_or(self.offset);
            let top = primary as f64 * f64::from(self.row_h);
            let vp = f64::from(self.vp);
            let next = if top < anchor {
                top
            } else if top + f64::from(self.row_h) > anchor + vp {
                (top + f64::from(self.row_h) - vp).max(0.)
            } else {
                anchor
            };
            if (next - anchor).abs() > 0.5 {
                let max_travel =
                    f64::from((self.vp * 0.85).clamp(self.row_h * 4., self.row_h * 14.));
                ScalarTrack::chase_scroll_matched(
                    ctx,
                    self.spring_id,
                    self.glide_id,
                    self.offset,
                    next,
                    max_travel,
                );
            }
        }
        ScalarTrack::step_scroll_spring_synced(
            ctx,
            self.spring_id,
            self.glide_id,
            Some(primary),
            self.row_h,
            self.vp,
            max_scroll,
        )
    }

    fn assert_single_step_steady(&mut self, start_row: usize, step_delta: isize, label: &str) {
        let mut primary = start_row;
        let mut pill_tops = Vec::new();
        let mut rest_row_ys = Vec::new();
        for _ in 0..5 {
            primary = primary.checked_add_signed(step_delta).expect("valid row");
            for f in 0..24 {
                let (pill, row_y, _) = self.step(primary, f == 0, None);
                let pill = pill.expect("edge pill must stay visible");
                pill_tops.push(pill.top());
                if f == 23 {
                    let ry = row_y.expect("target row must be rendered");
                    rest_row_ys.push(ry);
                    assert!(
                        (pill.top() - (ry + 1.0)).abs() <= 0.1,
                        "start={start_row} {label}: pill {:.3} misaligned with row {:.3}",
                        pill.top(),
                        ry
                    );
                }
            }
        }
        assert!(
            span_f32(&pill_tops) <= 0.1,
            "start={start_row} {label}: pill jittered by {:.3} pt",
            span_f32(&pill_tops)
        );
        assert!(
            span_f32(&rest_row_ys) <= 0.1,
            "start={start_row} {label}: resting row Y drifted by {:.3} pt",
            span_f32(&rest_row_ys)
        );
    }
}

#[test]
fn virtual_rows_normal_step_down_and_up_have_zero_jitter_even_on_four_million_rows() {
    for &start_row in &[50usize, 10_000, 500_000, 2_000_000] {
        let mut rig = VirtualRowsRig::new(start_row);
        let mut content_h = 0.0_f32;
        for _ in 0..3 {
            let init = rig.offset;
            content_h = rig.step(start_row, false, Some(init)).2;
        }
        let expected_h = rig.total_with_pad as f32 * rig.row_h;
        assert!(
            (content_h - expected_h).abs() <= 16.0,
            "start={start_row}: content_size.y={content_h} expected≈{expected_h}"
        );
        rig.assert_single_step_steady(start_row, 1, "bottom");

        forget_list_selection(&rig.ctx, rig.v_id);
        ScalarTrack::cancel_scroll_spring(&rig.ctx, rig.spring_id);
        rig.offset = start_row as f64 * f64::from(rig.row_h);
        for _ in 0..3 {
            let init = rig.offset;
            let _ = rig.step(start_row, false, Some(init));
        }
        rig.assert_single_step_steady(start_row, -1, "top");
    }
}

#[test]
fn virtual_rows_adopts_manual_wheel_scroll_and_clamps_sharply_shrinking_lists() {
    let ctx = egui::Context::default();
    let look = tokens::Look::default();
    tokens::apply(&ctx, look, tokens::Palette::new(false, look.accent));
    let v_id = egui::Id::new("virtual-rows-wheel-shrink");
    let row_h = 26.0_f32;
    let v_height = 260.0_f32;

    let run = |t: f64,
               total: usize,
               explicit: Option<f64>,
               events: Vec<egui::Event>|
     -> (f64, std::ops::Range<usize>, f32) {
        let mut off = 0.0_f64;
        let mut seen = 0..0;
        let mut ch = 0.0_f32;
        let _ = ctx.run(
            egui::RawInput {
                time: Some(t),
                events,
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400., v_height))),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.;
                        let scroll = egui::ScrollArea::vertical()
                            .id_salt(v_id)
                            .max_height(v_height)
                            .auto_shrink([false, false]);
                        let out = show_virtual_rows(
                            scroll,
                            ui,
                            v_id,
                            row_h,
                            total,
                            explicit,
                            |ui, range| {
                                seen = range.clone();
                                for _ in range {
                                    let _ = ui.allocate_exact_size(
                                        vec2(380., row_h),
                                        egui::Sense::hover(),
                                    );
                                }
                            },
                        );
                        off = out.offset;
                        ch = out.content_size.y;
                    });
            },
        );
        (off, seen, ch)
    };

    // Start at row 0 of 1000 rows, then wheel down.
    let _ = run(0.016, 1_000, Some(0.0), vec![]);
    let (after_wheel, _, _) = run(
        0.032,
        1_000,
        None,
        vec![
            egui::Event::PointerMoved(pos2(100., 100.)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., -120.),
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert!(
        after_wheel > 20.0,
        "manual wheel scroll must advance virtual offset, got {after_wheel}"
    );
    let mut wheel_t = 0.032_f64;
    let mut after_wheel_settle = after_wheel;
    for _ in 0..20 {
        wheel_t += 1.0 / 60.0;
        after_wheel_settle = run(wheel_t, 1_000, None, vec![]).0;
    }
    assert!(
        after_wheel_settle > after_wheel && after_wheel_settle >= 100.0,
        "smoothed wheel scroll must settle cleanly ({after_wheel} -> {after_wheel_settle})"
    );

    // Jump deep into a 4M-row list, then shrink sharply to 5 rows without explicit reset.
    let deep = 2_000_000.0 * f64::from(row_h);
    let (at_deep, deep_range, _) = run(wheel_t + 0.1, 4_000_000, Some(deep), vec![]);
    assert!(
        (at_deep - deep).abs() < 1.0 && deep_range.start >= 1_999_999,
        "at_deep={at_deep} deep={deep} range={deep_range:?}"
    );

    let (shrunk_off, shrunk_range, shrunk_h) = run(wheel_t + 0.2, 5, None, vec![]);
    assert_eq!(shrunk_off, 0.0, "shrinking list must clamp offset to 0");
    assert_eq!(shrunk_range, 0..5);
    assert!(
        (shrunk_h - 5.0 * row_h).abs() <= 4.0,
        "content height must shrink immediately, got {shrunk_h}"
    );
    let (_, _, settled_h) = run(wheel_t + 0.25, 5, None, vec![]);
    assert!(
        (settled_h - 5.0 * row_h).abs() < 0.5,
        "settled content height must match shrunk list, got {settled_h}"
    );
}

#[test]
fn menu_item_shortcuts_share_consistent_baseline_across_mixed_glyphs() {
    let ctx = egui::Context::default();
    let look = tokens::Look::default();
    tokens::apply(&ctx, look, tokens::Palette::new(false, look.accent));
    let shortcuts = ["⌘O / ↩", "Space", "⌘↩", "⌘C", "⇧⌘C", "⌘⌫"];
    let mut row_rects = Vec::new();
    let out = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(320., 320.))),
            ..egui::RawInput::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.set_width(240.);
                for (i, sc) in shortcuts.iter().enumerate() {
                    if i == 3 {
                        menu_divider(ui);
                    }
                    let res = menu_item(
                        ui,
                        format!("操作 {i}"),
                        MenuItemSpec {
                            icon: Some(Icon::Copy),
                            shortcut: Some(sc),
                            ..MenuItemSpec::default()
                        },
                    );
                    row_rects.push(res.rect);
                }
            });
        },
    );
    assert_eq!(row_rects.len(), shortcuts.len());
    // Every shortcut mesh sits on the right side of its row; verify its vertical quad top/bottom
    // relative to its row center stays consistent across uppercase, lowercase, and key symbols.
    let mut shortcut_mids = Vec::new();
    for rect in &row_rects {
        let mut right_mesh_rect: Option<Rect> = None;
        for clipped in &out.shapes {
            if let egui::Shape::Mesh(m) = &clipped.shape {
                let bounds = m.calc_bounds();
                if bounds.center().y >= rect.top()
                    && bounds.center().y <= rect.bottom()
                    && bounds.left() > rect.center().x
                {
                    right_mesh_rect = Some(bounds);
                }
            }
        }
        let bounds = right_mesh_rect.expect("shortcut text quad");
        shortcut_mids.push((
            bounds.top() - rect.center().y,
            bounds.bottom() - rect.center().y,
        ));
    }
    let min_top = shortcut_mids
        .iter()
        .map(|(t, _)| *t)
        .fold(f32::INFINITY, f32::min);
    let max_top = shortcut_mids
        .iter()
        .map(|(t, _)| *t)
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        (max_top - min_top) <= 1.0,
        "shortcut quads drifted vertically across mixed glyphs: {shortcut_mids:?}"
    );
}

#[test]
fn floating_scrollbar_fades_in_and_out_smoothly_and_respects_reduced_motion() {
    let ctx = egui::Context::default();
    let look = tokens::Look::default();
    tokens::apply(&ctx, look, tokens::Palette::new(false, look.accent));
    crate::motion::apply_style_timing(&ctx, look);

    let step = |t: f64, hover: Option<egui::Pos2>| -> Option<u8> {
        let events = match hover {
            Some(pos) => vec![egui::Event::PointerMoved(pos)],
            None => vec![egui::Event::PointerGone],
        };
        let out = ctx.run(
            egui::RawInput {
                time: Some(t),
                events,
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(260., 160.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("fade-scroll-test")
                            .max_height(160.)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.allocate_space(vec2(240., 1200.));
                            });
                    });
            },
        );
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.rect.width() <= 12. && r.rect.height() >= 20. => {
                    Some(r.fill.a())
                }
                _ => None,
            })
            .max()
    };

    // Dormant idle: completely hidden.
    let _ = step(0.0, None);
    let _ = step(0.5, None);
    assert_eq!(step(1.0, None).unwrap_or(0), 0);

    // Hovering list fades scrollbar in smoothly instead of snapping straight to full opacity.
    let _ = step(1.01, Some(egui::pos2(80., 80.)));
    let mid_in = step(1.05, Some(egui::pos2(80., 80.))).unwrap_or(0);
    let settled_in = step(1.40, Some(egui::pos2(80., 80.))).unwrap_or(0);
    assert!(
        mid_in > 0 && mid_in < settled_in,
        "expected gradual fade-in, got mid={mid_in} settled={settled_in}"
    );

    // Leaving list fades scrollbar out smoothly rather than vanishing instantaneously.
    let _ = step(1.41, None);
    let mid_out = step(1.50, None).unwrap_or(0);
    let settled_out = step(2.00, None).unwrap_or(0);
    assert!(
        mid_out > 0 && mid_out < settled_in,
        "expected gradual fade-out, got mid={mid_out} peak={settled_in}"
    );
    assert_eq!(
        settled_out, 0,
        "expected scrollbar to settle to transparent"
    );

    // Reduced motion disables scrollbar fade timing immediately.
    let reduced = tokens::Look {
        reduce_motion: true,
        ..look
    };
    crate::motion::apply_style_timing(&ctx, reduced);
    assert_eq!(ctx.style().animation_time, 0.);
}

#[test]
fn table_cell_strikethrough_draws_horizontal_line_over_text() {
    let ctx = egui::Context::default();
    let look = tokens::Look::default();
    let p = tokens::Palette::new(false, look.accent);
    tokens::apply(&ctx, look, p);
    let cell = Rect::from_min_size(egui::pos2(12., 20.), vec2(220., 26.));
    let out = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(320., 80.))),
            ..egui::RawInput::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                table_cell_strikethrough(ui, cell, "deleted-video.mp4", p.red, false);
            });
        },
    );
    let strike = out.shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::LineSegment { points, stroke }
            if (points[0].y - points[1].y).abs() < 0.01 && stroke.color == p.red =>
        {
            Some((*points, *stroke))
        }
        _ => None,
    });
    let (pts, line_stroke) =
        strike.expect("strikethrough cell should emit a red horizontal strike line");
    assert!(
        pts[1].x - pts[0].x > 40.0,
        "strike line should span label width: {pts:?}"
    );
    assert!(
        pts[0].y > cell.top() + 4. && pts[0].y < cell.bottom() - 4.,
        "strike line should cross vertical optical middle of cell: {pts:?}"
    );
    assert!(line_stroke.width >= 1.0 && line_stroke.width <= 1.5);
}

#[test]
fn text_input_width_stays_fixed_across_empty_short_and_long_text() {
    let ctx = test_context(true, true);
    let long = "ext:zip;dmg alloc:>500mb ".repeat(10);
    let mut rects = Vec::new();
    let mut trailing_xs = Vec::new();
    for (idx, initial) in ["", "ee", long.as_str()].into_iter().enumerate() {
        let mut buf = initial.to_owned();
        let mut frame_rect = Rect::NOTHING;
        let mut next_x = 0.0_f32;
        let _ = ctx.run(screen(600., 2., idx as f64 * 0.1), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = Space::XS;
                    let edit = text_input(
                        ui,
                        &mut buf,
                        TextInputSpec {
                            width: 240.0,
                            leading_icon: Some(Icon::Search),
                            clearable: true,
                            ..TextInputSpec::new("fixed-width-input")
                        },
                    );
                    frame_rect = text_input_frame_rect(ctx, edit.id).expect("frame rect");
                    let tail = icon_button(ui, Icon::Help, "", false);
                    next_x = tail.rect.left();
                });
            });
        });
        rects.push(frame_rect);
        trailing_xs.push(next_x);
    }
    for (idx, r) in rects.iter().enumerate() {
        assert!(
            (r.width() - 240.0).abs() < 0.01,
            "case {idx}: expected exact width 240.0, got {}",
            r.width()
        );
    }
    for (idx, &x) in trailing_xs.iter().enumerate() {
        assert!(
            (x - trailing_xs[0]).abs() < 0.01,
            "case {idx}: trailing button shifted horizontally: {trailing_xs:?}"
        );
    }
}

#[test]
fn selection_pill_layers_fill_below_icons_and_stroke_above_icons() {
    let ctx = egui::Context::default();
    let p = tokens::Palette::new(false, tokens::Accent::Monochrome);
    tokens::apply(&ctx, tokens::Look::default(), p);
    let row_h = tokens::ROW;

    let run = |multi: bool| {
        let list_id = egui::Id::new(("sel-layer-order", multi));
        ctx.run(
            egui::RawInput {
                time: Some(1.0),
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400., 160.))),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.;
                        let backdrop_stroke = list_backdrop(
                            ui,
                            list_id,
                            &ListBackdrop {
                                left: ui.cursor().left(),
                                first_row_top: ui.cursor().top(),
                                first_row_index: 0,
                                width: 360.,
                                row_h,
                                visible: 0..3,
                                primary: (!multi).then_some(1),
                                active_focus: true,
                            },
                        );
                        let mut rows = Vec::new();
                        let mut row_strokes = Vec::new();
                        for i in 0..3 {
                            let (r, _) = ui.allocate_exact_size(vec2(360., row_h), Sense::hover());
                            if multi && i == 1 {
                                let sample = crate::motion::SelectionPresenceSample {
                                    progress: 1.,
                                    entering: true,
                                };
                                if let Some(s) =
                                    table_row_selection_overlay(ui, r, false, sample, true)
                                {
                                    row_strokes.push(s);
                                }
                            }
                            rows.push(r);
                        }
                        // Layer 1: row icon painted between fill (Layer 0) and stroke (Layer 2).
                        let icon_pos = rows[1].left_center() + vec2(tokens::PAD, 0.);
                        ui.painter().circle_filled(icon_pos, 6., p.red);
                        paint_selection_strokes(ui.painter(), backdrop_stroke, row_strokes);
                    });
            },
        )
    };

    for multi in [false, true] {
        let out = run(multi);
        let fill = out
            .shapes
            .iter()
            .enumerate()
            .find_map(|(i, s)| match &s.shape {
                egui::Shape::Rect(r)
                    if r.stroke.width == 0.
                        && r.corner_radius.nw >= 5
                        && r.fill != Color32::TRANSPARENT =>
                {
                    Some((i, r.rect))
                }
                _ => None,
            })
            .expect("selection fill");
        let icon_idx = out
            .shapes
            .iter()
            .position(|s| matches!(&s.shape, egui::Shape::Circle(c) if c.fill == p.red))
            .expect("row icon");
        let stroke = out
            .shapes
            .iter()
            .enumerate()
            .find_map(|(i, s)| match &s.shape {
                egui::Shape::Rect(r) if r.stroke.width >= 1.2 && r.fill == Color32::TRANSPARENT => {
                    Some((i, r.rect))
                }
                _ => None,
            })
            .expect("selection stroke");
        assert!(fill.0 < icon_idx && icon_idx < stroke.0);
        assert!((fill.1.center().y - stroke.1.center().y).abs() < 0.01);
        assert!((fill.1.width() - stroke.1.width()).abs() < 0.01);
    }
}

#[test]
fn inline_choice_switch_keeps_popup_anchor_and_glides_to_its_new_width() {
    for reduced in [false, true] {
        let ctx = test_context(false, reduced);
        let render = |time, label: &str, active: bool, limit| {
            let mut anchor = None;
            let output = ctx.run(screen(650., 2., time), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    animated_inline(ui, "filter-state", (label, active), |ui| {
                        ui.horizontal(|ui| {
                            let res = option_button(
                                ui,
                                if active { Icon::HardDrive } else { Icon::Globe },
                                label,
                                active,
                                limit,
                            );
                            anchor = Some((res.id, res.rect.width()));
                            if active {
                                icon_button(ui, Icon::Close, "Clear", false);
                            }
                        });
                    });
                });
            });
            let (id, width) = anchor.unwrap();
            (id, width, output.shapes.len())
        };
        let (_, wide, _) = render(1., "Everywhere and more", false, 240.);
        let (id, _, _) = render(1.4, "Everywhere and more", false, 240.);
        let (new_id, at_start, ghosts) = render(1.6, "/", true, 240.);
        let (_, between, _) = render(1.633, "/", true, 240.);
        let mut settled = (id, 0., 0);
        for i in 3..70 {
            settled = render(1.6 + f64::from(i) / 60., "/", true, 240.);
        }
        assert_eq!(id, new_id);
        assert!(settled.1 >= 75.9 && settled.1 < wide);
        if reduced {
            assert_eq!(at_start, settled.1);
            assert_eq!(between, settled.1);
        } else {
            assert!(between > settled.1 && between < wide);
            assert!(ghosts > settled.2);
        }
        let (_, resized, _) = render(3.1, "/", true, 57.);
        assert_eq!(resized, 57.);
    }
}

#[test]
fn choice_menus_share_keyboard_cursor_shrink_and_dismissal() {
    for reduced in [false, true] {
        let ctx = test_context(true, reduced);
        let id = Id::new("choice-popup");
        let mut time = 0.;
        let mut run = |open: bool, count: usize, enabled: bool, key: Option<egui::Key>| {
            time += 1. / 60.;
            let mut input = screen(440., 2., time);
            if let Some(key) = key {
                for pressed in [true, false] {
                    input.events.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                        repeat: false,
                    });
                }
            }
            let mut value = None;
            drop(ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.add_enabled_ui(enabled, |ui| {
                        let trigger = field_button(ui, 160., None, "source");
                        let (choice, _) = select_popup(ui, &trigger, id, open, None, || {
                            (0..count).map(|n| (n, "label", Some(n == 1))).collect()
                        });
                        if let Some(choice) = choice {
                            assert!(value.replace(choice).is_none());
                        }
                    });
                });
            }));
            (value, egui::Popup::is_id_open(&ctx, id))
        };
        assert_eq!(run(false, 4, true, None), (None, false));
        assert_eq!(run(true, 4, true, None), (None, true));
        assert_eq!(run(false, 4, true, Some(egui::Key::End)), (None, true));
        assert_eq!(
            run(false, 2, true, Some(egui::Key::Enter)),
            (Some(1), false)
        );
        assert_eq!(run(true, 3, true, None), (None, true));
        assert_eq!(run(false, 3, true, Some(egui::Key::Escape)), (None, false));
        assert_eq!(run(true, 3, true, None), (None, true));
        assert_eq!(run(false, 0, true, None), (None, false));
        assert_eq!(run(true, 3, true, None), (None, true));
        assert_eq!(run(false, 3, false, Some(egui::Key::Enter)), (None, false));
        assert!(
            ctx.data(|d| d.get_temp::<usize>(id.with("option")))
                .is_none()
        );
    }
}
