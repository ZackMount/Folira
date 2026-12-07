use crate::{map::Block, preferences::DragBehavior};
use egui::{Context, Id, Pos2, Rect, Ui, pos2};
use fs_index::{EntryId, VolumeIndex};
use ui_kit::{components as c, layers, motion::ScalarTrack};

const DRAG_THRESHOLD: f32 = 3.5;

#[derive(Clone)]
enum ListMarqueeState {
    Pending {
        screen_origin: Pos2,
        content_origin: Pos2,
        additive: bool,
    },
    Active {
        content_origin: Pos2,
        additive: bool,
        last_range: Option<(usize, usize)>,
        last_primary: usize,
    },
}

#[derive(Clone, Copy)]
pub(super) struct ListMarqueeSpec {
    pub id: Id,
    pub viewport: Rect,
    pub scroll_offset: f32,
    pub row_h: f32,
    pub total_rows: usize,
    pub drag_behavior: DragBehavior,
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
    current_offset: f32,
    max_scroll: f32,
    viewport: Rect,
) -> Option<f32> {
    if !is_list_marquee_active(ctx, id) || !ctx.input(|i| i.pointer.primary_down()) {
        return None;
    }
    ScalarTrack::cancel_scroll_spring(ctx, spring_id);
    let pos = ctx.input(|i| i.pointer.latest_pos())?;
    let delta = ScalarTrack::edge_auto_scroll_delta(ctx, viewport.top(), viewport.bottom(), pos.y);
    if delta == 0. {
        return None;
    }
    let next = (current_offset + delta).clamp(0., max_scroll);
    ((next - current_offset).abs() > 0.01).then_some(next)
}

fn start_list_pending(
    ctx: &Context,
    layer: egui::LayerId,
    spec: ListMarqueeSpec,
    list_top: f32,
    pos: Option<Pos2>,
    mods: egui::Modifiers,
) -> Option<ListMarqueeState> {
    let p = pos?;
    let scrollable = spec.total_rows as f32 * spec.row_h > spec.viewport.height() + 1.;
    let on_scrollbar = scrollable && p.x >= spec.viewport.right() - 10.;
    (spec.viewport.contains(p)
        && !on_scrollbar
        && ctx.layer_id_at(p) == Some(layer)
        && !spec.drag_behavior.wants_file_drag(mods.ctrl))
    .then_some(ListMarqueeState::Pending {
        screen_origin: p,
        content_origin: pos2(p.x - spec.viewport.left(), (p.y - list_top).max(0.)),
        additive: mods.command,
    })
}

