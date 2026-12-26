use crate::{map::Block, panels::treemap::viewport::CameraView, preferences::DragConfig};
use egui::{Context, Id, Pos2, Rect, Ui, pos2};
use fs_index::EntryId;
use ui_kit::{
    components as c, layers,
    motion::{DurationPreset, Presence, ScalarTrack},
};

const DRAG_THRESHOLD: f32 = 3.5;

#[derive(Clone, Copy)]
struct MarqueeFade {
    rect: Rect,
    anim_id: Id,
}

fn start_marquee_fade(ctx: &Context, key: Id, rect: Rect) {
    if !rect.is_positive() {
        return;
    }
    let gen_key = key.with("fade-gen");
    let seq = ctx.data_mut(|d| {
        let slot = d.get_temp_mut_or(gen_key, 0_u64);
        *slot = slot.wrapping_add(1);
        *slot
    });
    ctx.data_mut(|d| {
        d.insert_temp(
            key.with("fade"),
            MarqueeFade {
                rect,
                anim_id: key.with(("fade-anim", seq)),
            },
        );
    });
}

fn clear_marquee_fade(ctx: &Context, key: Id) {
    ctx.data_mut(|d| d.remove::<MarqueeFade>(key.with("fade")));
}

fn paint_marquee_fade(ui: &mut Ui, key: Id, bounds: Rect) {
    let ctx = ui.ctx().clone();
    let Some(fade) = ctx.data(|d| d.get_temp::<MarqueeFade>(key.with("fade"))) else {
        return;
    };
    let frame = Presence::depart(&ctx, fade.anim_id, DurationPreset::Fast, 1.0, 0.0);
    if !frame.alive {
        clear_marquee_fade(&ctx, key);
        return;
    }
    let mut clipped = ui.new_child(egui::UiBuilder::new().max_rect(bounds));
    clipped.set_clip_rect(bounds.intersect(ui.clip_rect()));
    c::marquee_rect_alpha(&clipped, fade.rect.intersect(bounds), frame.opacity);
}

#[derive(Clone, Copy)]
enum ListMarqueeState {
    Pending {
        screen_origin: Pos2,
        content_origin_x: f32,
        content_origin_y: f64,
        additive: bool,
    },
    Active {
        content_origin_x: f32,
        content_origin_y: f64,
        additive: bool,
        last_range: Option<(usize, usize)>,
        last_primary: usize,
        last_rect: Rect,
    },
}

#[derive(Clone, Copy)]
pub(super) struct ListMarqueeSpec {
    pub id: Id,
    pub reordered: bool,
    pub viewport: Rect,
    pub scroll_offset: f64,
    pub row_h: f32,
    pub total_rows: usize,
    pub drag: DragConfig,
}

fn paint_clipped_marquee(ui: &mut Ui, bounds: Rect, rect: Rect) {
    let mut clipped = ui.new_child(egui::UiBuilder::new().max_rect(bounds));
    clipped.set_clip_rect(bounds.intersect(ui.clip_rect()));
    c::marquee_rect(&clipped, rect);
}

fn pointer_snapshot(ctx: &Context) -> (bool, bool, Option<Pos2>, egui::Modifiers) {
    ctx.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.latest_pos(),
            i.modifiers,
        )
    })
}

/// Convenience dispatcher converting [`update_list_marquee`] events into `Op`s for Search or Disk Tree.
pub(super) fn handle_list_marquee(
    ui: &mut Ui,
    spec: ListMarqueeSpec,
    is_tree: bool,
    out: &mut Vec<crate::browser::Op>,
) {
    match update_list_marquee(ui, spec) {
        Some(ListMarqueeEvent::Update {
            range,
            primary_row,
            additive,
            begin,
        }) => out.push(if is_tree {
            crate::browser::Op::SelectTreeRange {
                range,
                primary_row,
                additive,
                begin,
            }
        } else {
            crate::browser::Op::SelectSearchRange {
                range,
                primary_row,
                additive,
                begin,
            }
        }),
        Some(ListMarqueeEvent::End) => out.push(crate::browser::Op::EndMarquee),
        None => {}
    }
}

