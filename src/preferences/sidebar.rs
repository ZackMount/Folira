//! Left Preferences sidebar hosting the persistent settings search box, live highlighted search
//! results, and standard category navigation list.

use super::{
    Page, PrefsContext, Settings,
    appearance::AppearanceTab,
    colors::ActiveSlot,
    nav::{PrefsNav, PrefsZone},
    search::{SearchHit, search_preferences},
    spotlight::SettingTarget,
};
use crate::i18n::Strings;
use egui::{Align, Context, CursorIcon, Id, Key, Layout, Modifiers, Rect, Sense, Ui, pos2, vec2};
use std::hash::{DefaultHasher, Hash, Hasher};
use ui_kit::{
    components as c,
    motion::ScalarTrack,
    theme::{self, Radius, Space, TextRole, palette},
};

const SEARCH_INPUT_SALT: &str = "prefs-sidebar-search";

#[derive(Clone, Copy, Debug)]
pub(super) struct JumpAction {
    pub page: Page,
    pub appearance_tab: Option<AppearanceTab>,
    pub open_color_slot: Option<ActiveSlot>,
    pub target: SettingTarget,
}

#[derive(Default)]
pub(super) struct SidebarSearch {
    pub query: String,
    focus_requested: bool,
    cursor: usize,
    scroll_to_cursor: bool,
    cache_hash: u64,
    hits: Vec<SearchHit>,
    input_id: Option<Id>,
}

impl SidebarSearch {
    #[cfg(test)]
    pub(super) fn set_query_for_test(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.cursor = 0;
        self.cache_hash = 0;
    }

