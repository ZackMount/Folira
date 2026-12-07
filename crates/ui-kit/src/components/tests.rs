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
                            let target_y = (row_idx as f32 * row_h - v_height / 3.).max(0.);
                            ScalarTrack::chase_scroll(
                                ctx,
                                spring_id,
                                0.,
                                target_y,
                                (v_height * 2.5).max(row_h * 20.),
                            );
                        }
                        let mut scroll = egui::ScrollArea::vertical()
                            .id_salt("disk-tree-rows")
                            .max_height(v_height)
                            .auto_shrink([false, false]);
                        if let Some(off) = ScalarTrack::step_scroll_spring(ctx, spring_id) {
                            scroll = scroll.vertical_scroll_offset(off);
                        }
                        scroll.show_rows(ui, row_h, total_rows, |ui, range| {
                            let list_top = ui.cursor().top() - range.start as f32 * row_h;
                            list_backdrop(
                                ui,
                                scroll_id,
                                &ListBackdrop {
                                    left: ui.cursor().left(),
                                    top: list_top,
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
                        });
                    });
            });
    });
    let repaint = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    let rects = out
        .shapes
        .iter()
        .filter_map(|item| match &item.shape {
            egui::Shape::Rect(r) if r.stroke.width > 0. => Some((r.rect, r.fill, r.stroke.width)),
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