pub(super) enum ListMarqueeEvent {
    Update {
        range: Option<(usize, usize)>,
        primary_row: usize,
        additive: bool,
        begin: bool,
    },
    End,
}

fn list_key(id: Id) -> Id {
    id.with("list-marquee-state")
}

#[must_use]
pub(super) fn is_list_marquee_active(ctx: &Context, id: Id) -> bool {
    ctx.data(|d| {
        matches!(
            d.get_temp::<ListMarqueeState>(list_key(id)),
            Some(ListMarqueeState::Active { .. })
        )
    })
}

/// While a list marquee drag is active, smoothly auto-scroll when the pointer nears or
/// passes the top/bottom edge of the list viewport.
#[must_use]
pub(super) fn list_auto_scroll_offset(
    ctx: &Context,
    id: Id,
    spring_id: Id,
    current_offset: f64,
    max_scroll: f64,
    viewport: Rect,
) -> Option<f64> {
    if !is_list_marquee_active(ctx, id) || !ctx.input(|i| i.pointer.primary_down()) {
        return None;
    }
    ScalarTrack::cancel_scroll_spring(ctx, spring_id);
    let pos = ctx.input(|i| i.pointer.latest_pos())?;
    let edge_delta =
        ScalarTrack::edge_auto_scroll_delta(ctx, viewport.top(), viewport.bottom(), pos.y);
    let wheel_delta = -ctx.input(|i| i.smooth_scroll_delta.y);
    let delta = f64::from(edge_delta) + f64::from(wheel_delta);
    if delta.abs() <= 1e-4 {
        return None;
    }
    let next = (current_offset + delta).clamp(0., max_scroll.max(0.));
    ((next - current_offset).abs() > 0.0).then_some(next)
}

fn start_list_pending(
    ctx: &Context,
    layer: egui::LayerId,
    spec: ListMarqueeSpec,
    pos: Option<Pos2>,
    mods: egui::Modifiers,
) -> Option<ListMarqueeState> {
    let p = pos?;
    let scrollable =
        spec.total_rows as f64 * f64::from(spec.row_h) > f64::from(spec.viewport.height()) + 1.;
    let on_scrollbar = scrollable && p.x >= spec.viewport.right() - 10.;
    (spec.viewport.contains(p)
        && !on_scrollbar
        && ctx.layer_id_at(p) == Some(layer)
        && !spec.drag.wants_file_drag(mods))
    .then_some(ListMarqueeState::Pending {
        screen_origin: p,
        content_origin_x: p.x - spec.viewport.left(),
        content_origin_y: (spec.scroll_offset + f64::from(p.y - spec.viewport.top())).max(0.),
        additive: spec.drag.additive_marquee(mods),
    })
}

fn step_active_list_marquee(
    ui: &mut Ui,
    key: Id,
    spec: ListMarqueeSpec,
    cur_pos: Pos2,
    begin: bool,
    state: ListMarqueeState,
) -> Option<ListMarqueeEvent> {
    let ListMarqueeState::Active {
        content_origin_x,
        content_origin_y,
        additive,
        last_range,
        last_primary,
        ..
    } = state
    else {
        return None;
    };
    let scroll_y = spec.scroll_offset;
    layers::suppress_tooltips(ui.ctx());
    let anchor_screen = pos2(
        spec.viewport.left() + content_origin_x,
        spec.viewport.top() + (content_origin_y - scroll_y) as f32,
    );
    let drag_rect = Rect::from_two_pos(anchor_screen, cur_pos).intersect(spec.viewport);
    paint_clipped_marquee(ui, spec.viewport, drag_rect);
    let cur_y = (scroll_y + f64::from(cur_pos.y - spec.viewport.top())).max(0.);
    let row_h64 = f64::from(spec.row_h);
    let (origin_y, cur_y) =
        super::list_exit::live_span(ui.ctx(), spec.id, row_h64, content_origin_y, cur_y);
    let range = row_range_for_span(
        origin_y.min(cur_y),
        origin_y.max(cur_y),
        row_h64,
        spec.total_rows,
    );
    let primary_row = if spec.total_rows == 0 {
        0
    } else {
        ((cur_y / row_h64).floor().max(0.) as usize).min(spec.total_rows - 1)
    };
    let changed = begin || spec.reordered || range != last_range || primary_row != last_primary;
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            key,
            ListMarqueeState::Active {
                content_origin_x,
                content_origin_y,
                additive,
                last_range: range,
                last_primary: primary_row,
                last_rect: drag_rect,
            },
        );
    });
    changed.then_some(ListMarqueeEvent::Update {
        range,
        primary_row,
        additive,
        begin,
    })
}

