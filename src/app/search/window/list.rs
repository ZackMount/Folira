use super::{
    Change, Confirm, Draft, Edit, FilterId, FilterStatus, Focus, Icon, Library, Model, Page,
    SearchState, Space, Strings, Ui, Window, c, description, filter_name, palette, theme,
};
use super::{RowKey, transitions};
use crate::{panels, unified::Definition};
use egui::{Align, Layout, Sense, vec2};
use ui_kit::theme::TextRole;

pub(super) fn row_height(ctx: &egui::Context) -> f32 {
    let line = ui_kit::text::line_height(ctx, TextRole::Body, true).ceil();
    (line * 2. + Space::MD).max(46.)
}

impl Window {
    pub(super) fn actions(
        &mut self,
        ui: &mut Ui,
        library: &Library,
        model: &Model,
        s: &Strings,
    ) -> (usize, Option<Change>) {
        let page = self.page;
        let mut change = None;
        let total = match page {
            Page::Filters => {
                ui.horizontal_wrapped(|ui| {
                    let create = add(ui, s.new_filter);
                    if self.control(ui, Focus::Add, &create) {
                        self.start(Draft::Filter(None), String::new(), String::new());
                    }
                    if self.confirm_button(ui, s.filter_reset, s) {
                        change = Some(Change::Edit(Edit::ResetBuiltins));
                    }
                });
                library.filters().len()
            }
            Page::Bookmarks => {
                let create = add(ui, s.save_search);
                if self.control(ui, Focus::Add, &create) {
                    self.bookmark(&model.filter.state, library, s, false);
                }
                library.bookmarks().len()
            }
            Page::History => {
                ui.horizontal_wrapped(|ui| {
                    let (mut enabled, limit) = library.history_settings();
                    let toggle = c::switch(ui, &mut enabled, s.record_searches);
                    if self.control(ui, Focus::Record, &toggle) && !toggle.changed() {
                        enabled = !enabled;
                    }
                    if enabled != library.history_settings().0 {
                        change = Some(Change::Edit(Edit::History { enabled, limit }));
                    }

                    if !library.history().is_empty() && self.confirm_button(ui, s.clear, s) {
                        change = Some(Change::Edit(Edit::ClearHistory));
                    }
                });
                library.history().len()
            }
            Page::Export => unreachable!(),
        };
        (total, change)
    }
    fn confirm_button(&mut self, ui: &mut Ui, label: &str, s: &Strings) -> bool {
        let slot = if self.page == Page::Filters {
            Focus::Reset
        } else {
            Focus::Clear
        };
        let confirming = self.confirm == Some(Confirm::Toolbar);
        c::animated_inline(ui, "confirm-library", confirming, |ui| {
            let cancel = confirming && c::icon_button(ui, Icon::Close, s.cancel, false).clicked();
            let text = if !confirming {
                label
            } else if self.page == Page::History {
                s.library_clear
            } else {
                s.library_reset
            };
            let button = c::button(
                ui,
                text,
                c::ButtonSpec {
                    size: c::Size::Sm,
                    variant: if confirming {
                        c::Variant::Danger
                    } else {
                        c::Variant::Secondary
                    },
                    ..Default::default()
                },
            );
            if cancel {
                self.confirm = None;
                self.focus = slot;
            } else if self.control(ui, slot, &button) {
                if confirming {
                    return true;
                }
                self.confirm = Some(Confirm::Toolbar);
            }
            false
        })
    }
    fn activate(
        &mut self,
        row: &Row<'_>,
        library: &Library,
        model: &Model,
        s: &Strings,
    ) -> Option<Change> {
        let mut state = row.state.unwrap_or(&model.filter.state).clone();
        if let Some(f) = row.filter
            && library.activate(&mut state, f.id).is_err()
        {
            self.error = Some(s.query_syntax_error_title);
            return None;
        }
        if !state.valid_query() && row.state.is_some() {
            self.error = Some(s.query_syntax_error_title);
            return None;
        }
        Some(Change::Apply(state))
    }

