use super::layout::{PADDING, expression_height, footer_height, window_height};
use super::{Command, Depth, Destination, Edit, Editor, Locations, Scope, Strings, problem, rows};
use crate::{
    app::search::{extension_label, filter_name, scope_name},
    unified::advanced::Target,
};
use egui::{Align, Layout, Ui, vec2};
use ui_kit::{
    components::{self as c, Icon},
    theme::{self, Space, palette},
};

impl Editor {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        s: &Strings,
        locations: &Locations,
        stale: bool,
    ) -> Option<Command> {
        let mut command = self.shortcut(ui.ctx());
        let mut edit = None;
        let blocked = if stale {
            Some(s.adv_stale)
        } else {
            locations.error
        };
        let ready = self
            .preview
            .as_ref()
            .is_ok_and(|preview| preview.state.recordable() || preview.state != self.start)
            && blocked.is_none()
            && self.pending_folder.is_none()
            && !self.ime;
        c::begin_field_menus(ui);
        let frame = ui.available_rect_before_wrap();
        let width = frame.width();
        let animate = !self.snap_layout && (width - self.last_width).abs() < 0.5;
        self.last_width = width;
        let view = c::surface(ui, c::SurfaceKind::Card, PADDING, |ui| {
            ui.set_min_size(ui.available_size());
            ui.spacing_mut().item_spacing.y = Space::MD;
            let bounds = ui.available_rect_before_wrap();
            let fixed = footer_height(ui.ctx());
            let bottom = (bounds.bottom() - fixed).max(bounds.top());
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt("conditions")
                .auto_shrink([false, false])
                .max_height((bottom - bounds.top() - Space::SM).max(1.));
            if self.draft.document.root.count() == 0 {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            let area = scroll.show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(egui::Margin::same(theme::FOCUS_RING_BLEED as i8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.header(ui, s, locations, &mut edit, &mut command, animate);
                        c::setup::divider(ui);
                        if let Some(next) = rows::show(ui, s, self, animate)
                            && edit.is_none()
                        {
                            edit = Some(next);
                        }
                    });
            });
            let mut footer = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("expression-footer")
                    .max_rect(egui::Rect::from_min_max(
                        egui::pos2(bounds.left(), bottom),
                        bounds.max,
                    ))
                    .layout(Layout::top_down(Align::Min)),
            );
            footer.set_clip_rect(
                bounds
                    .expand(theme::FOCUS_RING_BLEED)
                    .intersect(ui.clip_rect()),
            );
            c::setup::divider(&mut footer);
            self.expression(&mut footer, s, blocked, &mut edit, &mut command);
            self.actions(
                &mut footer,
                s,
                ready,
                stale,
                locations.library_busy,
                &mut command,
            );
            window_height(ui.ctx(), area.content_size.y)
        });
        self.natural = view.inner;
        self.snap_layout = false;
        if self.ime {
            if matches!(edit, Some(Edit::Rule(..) | Edit::Source(_))) {
                self.composing = edit;
            }
            return None;
        }
        self.composing = None;
        if let Some(change) = edit {
            self.change(change);
            ui.ctx().request_repaint();
        }
        if matches!(command, Some(Command::Apply)) && (!ready || self.preview.is_err()) {
            // An unsuccessful Return must leave the caret in the offending field.
            if let Err(e) = self.preview
                && !c::is_text_input_focused(ui.ctx())
            {
                self.reveal_issue(e.id);
                ui.ctx().request_repaint();
            }
            return None;
        }
        command
    }

    fn history_buttons(&self, ui: &mut Ui, s: &Strings, edit: &mut Option<Edit>) {
        ui.horizontal(|ui| {
            c::strong(
                ui,
                if self.is_filter() {
                    s.adv_rules
                } else {
                    s.scope_label
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let reset = c::ghost(ui, s.adv_reset);
                c::field_focus(ui, &reset);
                if reset.clicked() {
                    *edit = Some(Edit::Reset);
                }
                for (icon, hint, can, action) in [
                    (Icon::Redo, s.adv_redo, self.can_redo(), Edit::Redo),
                    (Icon::PutBack, s.adv_undo, self.can_undo(), Edit::Undo),
                ] {
                    let btn = c::icon_button_enabled(ui, icon, hint, can);
                    c::field_focus(ui, &btn);
                    if can && btn.clicked() {
                        *edit = Some(action);
                    }
                }
            });
        });
    }

    fn header(
        &self,
        ui: &mut Ui,
        s: &Strings,
        locations: &Locations,
        edit: &mut Option<Edit>,
        command: &mut Option<Command>,
        animate: bool,
    ) {
        self.history_buttons(ui, s, edit);
        if self.is_filter() {
            return;
        }
        let state = &self.draft.state;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = Space::MD;
            let label = if let Scope::Folder(location, _) = &state.scope {
                location.display_path().file_name().map_or_else(
                    || location.display_path().display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                )
            } else {
                scope_name(&state.scope, s, true).replace('\n', " + ")
            };
            let icon = match state.scope {
                Scope::Global => Icon::Globe,
                Scope::Volumes(_) => Icon::HardDrive,
                Scope::Folder(..) => Icon::Folder,
                Scope::Exact(_) => Icon::Target,
            };
            let dirs = if self.draft.target == Target::Linked {
                state.effective_options().directories
            } else {
                state.filter_kind().or(state.options.directories)
            };
            let items = [
                (None, s.all_types),
                (Some(false), s.filter_show_files),
                (Some(true), s.filter_show_folders),
            ];
            let width = (ui.available_width() * 0.31).clamp(126., 195.);
            let button = c::field_button(
                ui,
                ui.available_width() - width - Space::MD,
                Some(icon),
                &label,
            );
            if button.hovered()
                && !button.has_focus()
                && let Scope::Folder(location, _) = &state.scope
            {
                c::tooltip(button.clone(), location.display_path().to_string_lossy());
            }
            if button.clicked()
                || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&button))
            {
                location_menu(ui, s, locations, &state.scope, &button, edit, command);
            }
            if let Some(value) = c::choice(ui, width, dirs, &items) {
                *edit = Some(Edit::Directories(value));
            }
        });
        c::animated_section(
            ui,
            "folder-depth",
            matches!(state.scope, Scope::Folder(..)),
            animate,
            |ui| {
                let mut recursive = matches!(state.scope, Scope::Folder(_, Depth::Recursive));
                let toggle = c::checkbox(ui, &mut recursive, s.recursive);
                c::field_focus(ui, &toggle);
                if toggle.changed()
                    && let Scope::Folder(location, _) = &state.scope
                {
                    let depth = if recursive {
                        Depth::Recursive
                    } else {
                        Depth::Children
                    };
                    *edit = Some(Edit::Scope(Scope::Folder(location.clone(), depth)));
                }
            },
        );
        self.base_pills(ui, s, edit, animate);
    }
    fn base_pills(&self, ui: &mut Ui, s: &Strings, edit: &mut Option<Edit>, animate: bool) {
        let state = &self.draft.state;
        let ext = state
            .extension
            .as_ref()
            .map(|e| extension_label(&e.value, s));
        let keyword = (matches!(self.draft.target, Target::Conditions | Target::Linked)
            && !state.text.is_empty())
        .then_some(state.text.as_str());
        let filter = state
            .filter
            .as_ref()
            .filter(|_| self.draft.target != Target::Linked)
            .map(|f| filter_name(f, s));
        let values = [keyword, filter, ext.as_deref()];
        let mut items = Vec::new();
        if self.has_base() {
            items.push(c::BadgeItem::Caption(s.adv_base));
            items.extend(values.into_iter().flatten().map(c::BadgeItem::Removable));
        }
        c::badge_strip(ui, "base-pills", &items, animate, |ui, i, res, _| {
            c::field_focus(ui, res);
            if res.clicked() {
                *edit = [Edit::ClearText, Edit::ClearFilter, Edit::ClearExtension]
                    .into_iter()
                    .zip(values)
                    .filter_map(|(change, label)| label.map(|_| change))
                    .nth(i - 1);
            }
        });
    }

    fn expression(
        &self,
        ui: &mut Ui,
        s: &Strings,
        blocked: Option<&'static str>,
        edit: &mut Option<Edit>,
        command: &mut Option<Command>,
    ) {
        let p = palette(ui.ctx());
        let valid = self.preview.is_ok() && !self.text.trim().is_empty();
        let hint = self.error.or(blocked).or_else(|| match &self.preview {
            Err(error) => Some(problem(error.problem, s)),
            Ok(entry) if entry.conflict => Some(s.adv_conflict),
            _ => None,
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = c::ButtonSpec::default().height(ui.ctx());
            let msg = hint.unwrap_or(s.query_expression);
            let width = (ui.available_width() - theme::BUTTON - Space::MD).max(10.);
            ui.allocate_ui_with_layout(
                vec2(width, 0.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let previous = self.showing_previous();
                    c::animated_inline(ui, "message", (msg, previous), |ui| {
                        if previous {
                            c::small(ui, s.adv_last_valid);
                            c::muted(ui, "·");
                        }
                        let available = ui.available_width();
                        let message = c::truncate_label(
                            ui,
                            msg,
                            if hint.is_some() && msg != s.adv_missing {
                                p.red
                            } else {
                                p.subtext
                            },
                        );
                        if ui_kit::text::measure_line(ui.ctx(), msg, theme::TextRole::Body, false)
                            .width_pt
                            > available
                        {
                            c::tooltip(message, msg);
                        }
                    });
                },
            );
            let copy = c::copy_button(
                ui,
                "copy",
                self.copied.active(ui.ctx()),
                valid,
                s.adv_copy,
                s.copied,
            );
            c::field_focus(ui, &copy);
            if valid && copy.clicked() {
                *command = Some(Command::Copy);
            }
        });
        let mut text = match &self.composing {
            Some(Edit::Source(preedit)) => preedit.clone(),
            _ => self.text.clone(),
        };
        let change = c::animated_inline(ui, "expression", self.expression_update, |ui| {
            c::text_area(
                ui,
                &mut text,
                c::TextAreaSpec {
                    max_height: expression_height(ui.ctx()),
                    min_rows: 2,
                    ..c::TextAreaSpec::new("advanced-expression")
                },
            )
        });
        if change.changed() {
            *edit = Some(Edit::Source(text));
        }
    }

    fn actions(
        &self,
        ui: &mut Ui,
        s: &Strings,
        ready: bool,
        stale: bool,
        library_busy: bool,
        command: &mut Option<Command>,
    ) {
        ui.horizontal(|ui| {
            let width = ui.available_width();
            if self.dest == Destination::Search {
                let can_save = ready && !library_busy;
                let button = c::button(
                    ui,
                    if width < 510. { "" } else { s.adv_save_as },
                    c::ButtonSpec {
                        enabled: can_save,
                        icon: Some(Icon::BookmarkAdd),
                        variant: c::Variant::Ghost,
                        ..Default::default()
                    },
                );
                let button = if library_busy {
                    c::tooltip(button, s.adv_busy)
                } else if width < 510. {
                    c::tooltip(button, s.adv_save_as)
                } else {
                    button
                };
                c::field_focus(ui, &button);
                let mut options = vec![(Command::Bookmark, s.save_search, None)];
                if !self.text.trim().is_empty() {
                    options.insert(0, (Command::SaveFilter, s.adv_save_filter, None));
                }
                if can_save && let Some(choice) = c::choice_popup(ui, &button, &options, false) {
                    *command = Some(choice);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if stale {
                    s.adv_reload
                } else if self.dest == Destination::Search {
                    s.adv_apply
                } else {
                    s.done
                };
                let button = c::button(
                    ui,
                    label,
                    c::ButtonSpec {
                        variant: c::Variant::Primary,
                        enabled: ready || stale,
                        ..Default::default()
                    },
                );
                c::field_focus(ui, &button);
                #[cfg(test)]
                ui.ctx().data_mut(|d| {
                    d.insert_temp(
                        egui::Id::new("advanced-apply-test"),
                        (button.rect, ui.clip_rect()),
                    );
                });
                if button.clicked() {
                    *command = Some(if stale {
                        Command::Reload
                    } else {
                        Command::Apply
                    });
                }
                let cancel = c::secondary(ui, s.cancel);
                c::field_focus(ui, &cancel);
                if cancel.clicked() {
                    *command = Some(Command::Close);
                }
            });
        });
    }
}