/// Track and paint rubber-band range selection over a virtualized file list.
pub(super) fn update_list_marquee(ui: &mut Ui, spec: ListMarqueeSpec) -> Option<ListMarqueeEvent> {
    let ctx = ui.ctx().clone();
    let key = list_key(spec.id);
    let (pressed, down, pos, mods) = pointer_snapshot(&ctx);
    let popup_open = egui::Popup::is_any_open(&ctx);
    let mut state = ctx.data(|d| d.get_temp::<ListMarqueeState>(key));

    if pressed && !popup_open {
        state = start_list_pending(&ctx, ui.layer_id(), spec, pos, mods);
    }
    if !down || popup_open {
        let ended = if let Some(ListMarqueeState::Active { last_rect, .. }) = state {
            start_marquee_fade(&ctx, key, last_rect);
            true
        } else {
            false
        };
        ctx.data_mut(|d| d.remove::<ListMarqueeState>(key));
        paint_marquee_fade(ui, key, spec.viewport);
        return ended.then_some(ListMarqueeEvent::End);
    }
    let Some(cur_pos) = pos else {
        ctx.data_mut(|d| match state {
            Some(s) => d.insert_temp(key, s),
            None => d.remove::<ListMarqueeState>(key),
        });
        paint_marquee_fade(ui, key, spec.viewport);
        return None;
    };
    let mut begin = false;
    if let Some(ListMarqueeState::Pending {
        screen_origin,
        content_origin_x,
        content_origin_y,
        additive,
    }) = state
    {
        if (cur_pos - screen_origin).length() < DRAG_THRESHOLD {
            ctx.data_mut(|d| d.insert_temp(key, state.expect("pending")));
            paint_marquee_fade(ui, key, spec.viewport);
            return None;
        }
        begin = true;
        clear_marquee_fade(&ctx, key);
        state = Some(ListMarqueeState::Active {
            content_origin_x,
            content_origin_y,
            additive,
            last_range: None,
            last_primary: 0,
            last_rect: Rect::NOTHING,
        });
    }
    let Some(active) = state else {
        paint_marquee_fade(ui, key, spec.viewport);
        return None;
    };
    step_active_list_marquee(ui, key, spec, cur_pos, begin, active)
}

fn row_range_for_span(
    min_y: f64,
    max_y: f64,
    row_h: f64,
    total_rows: usize,
) -> Option<(usize, usize)> {
    if total_rows == 0 || max_y <= 0. || row_h <= 0. {
        return None;
    }
    let start = (min_y / row_h).floor().max(0.) as usize;
    if start >= total_rows {
        return None;
    }
    let end_raw = ((max_y / row_h).ceil().max(1.) as usize).saturating_sub(1);
    let end = end_raw.min(total_rows - 1);
    (start <= end).then_some((start, end))
}