    pub(super) fn is_searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// Process `⌘F` and sidebar-search keyboard navigation (`Up`/`Down`/`Enter`/`Esc`).
    /// Returns `(consumed_esc, jump_action)`.
    pub(super) fn handle_keys(
        &mut self,
        ctx: &Context,
        recording: bool,
    ) -> (bool, Option<JumpAction>) {
        if recording {
            return (false, None);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.focus_requested = true;
            ctx.request_repaint();
            return (false, None);
        }
        let search_focused = self
            .input_id
            .is_some_and(|id| ctx.memory(|m| m.has_focus(id)));
        if !search_focused {
            return (false, None);
        }
        let (up, down, enter, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if esc {
            if self.query.is_empty() {
                if let Some(id) = self.input_id {
                    ctx.memory_mut(|m| m.surrender_focus(id));
                }
            } else {
                self.query.clear();
                self.cursor = 0;
                self.hits.clear();
                self.cache_hash = 0;
            }
            ctx.request_repaint();
            return (true, None);
        }
        if (up || down) && !self.hits.is_empty() {
            let len = self.hits.len();
            self.cursor = if up {
                (self.cursor + len - 1) % len
            } else {
                (self.cursor + 1) % len
            };
            self.scroll_to_cursor = true;
            c::set_keyboard_focus_visible(ctx, true);
            ctx.request_repaint();
        }
        if enter && let Some(hit) = self.hits.get(self.cursor) {
            return (false, Some(jump_from(hit)));
        }
        (false, None)
    }

    fn refresh_cache(&mut self, state: &Settings, info: &PrefsContext<'_>) {
        if !self.is_searching() {
            self.hits.clear();
            self.cache_hash = 0;
            self.cursor = 0;
            return;
        }
        let mut h = DefaultHasher::new();
        self.query.hash(&mut h);
        let s = state.locale.strings();
        s.general.hash(&mut h);
        state.tiles.len().hash(&mut h);
        for i in 0..state.tiles.len() {
            crate::commands::workspace_name(&state.tiles, i, s).hash(&mut h);
        }
        state.custom_colors.len().hash(&mut h);
        for preset in &state.custom_colors {
            preset.name.hash(&mut h);
        }
        state.colors.treemap.custom_categories.len().hash(&mut h);
        for cat in &state.colors.treemap.custom_categories {
            cat.name.hash(&mut h);
            cat.extensions.hash(&mut h);
        }
        state.exclusions.text.hash(&mut h);
        state.hotkey.hash(&mut h);
        state.shortcuts.len().hash(&mut h);
        state.general.event_log_max_mb.hash(&mut h);
        info.table.len().hash(&mut h);
        info.status.hash(&mut h);
        let sig = h.finish();
        if sig == self.cache_hash {
            return;
        }
        self.hits = search_preferences(state, info, &self.query);
        self.cache_hash = sig;
        if self.cursor >= self.hits.len() {
            self.cursor = 0;
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        state: &Settings,
        info: &PrefsContext<'_>,
        page: &mut Page,
        nav: &mut PrefsNav,
        size: egui::Vec2,
    ) -> Option<JumpAction> {
        let s = state.locale.strings();
        let l = theme::look(ui.ctx());
        let p = palette(ui.ctx());
        let (nav_rect, _) = ui.allocate_exact_size(size, Sense::hover());
        theme::shadow(ui.painter(), nav_rect);
        ui.painter().rect(
            nav_rect,
            l.rounding,
            p.base,
            (1., p.surface0),
            egui::StrokeKind::Inside,
        );
        let mut nav_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("prefs-nav-tile")
                .max_rect(nav_rect.shrink(Space::SM))
                .layout(Layout::top_down(Align::Min)),
        );
        nav_ui.set_clip_rect(nav_rect.shrink(1.));
        let inner_w = nav_ui.available_width().max(80.);

        // Pinned top search bar inside sidebar.
        let edit = c::text_input(
            &mut nav_ui,
            &mut self.query,
            c::TextInputSpec {
                width: inner_w,
                placeholder: s.prefs_search_placeholder,
                leading_icon: Some(c::Icon::Search),
                clearable: true,
                ..c::TextInputSpec::new(SEARCH_INPUT_SALT)
            },
        );
        self.input_id = Some(edit.id);
        if self.focus_requested {
            edit.request_focus();
            self.focus_requested = false;
        }
        if edit.changed() {
            self.cursor = 0;
        }
        nav_ui.add_space(Space::SM);

        self.refresh_cache(state, info);
        let searching = self.is_searching();
        let list_stage = nav_ui.available_rect_before_wrap();
        let mut jumped = None;

        c::animated_content_fade(
            &mut nav_ui,
            Id::new("prefs-sidebar-mode"),
            u64::from(searching),
            list_stage,
            |ui| {
                if searching {
                    jumped = self.show_results(ui, s);
                } else if c::navigation_list_focused(
                    ui,
                    "prefs-nav",
                    page,
                    &[
                        (Page::General, c::Icon::Settings, s.general),
                        (Page::Appearance, c::Icon::Sun, s.appearance),
                        (Page::Layouts, c::Icon::Stack, s.layouts),
                        (Page::Motion, c::Icon::Pulse, s.motion),
                        (Page::Indexing, c::Icon::HardDrive, s.indexing),
                        (Page::Shortcuts, c::Icon::Grid, s.shortcuts),
                        (Page::About, c::Icon::Info, s.about),
                    ],
                    nav.is_sidebar_focused(),
                ) {
                    nav.zone = PrefsZone::Sidebar;
                    nav.on_page_changed(*page);
                }
            },
        );
        self.scroll_to_cursor = false;
        jumped
    }

    fn show_results(&mut self, ui: &mut Ui, s: &Strings) -> Option<JumpAction> {
        let p = palette(ui.ctx());
        if self.hits.is_empty() {
            ui.add_space(Space::MD);
            ui.vertical_centered(|ui| {
                c::muted(ui, s.prefs_search_empty);
            });
            return None;
        }
        let bleed = theme::FOCUS_RING_BLEED;
        let row_h = (ui_kit::text::line_height(ui.ctx(), TextRole::Body, false).ceil()
            + ui_kit::text::line_height(ui.ctx(), TextRole::Caption, false).ceil()
            + 12.)
            .max(40.);
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .id_salt("prefs-search-results-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(egui::Margin::same(bleed as i8))
                    .show(ui, |ui| {
                        let row_w = ui.available_width().max(80.);
                        ui.spacing_mut().item_spacing.y = 3.;
                        for (idx, hit) in self.hits.iter().enumerate() {
                            if show_result_row(
                                ui,
                                hit,
                                idx == self.cursor,
                                self.scroll_to_cursor,
                                row_w,
                                row_h,
                                &p,
                            ) {
                                self.cursor = idx;
                                clicked = Some(jump_from(hit));
                            }
                        }
                    });
            });
        clicked
    }
}