fn location_menu(
    ui: &mut Ui,
    s: &Strings,
    locations: &Locations,
    scope: &Scope,
    button: &egui::Response,
    edit: &mut Option<Edit>,
    command: &mut Option<Command>,
) {
    let folders: Vec<_> = locations
        .folders
        .iter()
        .map(|loc| loc.display_path().display().to_string())
        .collect();
    let mut choices = vec![(0, s.everywhere, Some(*scope == Scope::Global))];
    for (i, (root, name)) in locations.volumes.iter().enumerate() {
        choices.push((
            i + 1,
            name.as_str(),
            Some(matches!(scope,Scope::Volumes(roots)if roots.contains(root))),
        ));
    }
    let start = choices.len();
    for (i, label) in folders.iter().enumerate() {
        choices.push((
            i + start,
            label.as_str(),
            Some(matches!(scope,Scope::Folder(loc,_)if loc==&locations.folders[i])),
        ));
    }
    choices.push((choices.len(), s.choose_search_folder, None));
    let Some(index) = c::choice_popup(ui, button, &choices, false) else {
        return;
    };
    let next = if index == 0 {
        Scope::Global
    } else if index < start {
        let root = &locations.volumes[index - 1].0;
        let mut selected = if let Scope::Volumes(active) = scope {
            active.clone()
        } else {
            vec![]
        };
        if let Some(i) = selected.iter().position(|r| r == root) {
            selected.remove(i);
        } else {
            selected.push(root.clone());
        }
        if selected.is_empty() {
            Scope::Global
        } else {
            Scope::Volumes(selected)
        }
    } else if let Some(loc) = locations.folders.get(index - start) {
        if matches!(scope, Scope::Folder(current,_) if current==loc) {
            return;
        }
        Scope::Folder(loc.clone(), Depth::Recursive)
    } else {
        *command = Some(Command::ChooseFolder);
        return;
    };
    if next != *scope {
        *edit = Some(Edit::Scope(next));
    }
}