#[derive(Clone)]
enum TreemapMarqueeState {
    Pending {
        screen_origin: Pos2,
        canvas_origin: Pos2,
        additive: bool,
    },
    Active {
        canvas_origin: Pos2,
        additive: bool,
        last_entries: Vec<EntryId>,
        last_rect: Rect,
    },
}

pub(super) enum TreemapMarqueeEvent {
    Update {
        entries: Vec<EntryId>,
        primary: Option<EntryId>,
        additive: bool,
        begin: bool,
    },
    End,
}

fn map_key(id: Id) -> Id {
    id.with("treemap-marquee-state")
}

#[must_use]
pub(super) fn is_treemap_marquee_active(ctx: &Context, id: Id) -> bool {
    ctx.data(|d| {
        matches!(
            d.get_temp::<TreemapMarqueeState>(map_key(id)),
            Some(TreemapMarqueeState::Active { .. })
        )
    })
}

fn collect_treemap_marquee_entries(
    cam: CameraView,
    drag_rect: Rect,
    cur_pos: Pos2,
    blocks: &[Block],
) -> (Vec<EntryId>, Option<EntryId>) {
    let local_rect = Rect::from_two_pos(
        cam.screen_to_canvas_local(drag_rect.min),
        cam.screen_to_canvas_local(drag_rect.max),
    );
    let cur_local = cam.screen_to_canvas_local(cur_pos);
    let mut entries = Vec::new();
    let mut primary = None;
    for b in blocks {
        if !b.expanded && b.rect.intersects(local_rect) {
            entries.push(b.id);
            if b.rect.contains(cur_local) {
                primary = Some(b.id);
            }
        }
    }
    let primary = primary.or_else(|| entries.last().copied());
    (entries, primary)
}

