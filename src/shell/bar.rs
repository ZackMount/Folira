use super::{Action, View, WorkspaceOp};
use crate::{
    commands::{Command, Panel, Spec, workspace_name},
    i18n::Strings,
};
use egui::{Align, Layout, Sense, Ui, vec2};
use ui_kit::{
    components::{self as c, Icon, icon_button},
    theme::{self, look, palette},
    tiles::Tiles,
};

struct Bar<'a> {
    s: &'static Strings,
    table: &'a [Spec],
    unread: bool,
    workspace: usize,
}

impl View<'_> {
    pub(super) fn bar(&self, ui: &mut Ui, inset: f32, tiles: &Tiles<Panel>, out: &mut Vec<Action>) {
        Bar {
            s: self.s,
            table: self.table,
            unread: self.unread,
            workspace: self.workspace,
        }
        .show(ui, inset, tiles, out);
    }
}

impl Bar<'_> {
    fn hint(&self, c: Command) -> String {
        self.table
            .iter()
            .find(|x| x.command == c)
            .and_then(|x| x.binding)
            .map_or_else(String::new, crate::commands::Binding::text)
    }

    fn show(&self, ui: &mut Ui, inset: f32, tiles: &Tiles<Panel>, out: &mut Vec<Action>) {
        let p = palette(ui.ctx());
        let l = look(ui.ctx());
        let s = self.s;
        let spacing = ui.spacing().item_spacing.x;
        let right_pad = theme::PAD.max((l.rounding * 0.4).ceil());
        let show_rescan = ui.max_rect().width() >= 360.;
        let right_btns = if show_rescan { 4. } else { 3. };
        let right_reserve = right_btns * theme::BUTTON + (right_btns - 1.) * spacing + right_pad;
        let plus_reserve = theme::BUTTON + spacing;
        let min_drag_gap = 20.;
        let max_pills_w =
            (ui.max_rect().width() - inset - right_reserve - plus_reserve - min_drag_gap).max(48.);

        self.pills(ui, inset, max_pills_w, tiles, out);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(right_pad);
            for (glyph, label, cmd) in [
                (Icon::Settings, s.prefs, Command::Preferences),
                (Icon::Bell, s.notifications, Command::Notifications),
            ] {
                let res = icon_button(
                    ui,
                    glyph,
                    &format!("{label}  {}", self.hint(cmd)),
                    cmd == Command::Notifications && self.unread,
                );
                if res.clicked() {
                    out.push(Action::Run(cmd));
                }
            }
            if c::morph_icon_button(
                ui,
                "theme-toggle-morph",
                p.dark,
                Icon::Moon,
                Icon::Sun,
                &format!("{}  {}", s.theme, self.hint(Command::Theme)),
                false,
            )
            .clicked()
            {
                out.push(Action::Run(Command::Theme));
            }
            if show_rescan
                && ui.available_width() > theme::BUTTON + spacing
                && icon_button(
                    ui,
                    Icon::Refresh,
                    &format!("{}  {}", s.rescan, self.hint(Command::Rescan)),
                    false,
                )
                .clicked()
            {
                out.push(Action::Run(Command::Rescan));
            }
            let drag = ui.allocate_response(ui.available_size(), Sense::click_and_drag());
            if drag.drag_started() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if drag.double_clicked() {
                let max = ui.ctx().input(|i| i.viewport().maximized == Some(true));
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
            }
        });
    }

    fn pills(
        &self,
        ui: &mut Ui,
        inset: f32,
        max_w: f32,
        tiles: &Tiles<Panel>,
        out: &mut Vec<Action>,
    ) {
        let s = self.s;
        let p = palette(ui.ctx());
        ui.add_space(inset);

        let scroll_id = egui::Id::new("workspace-pills-scroll");
        let strip_rect_key = egui::Id::new("workspace-strip-rect");
        let selected_span_key = egui::Id::new("workspace-strip-selected-span");
        let pill_h = c::workspace_pill_height(ui.ctx());
        let max_slot = egui::Rect::from_min_size(
            egui::pos2(
                ui.cursor().left().round(),
                (ui.max_rect().center().y - pill_h * 0.5).round(),
            ),
            vec2(max_w.floor(), pill_h),
        );
        let mut slot = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("workspace-pills-slot")
                .max_rect(max_slot)
                .layout(Layout::left_to_right(Align::Center)),
        );
        // Zero egui's default 3 pt ScrollArea clip_rect_margin so overflowing pills
        // clip at the exact edge-fade boundary without leaking past the mask, while
        // keeping 2 pt of vertical AA headroom inside the top/bottom bar padding.
        slot.style_mut().visuals.clip_rect_margin = 0.0;
        slot.set_clip_rect(max_slot.expand2(vec2(0., 2.)).intersect(ui.clip_rect()));

        let mut scroll = egui::ScrollArea::horizontal()
            .id_salt(scroll_id)
            .max_width(max_slot.width())
            .max_height(pill_h)
            .auto_shrink([true, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        if let Some(target_x) = workspace_strip_offset(
            &slot,
            scroll_id,
            strip_rect_key,
            selected_span_key,
            self.workspace,
            tiles.len(),
        ) {
            scroll = scroll.horizontal_scroll_offset(target_x);
        }
        let output = scroll.show(&mut slot, |ui| self.pill_row(ui, tiles, out));
        let strip_w = output.content_size.x.min(max_slot.width()).max(pill_h);
        let strip_rect = egui::Rect::from_min_size(max_slot.min, vec2(strip_w, max_slot.height()));
        ui.advance_cursor_after_rect(strip_rect);
        ui.ctx().data_mut(|d| {
            d.insert_temp(strip_rect_key, strip_rect);
            if let Some(span) = output.inner {
                d.insert_temp(selected_span_key, span);
            }
        });
        let overflow_left = output.state.offset.x > 1.0;
        let overflow_right =
            output.state.offset.x + strip_rect.width() < output.content_size.x - 1.0;
        if overflow_left || overflow_right {
            c::edge_fade(
                ui.painter(),
                strip_rect.expand2(vec2(0., 2.)),
                overflow_left,
                overflow_right,
                p.base,
            );
        }
        if icon_button(ui, Icon::Plus, s.new_workspace, false).clicked() {
            out.push(Action::Workspace(WorkspaceOp::Add));
        }
    }

    fn pill_row(
        &self,
        ui: &mut Ui,
        tiles: &Tiles<Panel>,
        out: &mut Vec<Action>,
    ) -> Option<(f32, f32)> {
        let s = self.s;
        let can_delete = tiles.len() > 1;
        let content_left = ui.min_rect().left();
        let mut selected_span = None;
        let pill_h = c::workspace_pill_height(ui.ctx());
        ui.set_min_height(pill_h);
        for i in 0..tiles.len() {
            let name = workspace_name(tiles, i, s);
            let selected = self.workspace == i;
            let res = c::workspace_pill(ui, i, &name, selected);
            if selected {
                let name_w = ui_kit::text::measure_line(
                    ui.ctx(),
                    &name,
                    ui_kit::tokens::TextRole::Body,
                    true,
                )
                .width_pt
                .ceil();
                let full_w = pill_h + name_w + 10.;
                let left = res.rect.left() - content_left;
                selected_span = Some((left, left + full_w.max(res.rect.width())));
            }
            let cmd = Command::Workspace(i);
            let hint = self.hint(cmd);
            let tip = if hint.is_empty() {
                name.clone()
            } else {
                format!("{name}  {hint}")
            };
            let res = c::tooltip(res, tip);
            if res.clicked() {
                out.push(Action::Run(cmd));
            }
            if res.middle_clicked() && can_delete {
                out.push(Action::Workspace(WorkspaceOp::Delete(i)));
            }
            ui_kit::layers::context_menu(&res, |ui| {
                self.workspace_menu(ui, i, &name, can_delete, out);
            });
        }
        selected_span
    }

    fn workspace_menu(
        &self,
        ui: &mut Ui,
        i: usize,
        name: &str,
        can_delete: bool,
        out: &mut Vec<Action>,
    ) {
        let s = self.s;
        let draft_id = ui.id().with(("ws-rename-draft", i));
        let mut draft = ui
            .data_mut(|d| d.get_temp::<(String, String)>(draft_id))
            .filter(|(origin, _)| origin == name)
            .map_or_else(|| name.to_owned(), |(_, value)| value);
        let changed = !draft.trim().is_empty() && draft.trim() != name;
        let apply_w = 20.
            + ui_kit::text::measure_line(
                ui.ctx(),
                s.apply,
                ui_kit::tokens::TextRole::Body,
                changed,
            )
            .width_pt
            .ceil();
        let item_w = [s.duplicate_workspace, s.delete_workspace]
            .into_iter()
            .map(|lbl| {
                ui_kit::text::measure_line(ui.ctx(), lbl, ui_kit::tokens::TextRole::Body, false)
                    .width_pt
                    .ceil()
                    + 46.
            })
            .fold(0_f32, f32::max);
        let menu_w = item_w.max(apply_w + 110.).clamp(212., 320.);
        ui.set_width(menu_w);
        ui.set_max_width(menu_w);
        ui.spacing_mut().item_spacing.y = 2.;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            let input_w = (menu_w - apply_w - 6.).max(96.);
            let edit = c::text_input(
                ui,
                &mut draft,
                c::TextInputSpec {
                    width: input_w,
                    placeholder: s.rename_workspace,
                    ..c::TextInputSpec::new(("ws-rename-input", i))
                },
            );
            let enter = edit.lost_focus() && ui.input(|inp| inp.key_pressed(egui::Key::Enter));
            let ok = c::button(
                ui,
                s.apply,
                c::ButtonSpec {
                    enabled: !draft.trim().is_empty(),
                    ..c::ButtonSpec::variant(if changed {
                        c::Variant::Primary
                    } else {
                        c::Variant::Secondary
                    })
                },
            );
            if (ok.clicked() || enter) && !draft.trim().is_empty() {
                out.push(Action::Workspace(WorkspaceOp::Rename(
                    i,
                    draft.trim().to_owned(),
                )));
                ui.data_mut(|d| d.remove::<(String, String)>(draft_id));
                ui.close();
            } else {
                ui.data_mut(|d| d.insert_temp(draft_id, (name.to_owned(), draft)));
            }
        });
        c::menu_divider(ui);
        if c::menu_item(
            ui,
            s.duplicate_workspace,
            c::MenuItemSpec {
                icon: Some(Icon::Copy),
                ..Default::default()
            },
        )
        .clicked()
        {
            out.push(Action::Workspace(WorkspaceOp::Duplicate(i)));
            ui.close();
        }
        if can_delete
            && c::menu_item(
                ui,
                s.delete_workspace,
                c::MenuItemSpec {
                    icon: Some(Icon::Trash),
                    danger: true,
                    ..Default::default()
                },
            )
            .clicked()
        {
            out.push(Action::Workspace(WorkspaceOp::Delete(i)));
            ui.close();
        }
    }
}