    fn empty(&self, ui: &mut Ui, s: &Strings) {
        let (_, icon, _) = self.page.item(s);
        c::empty_state(
            ui,
            icon,
            if self.page == Page::History {
                s.no_history
            } else {
                s.no_bookmarks
            },
            "",
            None,
        );
    }

    pub(super) fn rows(
        &mut self,
        ui: &mut Ui,
        library: &Library,
        model: &Model,
        s: &Strings,
        total: usize,
    ) -> Option<Change> {
        let id = ui.id().with(("library-rows", self.page as usize));
        if total == 0 {
            self.rows_motion = transitions::Transitions::default();
            c::forget_list_selection(ui.ctx(), id);
            self.empty(ui, s);
            return None;
        }
        let target = self.target_row();
        let enter = self.chosen(Focus::Content) && self.confirm.is_none();
        let height = row_height(ui.ctx());
        let (scroll, offset) =
            panels::prepare_list_scroll(ui, id, height, total, target, Some(self.cursor));
        ui.spacing_mut().item_spacing.y = 0.;
        let key_action = self.take_row_key();
        let output = c::show_virtual_rows(scroll, ui, id, height, total, offset, |ui, range| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::same(theme::FOCUS_RING_BLEED as i8))
                .show(ui, |ui| {
                    self.visible_rows(ui, id, library, s, height, range)
                })
                .inner
        });
        let (change, clicked) = output.inner;
        let chosen = clicked.or_else(|| enter.then_some(self.cursor));
        panels::ScrollMetrics {
            offset: output.offset,
            viewport: output.inner_rect.height(),
            rect: output.inner_rect,
        }
        .store(ui.ctx(), id.with("metrics"));
        if let Some(action) = key_action {
            let i = self.cursor;
            return self
                .row_command(&Row::at(library, self.page, i, s), i, action)
                .map(Change::Edit);
        }
        if let Some(i) = chosen {
            let row = Row::at(library, self.page, i, s);
            return self.activate(&row, library, model, s);
        }
        change
    }
    fn visible_rows(
        &mut self,
        ui: &mut Ui,
        id: egui::Id,
        library: &Library,
        s: &Strings,
        height: f32,
        range: std::ops::Range<usize>,
    ) -> (Option<Change>, Option<usize>) {
        let total = self.rows_count(library);
        let mut change = None;
        let mut chosen = None;
        let top = ui.cursor().top();
        let width = ui.available_width();
        let mut frame = self
            .rows_motion
            .begin(ui, id, library, range.clone(), height);
        let selected = self.cursor;
        let active = self.focus == Focus::Content;
        let moving = range.contains(&selected)
            && frame.moving(RowKey::at(library, self.page, selected), selected);
        let mut stroke = c::list_backdrop(
            ui,
            id,
            &c::ListBackdrop {
                left: ui.cursor().left(),
                first_row_top: top,
                first_row_index: range.start,
                width,
                row_h: height,
                visible: range.clone(),
                primary: (!moving).then_some(selected),
                active_focus: active,
            },
        );
        let (area, _) =
            ui.allocate_exact_size(vec2(width, height * range.len() as f32), Sense::hover());
        // Keep the active item and its selection together above crossing rows.
        let order = range
            .clone()
            .filter(|&i| !moving || i != selected)
            .chain(moving.then_some(selected));
        for i in order {
            let rect = egui::Rect::from_min_size(
                area.min + vec2(0., (i - range.start) as f32 * height),
                vec2(width, height),
            );
            let data = Row::at(library, self.page, i, s);
            let key = data.key;
            let (at, opacity) = self.rows_motion.place(ui, &mut frame, key, i, rect);
            let mut line = ui.new_child(egui::UiBuilder::new().max_rect(at).id_salt(key));
            line.multiply_opacity(opacity);
            if moving && selected == i {
                stroke = c::table_row_focused(&line, at, i, false, true, active);
            }
            if (at.top() - rect.top()).abs() > 1. || opacity < 0.8 {
                let alpha = line.opacity();
                line.disable();
                line.set_opacity(alpha);
            }
            let confirming = self.confirm == Some(Confirm::Delete(key));
            let (edit, clicked, cell_width) = c::animated_inline(
                &mut line,
                "row-actions",
                (confirming, &data.title, &data.detail),
                |ui| self.row(ui, &data, i, total, s),
            );
            self.rows_motion.remember(key, data, cell_width);
            if let Some(edit) = edit {
                change = Some(Change::Edit(edit));
            } else if clicked {
                if self.confirm.take().is_some() {
                    self.focus = Focus::Content;
                } else {
                    chosen = Some(i);
                }
            }
        }
        self.rows_motion.finish(ui, frame, library, top, height);
        // The row and its actions share one focus indicator.
        if self.focus == Focus::Content
            && let Some(stroke) = stroke
        {
            stroke.paint(ui.painter());
        }
        (change, chosen)
    }
    fn row(
        &mut self,
        ui: &mut Ui,
        row: &Row<'_>,
        i: usize,
        total: usize,
        s: &Strings,
    ) -> (Option<Edit>, bool, f32) {
        let rect = ui.max_rect();
        let mut line = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("buttons")
                .max_rect(rect.shrink2(vec2(Space::XS, 0.)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        line.spacing_mut().item_spacing.x = 2.;
        let edit = self
            .row_actions(&mut line, row, i, total, s)
            .and_then(|action| self.row_command(row, i, action));
        let cell = line.available_rect_before_wrap();
        let response = line
            .interact(cell, line.id().with("choose"), Sense::CLICK)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        c::table_row_hover(ui, rect, response.hovered() && i != self.cursor);
        paint_text(ui, cell, &row.title, &row.detail);
        let clicked = if let Some(state) = row.state {
            c::tooltip(
                response,
                crate::app::search::saved_details(state, s, true, true),
            )
        } else {
            c::tooltip(response, &row.filter.expect("filter definition").expression)
        }
        .clicked();
        (edit, clicked, cell.width())
    }

    fn row_control(&mut self, ui: &Ui, i: usize, slot: Focus, button: &egui::Response) -> bool {
        if button.clicked() {
            self.cursor = i;
        }
        self.cursor == i && self.control(ui, slot, button)
    }
    fn row_actions(
        &mut self,
        ui: &mut Ui,
        row: &Row<'_>,
        i: usize,
        total: usize,
        s: &Strings,
    ) -> Option<Focus> {
        if self.confirm == Some(Confirm::Delete(row.key)) {
            let cancel = c::icon_button(ui, Icon::Close, s.cancel, false);
            let button = c::button(
                ui,
                s.library_delete,
                c::ButtonSpec {
                    variant: c::Variant::Danger,
                    size: c::Size::Sm,
                    ..Default::default()
                },
            );
            if cancel.clicked() {
                self.confirm = None;
                self.focus = Focus::Content;
            } else if self.row_control(ui, i, Focus::Delete, &button) {
                return Some(Focus::Delete);
            }
            return None;
        }
        let editable = row.filter.is_none_or(|f| f.id != FilterId::All);
        if editable {
            let delete = c::icon_button_danger(ui, Icon::Trash, s.delete_item);
            if self.row_control(ui, i, Focus::Delete, &delete) {
                return Some(Focus::Delete);
            }
        }
        if self.page == Page::History {
            return None;
        }
        let down = c::icon_button_enabled(ui, Icon::ChevronDown, s.move_down, i + 1 < total);
        if i + 1 < total && self.row_control(ui, i, Focus::MoveDown, &down) {
            return Some(Focus::MoveDown);
        }
        let up = c::icon_button_enabled(ui, Icon::ChevronUp, s.move_up, i > 0);
        if i > 0 && self.row_control(ui, i, Focus::MoveUp, &up) {
            return Some(Focus::MoveUp);
        }
        if editable && {
            let edit = c::icon_button(ui, Icon::Edit, s.edit_item, false);
            self.row_control(ui, i, Focus::Edit, &edit)
        } {
            return Some(Focus::Edit);
        }
        None
    }
    fn row_command(&mut self, row: &Row<'_>, i: usize, slot: Focus) -> Option<Edit> {
        self.cursor = i;
        match slot {
            Focus::Delete => {
                if self.confirm == Some(Confirm::Delete(row.key)) {
                    return Some(row.delete(i));
                }
                self.confirm = Some(Confirm::Delete(row.key));
            }
            Focus::MoveDown | Focus::MoveUp => {
                self.cursor = if slot == Focus::MoveDown {
                    i + 1
                } else {
                    i - 1
                };
                return Some(row.move_to(self.cursor));
            }
            Focus::Edit => {
                let draft = row.filter.map_or_else(
                    || Draft::Bookmark {
                        id: row.bookmark,
                        state: Box::new(row.state.expect("bookmark").clone()),
                        quick: false,
                    },
                    |f| Draft::Filter(Some(f.id)),
                );
                self.start(
                    draft,
                    row.title.clone(),
                    row.filter
                        .map_or_else(String::new, |f| f.expression.clone()),
                );
            }
            _ => unreachable!(),
        }
        None
    }
}

pub(super) fn paint_text(ui: &Ui, cell: egui::Rect, title: &str, detail: &str) {
    let p = palette(ui.ctx());
    if detail.is_empty() {
        c::table_cell(ui, cell, title, p.text, false);
    } else {
        let (first, second) = cell
            .shrink2(vec2(0., Space::XS))
            .split_top_bottom_at_y(cell.center().y + 1.);
        c::table_cell(ui, first, title, p.text, false);
        c::cell_role(ui, second, detail, p.subtext, false, TextRole::Caption);
    }
}

fn add(ui: &mut Ui, label: &str) -> egui::Response {
    c::button(
        ui,
        label,
        c::ButtonSpec {
            icon: Some(Icon::Plus),
            size: c::Size::Sm,
            variant: c::Variant::Primary,
            ..Default::default()
        },
    )
}

pub(super) struct Row<'a> {
    pub(super) title: String,
    pub(super) detail: String,
    key: RowKey,
    filter: Option<&'a Definition>,
    state: Option<&'a SearchState>,
    bookmark: Option<u64>,
}
impl<'a> Row<'a> {
    fn at(lib: &'a Library, page: Page, i: usize, s: &Strings) -> Self {
        let mut row = Self {
            key: RowKey::at(lib, page, i),
            title: String::new(),
            detail: String::new(),
            filter: None,
            state: None,
            bookmark: None,
        };
        if page == Page::Filters {
            let f = &lib.filters()[i];
            row.filter = Some(f);
            row.title = filter_name(f, s).into();
            row.detail = if let Some(exts) = f.expression.strip_prefix("ext:")
                && !exts.contains(char::is_whitespace)
            {
                let tokens: Vec<_> = exts.split([';', ',']).collect();
                theme::preview_extension_tokens(&tokens, "")
            } else {
                f.expression.clone()
            };
        } else {
            let state = if page == Page::Bookmarks {
                let b = &lib.bookmarks()[i];
                row.bookmark = Some(b.id);
                row.title.clone_from(&b.name);
                &b.state
            } else {
                let state = &lib.history()[i];
                row.title = if state.text.is_empty() {
                    description(state, s)
                } else {
                    state.text.clone()
                };
                state
            };
            row.detail =
                crate::app::search::saved_details(state, s, false, page == Page::Bookmarks);
            if matches!(
                lib.status(state),
                FilterStatus::Changed | FilterStatus::Deleted
            ) {
                row.detail = format!("{} · {}", s.saved_filter, row.detail);
            }
            row.state = Some(state);
        }
        row
    }
    fn delete(&self, i: usize) -> Edit {
        if let Some(f) = self.filter {
            Edit::DeleteFilter(f.id)
        } else if let Some(id) = self.bookmark {
            Edit::DeleteBookmark(id)
        } else {
            Edit::DeleteHistory(i)
        }
    }
    fn move_to(&self, i: usize) -> Edit {
        if let Some(f) = self.filter {
            Edit::MoveFilter(f.id, i)
        } else {
            Edit::MoveBookmark(self.bookmark.expect("bookmark"), i)
        }
    }
}