fn show_result_row(
    ui: &mut Ui,
    hit: &SearchHit,
    selected: bool,
    scroll_to_cursor: bool,
    row_w: f32,
    row_h: f32,
    p: &ui_kit::theme::Palette,
) -> bool {
    let (rect, res) = ui.allocate_exact_size(vec2(row_w, row_h), Sense::click());
    let res = res.on_hover_cursor(CursorIcon::PointingHand);
    let hover = ScalarTrack::hover(ui.ctx(), res.id.with("sr-hover"), res.hovered() || selected);
    if hover > 0.01 {
        let fill = if selected {
            p.surface0.gamma_multiply(0.90)
        } else {
            p.surface0.gamma_multiply(0.55 * hover)
        };
        ui.painter().rect_filled(rect, Radius::CONTROL, fill);
    }
    if selected {
        ui.painter().rect_filled(
            Rect::from_min_size(
                pos2(rect.left() + 2., rect.top() + 7.),
                vec2(2.5, (rect.height() - 14.).max(8.)),
            ),
            1.25,
            p.accent[0],
        );
        if scroll_to_cursor {
            ui.scroll_to_rect(rect.expand(8.), None);
        }
    }
    let icon_r = Rect::from_center_size(pos2(rect.left() + 16., rect.center().y), vec2(14., 14.));
    c::icon(
        ui.painter(),
        icon_r,
        page_icon(hit.entry.page),
        if selected { p.accent[0] } else { p.subtext },
    );
    let text_x = rect.left() + 30.;
    let text_w = (rect.right() - text_x - 6.).max(24.);
    let title_h = (rect.height() * 0.52).floor();
    let title_r = Rect::from_min_size(pos2(text_x, rect.top() + 4.), vec2(text_w, title_h));
    let sub_r = Rect::from_min_max(
        pos2(text_x, title_r.bottom() - 2.),
        pos2(text_x + text_w, rect.bottom() - 3.),
    );
    let clip = ui
        .painter()
        .with_clip_rect(rect.shrink(1.).intersect(ui.painter().clip_rect()));
    c::paint_highlighted_text(
        &clip,
        title_r,
        &hit.entry.title,
        TextRole::Body,
        selected,
        p.text,
        &hit.title_ranges,
    );
    c::paint_highlighted_text(
        &clip,
        sub_r,
        &hit.entry.subtitle,
        TextRole::Caption,
        false,
        p.subtext,
        &hit.subtitle_ranges,
    );
    res.clicked()
}

fn jump_from(hit: &SearchHit) -> JumpAction {
    JumpAction {
        page: hit.entry.page,
        appearance_tab: hit.entry.appearance_tab,
        open_color_slot: hit.entry.open_color_slot,
        target: hit.entry.target,
    }
}

fn page_icon(page: Page) -> c::Icon {
    match page {
        Page::General => c::Icon::Settings,
        Page::Appearance => c::Icon::Sun,
        Page::Layouts => c::Icon::Stack,
        Page::Motion => c::Icon::Pulse,
        Page::Indexing => c::Icon::HardDrive,
        Page::Shortcuts => c::Icon::Grid,
        Page::About => c::Icon::Info,
    }
}