fn workspace_strip_offset(
    ui: &Ui,
    scroll_id: egui::Id,
    strip_rect_key: egui::Id,
    selected_span_key: egui::Id,
    workspace: usize,
    count: usize,
) -> Option<f32> {
    let last_ws_key = egui::Id::new("workspace-strip-last-active");
    let last_count_key = egui::Id::new("workspace-strip-last-count");
    let reveal_frames_key = egui::Id::new("workspace-strip-reveal-frames");
    let prev_ws = ui.ctx().data(|d| d.get_temp::<usize>(last_ws_key));
    let prev_count = ui.ctx().data(|d| d.get_temp::<usize>(last_count_key));
    let focus_changed = prev_ws != Some(workspace) || prev_count != Some(count);
    let reveal_frames = if focus_changed {
        2_u8
    } else {
        ui.ctx()
            .data(|d| d.get_temp::<u8>(reveal_frames_key))
            .unwrap_or(0)
    };
    ui.ctx().data_mut(|d| {
        d.insert_temp(last_ws_key, workspace);
        d.insert_temp(last_count_key, count);
        d.insert_temp(reveal_frames_key, reveal_frames.saturating_sub(1));
    });
    let prev_strip = ui.ctx().data(|d| d.get_temp::<egui::Rect>(strip_rect_key));
    if reveal_frames > 0
        && let Some((sel_left, sel_right)) = ui
            .ctx()
            .data(|d| d.get_temp::<(f32, f32)>(selected_span_key))
        && let Some(rect) = prev_strip
    {
        let cur_off = egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id(scroll_id))
            .map_or(0., |st| st.offset.x);
        let pad = 18.;
        let target = if sel_left < cur_off + pad {
            (sel_left - pad).max(0.)
        } else if sel_right > cur_off + rect.width() - pad {
            (sel_right - rect.width() + pad).max(0.)
        } else {
            cur_off
        };
        if (target - cur_off).abs() > 0.5 {
            return Some(target);
        }
    }
    let wheel_shift = prev_strip.and_then(|rect| {
        ui.ctx().input(|i| {
            let hovered = i.pointer.hover_pos().is_some_and(|pos| rect.contains(pos));
            let dy = i.smooth_scroll_delta.y;
            (hovered && dy.abs() > 0.1 && i.smooth_scroll_delta.x.abs() <= 0.1).then_some(-dy)
        })
    });
    if let Some(delta) = wheel_shift
        && let Some(state) =
            egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id(scroll_id))
    {
        return Some((state.offset.x + delta).max(0.));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::{Panel, defaults},
        i18n::Locale,
    };
    use egui::{Context, Pos2, RawInput, Rect, Shape};
    use ui_kit::{
        theme::{self, Accent, Look, Palette},
        tiles::{Node, Tiles},
    };

    fn make_tiles(count: usize) -> Tiles<Panel> {
        let mut tiles = defaults();
        while tiles.len() < count {
            let idx = tiles.len() + 1;
            tiles.add_space(
                format!("Layout {idx}"),
                Some(Node::tile(Panel::Search)),
                Some(Panel::Search),
            );
        }
        tiles
    }

    fn run_bar(
        ctx: &Context,
        tiles: &Tiles<Panel>,
        workspace: usize,
        bar_rect: Rect,
        wheel_dy: Option<f32>,
    ) -> egui::FullOutput {
        let locale = Locale::by_code("zh-CN").expect("zh-CN locale");
        let s = locale.strings();
        let table =
            crate::commands::table(locale, tiles, &std::collections::BTreeMap::new(), false);
        let bar = Bar {
            s,
            table: &table,
            unread: false,
            workspace,
        };
        let mut events = vec![];
        if let Some(dy) = wheel_dy {
            let hover = bar_rect.center();
            events.push(egui::Event::PointerMoved(hover));
            events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., dy),
                modifiers: egui::Modifiers::NONE,
            });
        }
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1040., 260.))),
            time: Some(2.0),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            let mut out = vec![];
            ui_kit::layers::chrome(ctx, egui::Id::new("top"), bar_rect, |ui| {
                let mut strip = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("top")
                        .max_rect(bar_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                strip.set_clip_rect(bar_rect);
                bar.show(&mut strip, 78., tiles, &mut out);
            });
        })
    }

    #[test]
    fn workspace_strip_shrinks_for_four_workspaces_and_centers_vertically() {
        let ctx = Context::default();
        let look = Look {
            accent: Accent::Monochrome,
            ..Look::default()
        };
        theme::apply(&ctx, look, Palette::new(false, look.accent));
        let tiles = make_tiles(4);
        let bar_rect = Rect::from_min_size(egui::pos2(12., 12.), vec2(980., theme::BAR));
        let _ = run_bar(&ctx, &tiles, 0, bar_rect, None);
        let _ = run_bar(&ctx, &tiles, 0, bar_rect, None);

        let strip_rect = ctx
            .data(|d| d.get_temp::<Rect>(egui::Id::new("workspace-strip-rect")))
            .expect("strip rect stored");
        assert!((strip_rect.height() - theme::BUTTON).abs() <= 0.01);
        assert!((strip_rect.center().y - bar_rect.center().y).abs() <= 0.5);
        assert!(strip_rect.top() >= bar_rect.top() + 4.0);
        assert!(strip_rect.bottom() <= bar_rect.bottom() - 4.0);
        assert!(
            strip_rect.width() < 260.0,
            "4 workspaces should shrink to content width, got {}",
            strip_rect.width()
        );
    }

    #[test]
    fn workspace_strip_clips_strictly_with_zero_margin_for_47_workspaces() {
        let ctx = Context::default();
        let look = Look {
            accent: Accent::Monochrome,
            ..Look::default()
        };
        theme::apply(&ctx, look, Palette::new(false, look.accent));
        let tiles = make_tiles(47);
        let bar_rect = Rect::from_min_size(egui::pos2(12., 12.), vec2(980., theme::BAR));
        // Select a middle workspace (32) so auto-reveal scrolls mid-strip, then nudge
        // with wheel scroll so pills straddle BOTH the left and right edge fades.
        let _ = run_bar(&ctx, &tiles, 31, bar_rect, None);
        let _ = run_bar(&ctx, &tiles, 31, bar_rect, None);
        let _ = run_bar(&ctx, &tiles, 31, bar_rect, None);
        let output = run_bar(&ctx, &tiles, 31, bar_rect, Some(-175.));

        let strip_rect = ctx
            .data(|d| d.get_temp::<Rect>(egui::Id::new("workspace-strip-rect")))
            .expect("strip rect stored");
        assert!((strip_rect.center().y - bar_rect.center().y).abs() <= 0.5);

        let mut left_fades = 0usize;
        let mut right_fades = 0usize;
        for clipped in &output.shapes {
            if let Shape::Mesh(mesh) = &clipped.shape {
                let bounds = mesh.calc_bounds();
                let is_height = (bounds.height() - (theme::BUTTON + 4.)).abs() <= 1.0;
                if is_height && bounds.width() <= 21.5 {
                    let on_left = (bounds.left() - strip_rect.left()).abs() <= 1.0;
                    let on_right = (bounds.right() - strip_rect.right()).abs() <= 1.0;
                    if on_left || on_right {
                        if on_left {
                            left_fades += 1;
                        }
                        if on_right {
                            right_fades += 1;
                        }
                        assert!(
                            bounds.top() >= bar_rect.top() + 2.0,
                            "edge fade top {} overlaps top bar border {}",
                            bounds.top(),
                            bar_rect.top()
                        );
                        assert!(
                            bounds.bottom() <= bar_rect.bottom() - 2.0,
                            "edge fade bottom {} overlaps bottom bar border {}",
                            bounds.bottom(),
                            bar_rect.bottom()
                        );
                    }
                }
            }
            if let Shape::Rect(rect_shape) = &clipped.shape {
                let r = rect_shape.rect;
                let is_pill = (r.height() - theme::BUTTON).abs() <= 0.5
                    && r.left() < strip_rect.right() + 5.0
                    && r.right() > strip_rect.left() - 5.0
                    && (r.center().y - strip_rect.center().y).abs() <= 0.5;
                if is_pill && clipped.clip_rect.width() < bar_rect.width() - 50.0 {
                    assert!(
                        clipped.clip_rect.left() >= strip_rect.left() - 0.01
                            && clipped.clip_rect.right() <= strip_rect.right() + 0.01,
                        "pill clip {:?} leaked outside strip {:?}",
                        clipped.clip_rect,
                        strip_rect
                    );
                }
            }
        }
        assert!(
            left_fades >= 1 && right_fades >= 1,
            "expected both left ({left_fades}) and right ({right_fades}) edge fades"
        );
    }
}