/// Track and paint rubber-band area selection over the Treemap canvas (camera-aware).
pub(super) fn update_treemap_marquee(
    ui: &mut Ui,
    id: Id,
    cam: CameraView,
    blocks: &[Block],
    drag: DragConfig,
    blocked: bool,
) -> Option<TreemapMarqueeEvent> {
    let bounds = cam.bounds;
    let ctx = ui.ctx().clone();
    let key = map_key(id);
    let (pressed, down, pos, mods) = pointer_snapshot(&ctx);
    let popup_open = egui::Popup::is_any_open(&ctx);
    let mut state = ctx.data(|d| d.get_temp::<TreemapMarqueeState>(key));

    if pressed && !popup_open && !blocked {
        state = pos.and_then(|p| {
            (bounds.contains(p)
                && ctx.layer_id_at(p) == Some(ui.layer_id())
                && !drag.wants_file_drag(mods))
            .then_some(TreemapMarqueeState::Pending {
                screen_origin: p,
                canvas_origin: cam.screen_to_canvas_local(p),
                additive: drag.additive_marquee(mods),
            })
        });
    }
    if !down || popup_open {
        let ended = if let Some(TreemapMarqueeState::Active { last_rect, .. }) = state {
            start_marquee_fade(&ctx, key, last_rect);
            true
        } else {
            false
        };
        ctx.data_mut(|d| d.remove::<TreemapMarqueeState>(key));
        paint_marquee_fade(ui, key, bounds);
        return ended.then_some(TreemapMarqueeEvent::End);
    }
    let Some(cur_pos) = pos else {
        ctx.data_mut(|d| match state {
            Some(s) => d.insert_temp(key, s),
            None => d.remove::<TreemapMarqueeState>(key),
        });
        paint_marquee_fade(ui, key, bounds);
        return None;
    };
    let mut begin = false;
    if let Some(TreemapMarqueeState::Pending {
        screen_origin,
        canvas_origin,
        additive,
    }) = state
    {
        if (cur_pos - screen_origin).length() < DRAG_THRESHOLD {
            ctx.data_mut(|d| d.insert_temp(key, state.expect("pending")));
            paint_marquee_fade(ui, key, bounds);
            return None;
        }
        begin = true;
        clear_marquee_fade(&ctx, key);
        state = Some(TreemapMarqueeState::Active {
            canvas_origin,
            additive,
            last_entries: Vec::new(),
            last_rect: Rect::NOTHING,
        });
    }
    let Some(TreemapMarqueeState::Active {
        canvas_origin,
        additive,
        mut last_entries,
        ..
    }) = state
    else {
        paint_marquee_fade(ui, key, bounds);
        return None;
    };
    layers::suppress_tooltips(&ctx);
    let drag_rect =
        Rect::from_two_pos(cam.canvas_to_screen(canvas_origin), cur_pos).intersect(bounds);
    paint_clipped_marquee(ui, bounds, drag_rect);
    let (entries, primary) = collect_treemap_marquee_entries(cam, drag_rect, cur_pos, blocks);
    let changed = begin || entries != last_entries;
    if changed {
        last_entries.clone_from(&entries);
    }
    ctx.data_mut(|d| {
        d.insert_temp(
            key,
            TreemapMarqueeState::Active {
                canvas_origin,
                additive,
                last_entries,
                last_rect: drag_rect,
            },
        );
    });
    changed.then_some(TreemapMarqueeEvent::Update {
        entries,
        primary,
        additive,
        begin,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::{DragBehavior, DragModifier};
    use egui::{Event, Modifiers, PointerButton, RawInput, vec2};

    fn run_marquee(
        ctx: &Context,
        t: f64,
        modifiers: Modifiers,
        events: Vec<Event>,
        drag: DragConfig,
    ) -> Option<ListMarqueeEvent> {
        let mut ev = None;
        let _ = ctx.run(
            RawInput {
                time: Some(t),
                modifiers,
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400., 300.))),
                ..RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let viewport = Rect::from_min_size(pos2(0., 0.), vec2(400., 240.));
                        ev = update_list_marquee(
                            ui,
                            ListMarqueeSpec {
                                id: Id::new("test-list"),
                                reordered: false,
                                viewport,
                                scroll_offset: 0.,
                                row_h: 24.,
                                total_rows: 20,
                                drag,
                            },
                        );
                    });
            },
        );
        ev
    }

    fn drag_sequence(
        ctx: &Context,
        t: &mut f64,
        mods: Modifiers,
        drag: DragConfig,
    ) -> (Option<ListMarqueeEvent>, Option<ListMarqueeEvent>) {
        let (start, mid) = (pos2(40., 36.), pos2(120., 108.));
        *t += 0.05;
        let _ = run_marquee(
            ctx,
            *t,
            mods,
            vec![
                Event::PointerMoved(start),
                Event::PointerButton {
                    pos: start,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: mods,
                },
            ],
            drag,
        );
        *t += 0.02;
        let update = run_marquee(ctx, *t, mods, vec![Event::PointerMoved(mid)], drag);
        *t += 0.02;
        let end = run_marquee(
            ctx,
            *t,
            Modifiers::NONE,
            vec![Event::PointerButton {
                pos: mid,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
            drag,
        );
        (update, end)
    }

    #[test]
    fn default_marquee_mode_selects_range_on_plain_drag_and_honors_custom_modifier() {
        let ctx = Context::default();
        ui_kit::tokens::apply(
            &ctx,
            ui_kit::tokens::Look::default(),
            ui_kit::tokens::Palette::new(false, ui_kit::tokens::Accent::Monochrome),
        );
        let default_cfg = DragConfig::default();
        assert_eq!(default_cfg.behavior, DragBehavior::MarqueeSelect);
        assert_eq!(default_cfg.modifier, DragModifier::Control);
        assert_eq!(DragModifier::Control.symbol(), "⌃");
        assert!(!default_cfg.wants_file_drag(Modifiers::NONE));
        assert!(default_cfg.wants_file_drag(Modifiers::CTRL));

        let files_ctrl = DragConfig {
            behavior: DragBehavior::DragFiles,
            modifier: DragModifier::Control,
        };
        assert!(files_ctrl.wants_file_drag(Modifiers::NONE));
        assert!(!files_ctrl.wants_file_drag(Modifiers::CTRL));

        let mut t = 0.0;
        let _ = run_marquee(&ctx, t, Modifiers::NONE, vec![], default_cfg);

        let (plain, end) = drag_sequence(&ctx, &mut t, Modifiers::NONE, default_cfg);
        assert!(matches!(
            plain,
            Some(ListMarqueeEvent::Update {
                range: Some((1, 4)),
                primary_row: 4,
                additive: false,
                begin: true,
            })
        ));
        assert!(matches!(end, Some(ListMarqueeEvent::End)));

        let (ctrl_drag, _) = drag_sequence(&ctx, &mut t, Modifiers::CTRL, default_cfg);
        assert!(ctrl_drag.is_none());

        let (ctrl_marquee, _) = drag_sequence(&ctx, &mut t, Modifiers::CTRL, files_ctrl);
        assert!(matches!(
            ctrl_marquee,
            Some(ListMarqueeEvent::Update {
                range: Some((1, 4)),
                begin: true,
                ..
            })
        ));

        // Custom modifier (Option) swaps marquee vs file drag cleanly.
        let marquee_opt = DragConfig {
            behavior: DragBehavior::MarqueeSelect,
            modifier: DragModifier::Option,
        };
        assert!(
            drag_sequence(&ctx, &mut t, Modifiers::ALT, marquee_opt)
                .0
                .is_none()
        );
        assert!(
            drag_sequence(&ctx, &mut t, Modifiers::CTRL, marquee_opt)
                .0
                .is_some()
        );

        // Custom Command modifier switches additive marquee to Option so Command+drag replaces.
        let files_cmd = DragConfig {
            behavior: DragBehavior::DragFiles,
            modifier: DragModifier::Command,
        };
        let (cmd_marquee, _) = drag_sequence(&ctx, &mut t, Modifiers::COMMAND, files_cmd);
        assert!(matches!(
            cmd_marquee,
            Some(ListMarqueeEvent::Update {
                range: Some((1, 4)),
                additive: false,
                begin: true,
                ..
            })
        ));
        assert!(files_cmd.additive_marquee(Modifiers::COMMAND | Modifiers::ALT));
    }

    #[test]
    fn list_auto_scroll_advances_smoothly_even_at_three_million_row_offsets() {
        let ctx = egui::Context::default();
        ui_kit::tokens::apply(
            &ctx,
            ui_kit::tokens::Look::default(),
            ui_kit::tokens::Palette::new(false, ui_kit::tokens::Accent::Monochrome),
        );
        let id = Id::new("huge-list");
        let spring_id = id.with("spring");
        let viewport = Rect::from_min_size(pos2(0., 0.), egui::vec2(500., 300.));
        ctx.data_mut(|d| {
            d.insert_temp(
                list_key(id),
                ListMarqueeState::Active {
                    content_origin_x: 40.,
                    content_origin_y: 100.,
                    additive: false,
                    last_range: None,
                    last_primary: 0,
                    last_rect: viewport,
                },
            );
        });
        let huge_offset = 3_000_000.0_f64 * 28.0;
        let max_scroll = huge_offset + 50_000.0;
        let mut advanced = None;
        let _ = ctx.run(
            RawInput {
                time: Some(0.016),
                predicted_dt: 1. / 120.,
                events: vec![
                    Event::PointerButton {
                        pos: pos2(80., 296.),
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                    Event::PointerMoved(pos2(80., 340.)),
                ],
                ..Default::default()
            },
            |ctx| {
                advanced =
                    list_auto_scroll_offset(ctx, id, spring_id, huge_offset, max_scroll, viewport);
            },
        );
        let next = advanced.expect("auto-scroll must advance past huge f32 offsets");
        assert!(
            next > huge_offset,
            "expected scroll offset > {huge_offset}, got {next}"
        );
    }
}