/// Track and paint rubber-band range selection over a virtualized file list.
pub(super) fn update_list_marquee(ui: &mut Ui, spec: ListMarqueeSpec) -> Option<ListMarqueeEvent> {
    let ctx = ui.ctx().clone();
    let key = list_key(spec.id);
    let list_top = spec.viewport.top() - spec.scroll_offset;
    let (pressed, down, pos, mods) = pointer_snapshot(&ctx);
    let popup_open = egui::Popup::is_any_open(&ctx);
    let mut state = ctx.data(|d| d.get_temp::<ListMarqueeState>(key));

    if pressed && !popup_open {
        state = start_list_pending(&ctx, ui.layer_id(), spec, list_top, pos, mods);
    }
    if !down || popup_open {
        let ended = matches!(state, Some(ListMarqueeState::Active { .. }));
        ctx.data_mut(|d| d.remove::<ListMarqueeState>(key));
        return ended.then_some(ListMarqueeEvent::End);
    }
    let Some(cur_pos) = pos else {
        ctx.data_mut(|d| match state {
            Some(s) => d.insert_temp(key, s),
            None => d.remove::<ListMarqueeState>(key),
        });
        return None;
    };
    let mut begin = false;
    if let Some(ListMarqueeState::Pending {
        screen_origin,
        content_origin,
        additive,
    }) = state
    {
        if (cur_pos - screen_origin).length() < DRAG_THRESHOLD {
            ctx.data_mut(|d| d.insert_temp(key, state.expect("pending")));
            return None;
        }
        begin = true;
        state = Some(ListMarqueeState::Active {
            content_origin,
            additive,
            last_range: None,
            last_primary: 0,
        });
    }
    let Some(ListMarqueeState::Active {
        content_origin,
        additive,
        mut last_range,
        mut last_primary,
    }) = state
    else {
        return None;
    };
    layers::suppress_tooltips(&ctx);
    let anchor_screen = pos2(
        spec.viewport.left() + content_origin.x,
        list_top + content_origin.y,
    );
    paint_clipped_marquee(
        ui,
        spec.viewport,
        Rect::from_two_pos(anchor_screen, cur_pos).intersect(spec.viewport),
    );
    let cur_y = (cur_pos.y - list_top).max(0.);
    let range = row_range_for_span(
        content_origin.y.min(cur_y),
        content_origin.y.max(cur_y),
        spec.row_h,
        spec.total_rows,
    );
    let primary_row = if spec.total_rows == 0 {
        0
    } else {
        ((cur_y / spec.row_h).floor().max(0.) as usize).min(spec.total_rows - 1)
    };
    let changed = begin || range != last_range || primary_row != last_primary;
    last_range = range;
    last_primary = primary_row;
    ctx.data_mut(|d| {
        d.insert_temp(
            key,
            ListMarqueeState::Active {
                content_origin,
                additive,
                last_range,
                last_primary,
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

fn row_range_for_span(
    min_y: f32,
    max_y: f32,
    row_h: f32,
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
        origin: Pos2,
        additive: bool,
    },
    Active {
        origin: Pos2,
        additive: bool,
        last_entries: Vec<EntryId>,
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

/// Track and paint rubber-band area selection over the Treemap canvas.
pub(super) fn update_treemap_marquee(
    ui: &mut Ui,
    id: Id,
    bounds: Rect,
    blocks: &[Block],
    index: &VolumeIndex,
    drag_behavior: DragBehavior,
) -> Option<TreemapMarqueeEvent> {
    let ctx = ui.ctx().clone();
    let key = map_key(id);
    let (pressed, down, pos, mods) = pointer_snapshot(&ctx);
    let popup_open = egui::Popup::is_any_open(&ctx);
    let mut state = ctx.data(|d| d.get_temp::<TreemapMarqueeState>(key));

    if pressed && !popup_open {
        state = pos.and_then(|p| {
            (bounds.contains(p)
                && ctx.layer_id_at(p) == Some(ui.layer_id())
                && !drag_behavior.wants_file_drag(mods.ctrl))
            .then_some(TreemapMarqueeState::Pending {
                origin: p,
                additive: mods.command,
            })
        });
    }
    if !down || popup_open {
        let ended = matches!(state, Some(TreemapMarqueeState::Active { .. }));
        ctx.data_mut(|d| d.remove::<TreemapMarqueeState>(key));
        return ended.then_some(TreemapMarqueeEvent::End);
    }
    let Some(cur_pos) = pos else {
        ctx.data_mut(|d| match state {
            Some(s) => d.insert_temp(key, s),
            None => d.remove::<TreemapMarqueeState>(key),
        });
        return None;
    };
    let mut begin = false;
    if let Some(TreemapMarqueeState::Pending { origin, additive }) = state {
        if (cur_pos - origin).length() < DRAG_THRESHOLD {
            ctx.data_mut(|d| d.insert_temp(key, state.expect("pending")));
            return None;
        }
        begin = true;
        state = Some(TreemapMarqueeState::Active {
            origin,
            additive,
            last_entries: Vec::new(),
        });
    }
    let Some(TreemapMarqueeState::Active {
        origin,
        additive,
        mut last_entries,
    }) = state
    else {
        return None;
    };
    layers::suppress_tooltips(&ctx);
    let drag_rect = Rect::from_two_pos(origin, cur_pos).intersect(bounds);
    paint_clipped_marquee(ui, bounds, drag_rect);

    let local_rect = drag_rect.translate(-bounds.min.to_vec2());
    let cur_local = cur_pos - bounds.min.to_vec2();
    let mut entries = Vec::new();
    let mut primary = None;
    for b in blocks {
        if (b.aggregate || !index.is_dir(b.id) || !b.expanded) && b.rect.intersects(local_rect) {
            entries.push(b.id);
            if b.rect.contains(cur_local) {
                primary = Some(b.id);
            }
        }
    }
    let primary = primary.or_else(|| entries.last().copied());
    let changed = begin || entries != last_entries;
    if changed {
        last_entries.clone_from(&entries);
    }
    ctx.data_mut(|d| {
        d.insert_temp(
            key,
            TreemapMarqueeState::Active {
                origin,
                additive,
                last_entries,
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
    use egui::{Event, Modifiers, PointerButton, RawInput, vec2};

    fn run_marquee(
        ctx: &Context,
        t: f64,
        modifiers: Modifiers,
        events: Vec<Event>,
        drag_behavior: DragBehavior,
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
                                viewport,
                                scroll_offset: 0.,
                                row_h: 24.,
                                total_rows: 20,
                                drag_behavior,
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
        behavior: DragBehavior,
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
            behavior,
        );
        *t += 0.02;
        let update = run_marquee(ctx, *t, mods, vec![Event::PointerMoved(mid)], behavior);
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
            behavior,
        );
        (update, end)
    }

    #[test]
    fn default_marquee_mode_selects_range_on_plain_drag_and_skips_on_ctrl_drag() {
        let ctx = Context::default();
        ui_kit::tokens::apply(
            &ctx,
            ui_kit::tokens::Look::default(),
            ui_kit::tokens::Palette::new(false, ui_kit::tokens::Accent::Monochrome),
        );
        assert_eq!(DragBehavior::default(), DragBehavior::MarqueeSelect);
        assert!(!DragBehavior::MarqueeSelect.wants_file_drag(false));
        assert!(DragBehavior::MarqueeSelect.wants_file_drag(true));
        assert!(DragBehavior::DragFiles.wants_file_drag(false));
        assert!(!DragBehavior::DragFiles.wants_file_drag(true));

        let mut t = 0.0;
        let _ = run_marquee(
            &ctx,
            t,
            Modifiers::NONE,
            vec![],
            DragBehavior::MarqueeSelect,
        );

        let (plain, end) =
            drag_sequence(&ctx, &mut t, Modifiers::NONE, DragBehavior::MarqueeSelect);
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

        let (ctrl_drag, _) =
            drag_sequence(&ctx, &mut t, Modifiers::CTRL, DragBehavior::MarqueeSelect);
        assert!(ctrl_drag.is_none());

        let (ctrl_marquee, _) =
            drag_sequence(&ctx, &mut t, Modifiers::CTRL, DragBehavior::DragFiles);
        assert!(matches!(
            ctrl_marquee,
            Some(ListMarqueeEvent::Update {
                range: Some((1, 4)),
                begin: true,
                ..
            })
        ));
    }
}
