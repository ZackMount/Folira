mod about;
mod appearance;
mod colors;
pub mod exclusions;
mod general;
mod layouts;
mod model;
mod motion;
mod nav;
pub mod permissions;
mod search;
mod shortcuts;
mod sidebar;
mod spotlight;

pub use model::{
    DockSettings, DragBehavior, DragConfig, DragModifier, DragTransferMode, MiddleClickFileAction,
    SearchEnterMode, SearchSettings, Settings, TreeNameWidth,
};
#[cfg(test)]
pub use model::{SavedSearchSort, SavedSortColumn, SavedSortOrder};

use crate::{
    commands::{self, Command, Spec},
    i18n::Strings,
    updater::UpdateStatus,
};
use appearance::AppearanceTab;
use egui::{Align, Layout, Ui};
use std::path::{Path, PathBuf};
use ui_kit::{
    components as c,
    theme::{self, Look, palette},
    tokens::Radius,
};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    #[default]
    General,
    Appearance,
    Layouts,
    Motion,
    Indexing,
    Shortcuts,
    About,
}

impl Page {
    pub(super) const ALL: [Self; 7] = [
        Self::General,
        Self::Appearance,
        Self::Layouts,
        Self::Motion,
        Self::Indexing,
        Self::Shortcuts,
        Self::About,
    ];
    pub(super) const SHORTCUTS: [(egui::Key, Self); 7] = [
        (egui::Key::Num1, Self::General),
        (egui::Key::Num2, Self::Appearance),
        (egui::Key::Num3, Self::Layouts),
        (egui::Key::Num4, Self::Motion),
        (egui::Key::Num5, Self::Indexing),
        (egui::Key::Num6, Self::Shortcuts),
        (egui::Key::Num7, Self::About),
    ];
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RecordTarget {
    Global,
    Local(Command),
}

#[derive(Default)]
pub struct Preferences {
    pub open: bool,
    page: Page,
    appearance_tab: AppearanceTab,
    recording: Option<RecordTarget>,
    shortcut_error: Option<String>,
    layouts: layouts::LayoutManager,
    colors: colors::ColorEditor,
    sidebar: sidebar::SidebarSearch,
    nav: nav::PrefsNav,
    page_content_height: f32,
}

impl Preferences {
    pub fn open_about(&mut self) {
        self.page = Page::About;
        self.open = true;
    }
    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }
    pub fn stop_recording(&mut self) {
        self.recording = None;
        self.shortcut_error = None;
    }
    #[must_use]
    pub fn desired_window_height(&self, look: Look) -> Option<f32> {
        if self.page_content_height <= 0. {
            return None;
        }
        let chrome = 2. * look.margin
            + look.bar_height()
            + look.gap
            + look.header_height()
            + 4.
            + 2. * theme::Space::MD
            + 2.;
        let needed = (chrome + self.page_content_height).ceil();
        (needed > 542.).then(|| needed.clamp(540., 680.))
    }
}

pub enum LayoutEdit {
    Add,
    Switch(usize),
    Duplicate(usize),
    Delete(usize),
    Rename(usize, String),
    Move(usize, usize),
    Export(Vec<usize>),
    Import { replace: bool },
}

#[derive(Clone, Copy)]
pub enum ColorAction {
    Export,
    Import,
}

pub enum Edit {
    Command(Command),
    Bind(String),
    Shortcut(Command, Option<commands::Binding>),
    ResetShortcut(Command),
    ResetAllShortcuts,
    Layout(LayoutEdit),
    Color(ColorAction),
    PickExclusionFolder,
    ApplyExclusions,
    CheckUpdates,
    InstallUpdate,
    CancelUpdate,
    LaunchAtLogin(bool),
    OpenUrl(String),
    RevealLog,
}

fn toggle(
    ui: &mut Ui,
    label: &str,
    value: &mut bool,
    nav: &mut nav::PrefsNav,
    target: spotlight::SettingTarget,
) {
    nav.spot_row(ui, target, |ui, nav| {
        c::setting_row(ui, label, |ui| {
            let _ = nav.switch_slot(ui, value, label);
        });
    });
}

fn access(
    ui: &mut Ui,
    s: &Strings,
    status: &str,
    nav: &mut nav::PrefsNav,
    send: &mut impl FnMut(Command),
) {
    nav.spot_row(ui, spotlight::SettingTarget::IndexingAccess, |ui, nav| {
        let p = palette(ui.ctx());
        c::strong(ui, s.access);
        c::colored_label(ui, p.subtext, status);
        ui.add_space(theme::Space::SM);
        c::wrap_label(ui, s.privacy, p.text);
        ui.add_space(theme::Space::SM);
        ui.horizontal_wrapped(|ui| {
            for (label, cmd) in [
                (s.probe, Command::Probe),
                (s.settings, Command::Privacy),
                (s.fda_guide_title, Command::PermissionGuide),
            ] {
                let btn = c::secondary(ui, label);
                if nav.click_res(ui, &btn, Radius::CONTROL) {
                    send(cmd);
                }
            }
        });
    });
}

pub struct PrefsContext<'a> {
    pub table: &'a [Spec],
    pub status: &'a str,
    pub update: &'a UpdateStatus,
    pub registered: bool,
    pub launch_at_login: bool,
    pub home: &'a Path,
    pub active_exclusions: &'a [PathBuf],
}

impl Preferences {
    fn content(
        &mut self,
        ui: &mut Ui,
        state: &mut Settings,
        info: &PrefsContext<'_>,
        edits: &mut Vec<Edit>,
    ) {
        let s = state.locale.strings();
        match self.page {
            Page::General => general::show(ui, state, info.launch_at_login, &mut self.nav, edits),
            Page::Appearance => self.appearance_page(ui, state, edits),
            Page::Layouts => self.layouts.show(ui, state, &mut self.nav, edits),
            Page::Motion => motion::show(ui, state, s, &mut self.nav),
            Page::Indexing => {
                access(ui, s, info.status, &mut self.nav, &mut |c| {
                    edits.push(Edit::Command(c));
                });
                ui.add_space(theme::Space::SM);
                ui.separator();
                ui.add_space(theme::Space::XS);
                exclusions::show(
                    ui,
                    state,
                    info.home,
                    info.active_exclusions,
                    &mut self.nav,
                    edits,
                );
            }
            Page::Shortcuts => {
                self.shortcuts_page(ui, state, info.table, info.registered, edits);
            }
            Page::About => {
                self.page_content_height = about::show(ui, s, info.update, &mut self.nav, edits);
            }
        }
    }

    fn apply_jump(&mut self, ctx: &egui::Context, jump: sidebar::JumpAction) {
        self.page = jump.page;
        if let Some(tab) = jump.appearance_tab {
            self.appearance_tab = tab;
        }
        if let Some(slot) = jump.open_color_slot {
            self.colors.open_slot(slot);
        }
        self.nav.on_page_changed(self.page);
        self.nav.spotlight.trigger(jump.target, ctx);
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        state: &mut Settings,
        info: &PrefsContext<'_>,
    ) -> Vec<Edit> {
        let mut edits = vec![];
        let s = state.locale.strings();
        let l = theme::look(ui.ctx());
        if self.page != Page::Shortcuts {
            self.stop_recording();
        }
        let is_recording = self.is_recording();
        let (search_consumed_esc, key_jump) = self.sidebar.handle_keys(ui.ctx(), is_recording);
        if let Some(jump) = key_jump {
            self.apply_jump(ui.ctx(), jump);
        }
        let has_subpanel = (self.page == Page::Appearance
            && self.appearance_tab == AppearanceTab::Colors
            && self.colors.has_open_picker())
            || (self.page == Page::Layouts && self.layouts.is_renaming());
        let close_win = !search_consumed_esc
            && self
                .nav
                .begin_frame(ui.ctx(), &mut self.page, is_recording, has_subpanel, || {
                    self.colors.close_picker();
                    self.layouts.cancel_rename();
                });
        if close_win {
            self.open = false;
        }
        let room = ui.available_rect_before_wrap();
        let height = room.height().max(240.);
        let nav_w = sidebar_width(ui.ctx(), s, room.width());
        let content_w = (room.width() - nav_w - l.gap).max(200.);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = l.gap;
            if let Some(jump) = self.sidebar.show(
                ui,
                state,
                info,
                &mut self.page,
                &mut self.nav,
                egui::vec2(nav_w, height),
            ) {
                self.apply_jump(ui.ctx(), jump);
            }
            self.show_body(ui, state, info, content_w, height, &mut edits);
        });
        self.nav.end_frame();
        edits
    }

    fn show_body(
        &mut self,
        ui: &mut Ui,
        state: &mut Settings,
        info: &PrefsContext<'_>,
        content_w: f32,
        height: f32,
        edits: &mut Vec<Edit>,
    ) {
        let s = state.locale.strings();
        let l = theme::look(ui.ctx());
        let p = palette(ui.ctx());
        let (page_icon, page_title) = match self.page {
            Page::General => (c::Icon::Settings, s.general),
            Page::Appearance => (c::Icon::Sun, s.appearance),
            Page::Layouts => (c::Icon::Stack, s.layouts),
            Page::Motion => (c::Icon::Pulse, s.motion),
            Page::Indexing => (c::Icon::HardDrive, s.indexing),
            Page::Shortcuts => (c::Icon::Grid, s.shortcuts),
            Page::About => (c::Icon::Info, s.about),
        };
        let (body_rect, _) =
            ui.allocate_exact_size(egui::vec2(content_w, height), egui::Sense::hover());
        theme::shadow(ui.painter(), body_rect);
        ui.painter().rect(
            body_rect,
            l.rounding,
            p.base,
            (1., p.surface0),
            egui::StrokeKind::Inside,
        );
        let inner = body_rect.shrink(1.);
        let (head, scroll_area) = inner.split_top_bottom_at_y(inner.top() + l.header_height() + 4.);
        let head_inner = head.shrink2(egui::vec2(theme::PAD, 0.));
        c::animated_page_switch(
            ui,
            egui::Id::new("prefs-header-stage"),
            self.page as usize,
            c::PageAxis::Vertical,
            head_inner,
            |ui| {
                ui.allocate_ui_with_layout(
                    head_inner.size(),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        c::glyph(ui, page_icon, p.accent[0]);
                        c::strong(ui, page_title);
                    },
                );
            },
        );
        ui.painter()
            .line_segment([head.left_bottom(), head.right_bottom()], (1., p.surface0));
        let page = self.page;
        c::animated_page_switch(
            ui,
            egui::Id::new("prefs-body-stage"),
            page as usize,
            c::PageAxis::Vertical,
            scroll_area,
            |ui| {
                // `ScrollArea::vertical` only applies `clip_rect_margin` on Y (0 pt on X), so split
                // `Space::MD` across the outer inset and an inner `FOCUS_RING_BLEED` frame. On the
                // right edge, hug the panel edge for the floating scrollbar and reserve an 18 pt
                // inner gutter (8.5 pt bar + 2 pt outer + 3.5 pt gap + 4 pt focus-ring bleed) so
                // right-aligned switches and buttons never overlap the scrollbar.
                let bleed = theme::FOCUS_RING_BLEED;
                let outer_inset = theme::Space::MD - bleed;
                let right_gutter = 18.0_f32;
                let scroll_rect = egui::Rect::from_min_max(
                    egui::pos2(
                        scroll_area.left() + outer_inset,
                        scroll_area.top() + outer_inset,
                    ),
                    egui::pos2(
                        scroll_area.right() - 2.0,
                        scroll_area.bottom() - outer_inset,
                    ),
                );
                let mut content_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt(("prefs-content", page as u8))
                        .max_rect(scroll_rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                content_ui.set_clip_rect(scroll_area);
                egui::ScrollArea::vertical()
                    .id_salt(("prefs-scroll", page as u8))
                    .auto_shrink([false, false])
                    .show(&mut content_ui, |ui| {
                        egui::Frame::NONE
                            .inner_margin(egui::Margin {
                                left: bleed as i8,
                                right: right_gutter as i8,
                                top: bleed as i8,
                                bottom: bleed as i8,
                            })
                            .show(ui, |ui| {
                                let w = (scroll_rect.width() - bleed - right_gutter).max(160.);
                                let start_y = ui.cursor().top();
                                ui.set_width(w);
                                ui.set_max_width(w);
                                self.content(ui, state, info, edits);
                                if page != Page::About {
                                    self.page_content_height =
                                        (ui.min_rect().max.y - start_y).max(0.);
                                }
                            });
                    });
            },
        );
    }
}

fn sidebar_width(ctx: &egui::Context, s: &Strings, room_width: f32) -> f32 {
    let max_nav_label = [
        s.general,
        s.appearance,
        s.layouts,
        s.motion,
        s.indexing,
        s.shortcuts,
        s.about,
    ]
    .into_iter()
    .map(|lbl| {
        ui_kit::text::measure_line(ctx, lbl, theme::TextRole::Body, true)
            .width_pt
            .ceil()
    })
    .fold(0_f32, f32::max);
    (max_nav_label + 64.)
        .max(204.)
        .min((room_width * 0.32).max(168.))
}

#[cfg(test)]
mod tests {
    use super::appearance::{general_appearance_is_default, reset_general_appearance};
    use super::{
        AppearanceTab, DockSettings, DragModifier, Page, Preferences, PrefsContext, Settings,
        model::GeneralSettings, nav,
    };
    use crate::{
        commands::Panel,
        i18n::{Language, Locale},
        preferences::TreeNameWidth,
    };
    use ui_kit::theme::{Accent, ThemeMode};

    #[test]
    fn defaults_and_atomic_round_trip() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.json");
        let mut state = Settings::load(&path)?;
        assert_eq!(state.locale, Language::System);
        assert!(state.split_path_bar);
        assert!(state.general.dock.show_in_dock);
        assert!(!state.general.dock.hide_dock_on_close);
        assert!(state.tiles.valid());
        state.locale = Language::Fixed(Locale::by_code("zh-CN").expect("zh-CN locale"));
        state.look.reduce_motion = true;
        state.look.enter_scale = 0.94;
        state.split_path_bar = false;
        state.general.dock.hide_dock_on_close = true;
        state.tiles.detach(Panel::Inspector);
        state.save(&path)?;
        assert_eq!(Settings::load(&path)?, state);
        Ok(())
    }
    #[test]
    fn legacy_bare_tree_name_width_resets_to_auto_and_anchored_round_trips() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.json");
        let state = Settings {
            tree_name_width: Some(TreeNameWidth::new(370., 1050.)),
            ..Settings::default()
        };
        state.save(&path)?;
        assert_eq!(
            Settings::load(&path)?.tree_name_width,
            state.tree_name_width
        );

        // Simulate a legacy v0.1.7/v0.1.8 settings file containing a bare pixel width.
        let mut raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        raw["tree_name_width"] = serde_json::json!(370.0);
        std::fs::write(&path, serde_json::to_vec_pretty(&raw)?)?;
        let migrated = Settings::load(&path)?;
        assert_eq!(migrated.tree_name_width, None);
        assert_eq!(migrated.widths, state.widths);
        Ok(())
    }
    #[test]
    fn dock_policy_truth_table_and_partial_json_defaults() {
        let def = DockSettings::default();
        assert!(ui_kit::macos::dock_visible_for(
            def.show_in_dock,
            def.hide_dock_on_close,
            false,
        ));
        assert!(ui_kit::macos::dock_visible_for(
            def.show_in_dock,
            def.hide_dock_on_close,
            true,
        ));
        assert!(ui_kit::macos::dock_visible_for(true, true, false));
        assert!(!ui_kit::macos::dock_visible_for(true, true, true));
        assert!(!ui_kit::macos::dock_visible_for(false, true, false));
        assert!(!ui_kit::macos::dock_visible_for(false, true, true));
        let partial: GeneralSettings =
            serde_json::from_str(r#"{"show_in_dock":false}"#).expect("partial general json");
        assert!(!partial.dock.show_in_dock);
        assert!(!partial.dock.hide_dock_on_close);
        assert_eq!(partial.drag_modifier, DragModifier::Control);
    }
    #[test]
    fn invalid_settings_are_reported_and_preserved() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.json");
        std::fs::write(&path, b"{broken")?;
        assert!(Settings::load(&path).is_err());
        assert_eq!(std::fs::read(&path)?, b"{broken");
        Ok(())
    }
    #[test]
    fn reset_general_appearance_restores_defaults_and_preserves_other_settings() {
        let mut state = Settings::default();
        assert!(general_appearance_is_default(&state));
        state.locale = Language::Fixed(Locale::by_code("zh-CN").expect("zh-CN"));
        state.look.mode = ThemeMode::Dark;
        state.look.accent = Accent::Ocean;
        state.look.motion_speed = 2.0;
        state.look.gap = 5.0;
        state.look.margin = 5.0;
        state.look.rounding = 5.0;
        state.look.border = 3.0;
        state.look.text_size = 15.0;
        state.look.dim = 0.25;
        state.look.system_font = false;
        state.split_path_bar = false;
        assert!(!general_appearance_is_default(&state));

        reset_general_appearance(&mut state);
        assert!(general_appearance_is_default(&state));
        assert_eq!(
            state.locale,
            Language::Fixed(Locale::by_code("zh-CN").expect("zh-CN"))
        );
        assert_eq!(state.look.accent, Accent::Ocean);
        assert!((state.look.motion_speed - 2.0).abs() < 1e-4);
    }

    #[test]
    fn preferences_window_is_fully_operable_by_keyboard() {
        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look::default();
        ui_kit::tokens::apply(&ctx, look, ui_kit::tokens::Palette::new(true, look.accent));
        let mut prefs = Preferences {
            open: true,
            ..Default::default()
        };
        let mut settings = Settings::default();
        let table = crate::commands::table(Locale::EN, &settings.tiles, &settings.shortcuts, false);
        let step = |prefs: &mut Preferences, settings: &mut Settings, key: Option<egui::Key>| {
            let events = key
                .map(|k| egui::Event::Key {
                    key: k,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                })
                .into_iter()
                .collect();
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760., 540.),
                    )),
                    events,
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let info = PrefsContext {
                            table: &table,
                            status: "",
                            update: &crate::updater::UpdateStatus::Idle,
                            registered: true,
                            launch_at_login: false,
                            home: std::path::Path::new("/Users/tester"),
                            active_exclusions: &[],
                        };
                        let _ = prefs.show(ui, settings, &info);
                    });
                },
            );
        };
        step(&mut prefs, &mut settings, None);
        assert_eq!(prefs.page, Page::General);
        for _ in 0..3 {
            step(&mut prefs, &mut settings, Some(egui::Key::ArrowDown));
        }
        assert_eq!(prefs.page, Page::Motion);
        step(&mut prefs, &mut settings, None);
        step(&mut prefs, &mut settings, Some(egui::Key::Tab));
        assert_eq!(prefs.nav.zone, nav::PrefsZone::Content(0));
        assert!(!settings.look.reduce_motion);
        step(&mut prefs, &mut settings, Some(egui::Key::Space));
        assert!(settings.look.reduce_motion);
        step(&mut prefs, &mut settings, Some(egui::Key::Tab));
        step(&mut prefs, &mut settings, Some(egui::Key::Tab));
        let before_speed = settings.look.motion_speed;
        step(&mut prefs, &mut settings, Some(egui::Key::ArrowRight));
        assert!(settings.look.motion_speed > before_speed);
        step(&mut prefs, &mut settings, Some(egui::Key::Escape));
        assert!(prefs.open);
        assert_eq!(prefs.nav.zone, nav::PrefsZone::Sidebar);
        step(&mut prefs, &mut settings, Some(egui::Key::Escape));
        assert!(!prefs.open);
    }

    #[test]
    fn preferences_focus_ring_is_unclipped_on_all_four_edges_across_pages() {
        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look {
            reduce_motion: true,
            ..ui_kit::tokens::Look::default()
        };
        ui_kit::tokens::apply(&ctx, look, ui_kit::tokens::Palette::new(false, look.accent));
        ui_kit::components::set_keyboard_focus_visible(&ctx, true);

        let mut settings = Settings {
            look,
            ..Settings::default()
        };
        let table = crate::commands::table(Locale::EN, &settings.tiles, &settings.shortcuts, false);

        let mut run_case = |page: Page, tab: AppearanceTab, slot_idx: usize, case_name: &str| {
            let mut prefs = Preferences {
                open: true,
                page,
                appearance_tab: tab,
                ..Default::default()
            };
            let mut out = egui::FullOutput::default();
            for frame in 0..2 {
                if frame == 1 {
                    prefs.nav.zone = nav::PrefsZone::Content(slot_idx);
                }
                out = ctx.run(
                    egui::RawInput {
                        time: Some(1.0 + f64::from(frame) * 0.5),
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(760., 540.),
                        )),
                        ..egui::RawInput::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let info = PrefsContext {
                                table: &table,
                                status: "",
                                update: &crate::updater::UpdateStatus::Idle,
                                registered: true,
                                launch_at_login: false,
                                home: std::path::Path::new("/Users/tester"),
                                active_exclusions: &[],
                            };
                            let _ = prefs.show(ui, &mut settings, &info);
                        });
                    },
                );
            }
            let rect = prefs
                .nav
                .focused_rect()
                .unwrap_or_else(|| panic!("{case_name}: focused slot {slot_idx} missing"));
            let ring = rect.expand(2.5);
            let mut matched = 0usize;
            for clipped in &out.shapes {
                if let egui::Shape::Rect(shape) = &clipped.shape
                    && (shape.rect.min - ring.min).length() <= 0.1
                    && (shape.rect.max - ring.max).length() <= 0.1
                {
                    matched += 1;
                    assert!(
                        clipped.clip_rect.left() <= ring.left() - 1.0
                            && clipped.clip_rect.top() <= ring.top() - 1.0
                            && clipped.clip_rect.right() >= ring.right() + 1.0
                            && clipped.clip_rect.bottom() >= ring.bottom() + 1.0,
                        "{case_name}: focus ring {ring:?} clipped by {:?}",
                        clipped.clip_rect
                    );
                }
            }
            assert!(
                matched >= 1,
                "{case_name}: expected focus ring {ring:?} in emitted shapes"
            );
        };

        // Top-left segmented bar on Appearance -> Colors (flush top + left of ScrollArea).
        run_case(
            Page::Appearance,
            AppearanceTab::Colors,
            0,
            "appearance-subtab",
        );
        // Top-left "Export..." button inside animated_page_switch (exact screenshot repro).
        run_case(Page::Appearance, AppearanceTab::Colors, 1, "colors-export");
        // Right-edge switch on Motion page (flush right of ScrollArea).
        run_case(Page::Motion, AppearanceTab::General, 0, "motion-switch");
        // Left-edge button on Layouts page (flush top + left of ScrollArea).
        run_case(Page::Layouts, AppearanceTab::General, 0, "layouts-new");
    }

    fn step_prefs_aux_frame(
        ctx: &egui::Context,
        table: &[crate::commands::Spec],
        prefs: &mut Preferences,
        settings: &mut Settings,
        time: f64,
        key: Option<egui::Key>,
    ) -> (egui::FullOutput, Vec<egui::Rect>) {
        let events = key
            .map(|k| egui::Event::Key {
                key: k,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            })
            .into_iter()
            .collect();
        let mut slots = Vec::new();
        let out = ctx.run(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(760., 540.),
                )),
                events,
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let l = ui_kit::theme::look(ctx);
                        let bounds = ui.max_rect().shrink(l.margin);
                        let (_, rest) = bounds.split_top_bottom_at_y(bounds.top() + l.bar_height());
                        let content = egui::Rect::from_min_max(
                            egui::pos2(rest.left(), rest.top() + l.gap),
                            rest.max,
                        );
                        let mut child = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt("aux-body-test")
                                .max_rect(content)
                                .layout(egui::Layout::top_down(egui::Align::Min)),
                        );
                        child.set_clip_rect(content);
                        let info = PrefsContext {
                            table,
                            status: "ok",
                            update: &crate::updater::UpdateStatus::Idle,
                            registered: true,
                            launch_at_login: false,
                            home: std::path::Path::new("/Users/tester"),
                            active_exclusions: &[],
                        };
                        let _ = prefs.show(&mut child, settings, &info);
                        slots = prefs.nav.last_slot_rects();
                    });
            },
        );
        (out, slots)
    }

    fn measure_prefs_right_bounds(
        shapes: &[egui::epaint::ClippedShape],
        head_bottom: f32,
        body_left: f32,
    ) -> (f32, f32) {
        let mut head_min_x = f32::INFINITY;
        let mut body_min_x = f32::INFINITY;
        for cs in shapes {
            let b = cs.shape.visual_bounding_rect().intersect(cs.clip_rect);
            if !b.is_positive() || b.min.x <= body_left + 1.5 {
                continue;
            }
            if b.max.y <= head_bottom - 0.5 {
                head_min_x = head_min_x.min(b.min.x);
            } else if b.min.y >= head_bottom - 0.1 && b.width() < 520.0 {
                body_min_x = body_min_x.min(b.min.x);
            }
        }
        (head_min_x, body_min_x)
    }

    #[test]
    fn preferences_page_switch_has_zero_horizontal_shift_and_paints_closing_frame() {
        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look::default();
        ui_kit::tokens::apply(&ctx, look, ui_kit::tokens::Palette::new(false, look.accent));

        let zh = Locale::by_code("zh-CN").expect("zh-CN");
        let mut settings = Settings {
            locale: Language::Fixed(zh),
            look,
            ..Settings::default()
        };
        let table = crate::commands::table(zh, &settings.tiles, &settings.shortcuts, false);
        let mut prefs = Preferences {
            open: true,
            page: Page::General,
            ..Default::default()
        };
        let head_bottom =
            look.margin + look.bar_height() + look.gap + 1.0 + look.header_height() + 4.0;
        let body_left = look.margin
            + super::sidebar_width(&ctx, zh.strings(), 760. - 2. * look.margin)
            + look.gap;

        let mut time = 1.0_f64;
        let mut prev_body_min = 0.0_f32;
        for (idx, &p) in Page::ALL.iter().enumerate() {
            prefs.page = p;
            let mut frame_head_xs = Vec::new();
            let mut frame_body_xs = Vec::new();
            let mut frame_slots = Vec::new();
            for step in 0..24 {
                time += 0.016;
                let (out, slots) =
                    step_prefs_aux_frame(&ctx, &table, &mut prefs, &mut settings, time, None);
                let (hx, bx) = measure_prefs_right_bounds(&out.shapes, head_bottom, body_left);
                frame_head_xs.push(hx);
                frame_body_xs.push(bx);
                if step == 0 || step == 23 {
                    frame_slots.push(slots);
                }
            }
            let settled_head = *frame_head_xs.last().expect("settled head");
            let settled_body = *frame_body_xs.last().expect("settled body");
            let expected_min_body = if idx == 0 {
                settled_body
            } else {
                prev_body_min.min(settled_body)
            };
            for (step, (&hx, &bx)) in frame_head_xs.iter().zip(&frame_body_xs).enumerate() {
                assert!(
                    (hx - settled_head).abs() <= 1.5,
                    "page {p:?} frame {step}: header shifted ({hx} vs settled {settled_head})"
                );
                assert!(
                    bx >= expected_min_body - 0.5,
                    "page {p:?} frame {step}: right pane shifted left ({bx} < {expected_min_body})"
                );
            }
            assert_eq!(frame_slots[0].len(), frame_slots[1].len());
            for (slot_i, (s0, s_end)) in frame_slots[0].iter().zip(&frame_slots[1]).enumerate() {
                assert!(
                    (s0.min.x - s_end.min.x).abs() <= 0.5 && (s0.max.x - s_end.max.x).abs() <= 0.5,
                    "page {p:?} slot {slot_i}: horizontal jump {s0:?} -> {s_end:?}"
                );
            }
            prev_body_min = settled_body;
        }

        // Closing via Escape must still paint full UI on that frame (zero black flash).
        time += 0.05;
        let (steady_out, _) =
            step_prefs_aux_frame(&ctx, &table, &mut prefs, &mut settings, time, None);
        time += 0.016;
        let (closing_out, _) = step_prefs_aux_frame(
            &ctx,
            &table,
            &mut prefs,
            &mut settings,
            time,
            Some(egui::Key::Escape),
        );
        assert!(!prefs.open);
        assert!(
            closing_out.shapes.len() >= steady_out.shapes.len().saturating_sub(4),
            "closing frame dropped UI shapes ({} vs steady {})",
            closing_out.shapes.len(),
            steady_out.shapes.len()
        );
    }

    #[test]
    fn preferences_search_finds_builtin_pinyin_typos_and_custom_content_and_triggers_spotlight() {
        use super::{colors::ActiveSlot, search::search_preferences, spotlight::SettingTarget};
        use ui_kit::theme::{CustomTreemapCategory, HexColor};

        let zh = Locale::by_code("zh-CN").expect("zh-CN");
        let mut settings = Settings {
            locale: Language::Fixed(zh),
            ..Settings::default()
        };
        settings.tiles.rename_space(0, "剪辑工程");
        settings.edit_active_colors(|c| {
            c.treemap.custom_categories.push(CustomTreemapCategory {
                name: "3D Models".into(),
                color: HexColor(0x06, 0xB6, 0xD4),
                extensions: ".blend .usd".into(),
            });
        });
        settings.custom_colors[0].name = "暖阳自定义".into();
        settings
            .exclusions
            .text
            .push_str("\n~/Projects/my_secret_cache");

        let table = crate::commands::table(zh, &settings.tiles, &settings.shortcuts, false);
        let info = PrefsContext {
            table: &table,
            status: "ok",
            update: &crate::updater::UpdateStatus::Idle,
            registered: true,
            launch_at_login: false,
            home: std::path::Path::new("/Users/tester"),
            active_exclusions: &[],
        };

        // Pinyin, typo-guess, icon style, custom layout, custom color, custom extension, custom exclusion.
        let pinyin_hits = search_preferences(&settings, &info, "mohu");
        assert!(
            pinyin_hits
                .iter()
                .any(|h| h.entry.target == SettingTarget::MotionFadeBlurEnabled
                    && !h.title_ranges.is_empty()),
            "pinyin 'mohu' should match Fade Blur with highlight spans: {pinyin_hits:?}"
        );
        let typo_hits = search_preferences(&settings, &info, "blru");
        assert!(typo_hits.iter().any(|h| h.entry.page == Page::Motion));
        let icon_hits = search_preferences(&settings, &info, "tubiao");
        assert!(
            icon_hits
                .iter()
                .any(|h| h.entry.target == SettingTarget::AppearanceFileIcons)
        );
        let ws_hits = search_preferences(&settings, &info, "jianji");
        assert!(
            ws_hits
                .iter()
                .any(|h| h.entry.target == SettingTarget::LayoutsWorkspace(0))
        );
        let preset_hits = search_preferences(&settings, &info, "暖阳");
        assert!(
            preset_hits
                .iter()
                .any(|h| h.entry.target == SettingTarget::ColorsCustomPreset(0))
        );
        let ext_hits = search_preferences(&settings, &info, ".blend");
        let ext_hit = ext_hits
            .iter()
            .find(|h| h.entry.target == SettingTarget::ColorsCustomTreemapCategory(0))
            .expect("custom treemap extension hit");
        assert_eq!(ext_hit.entry.appearance_tab, Some(AppearanceTab::Colors));
        assert_eq!(
            ext_hit.entry.open_color_slot,
            Some(ActiveSlot::CustomTreemap(0))
        );
        let excl_hits = search_preferences(&settings, &info, "my_secret_cache");
        assert!(
            excl_hits
                .iter()
                .any(|h| h.entry.target == SettingTarget::IndexingExclusionsEditor)
        );

        assert_preferences_spotlight_jump(
            &mut settings,
            &table,
            super::sidebar::JumpAction {
                page: ext_hit.entry.page,
                appearance_tab: ext_hit.entry.appearance_tab,
                open_color_slot: ext_hit.entry.open_color_slot,
                target: ext_hit.entry.target,
            },
        );
    }

    fn assert_preferences_spotlight_jump(
        settings: &mut Settings,
        table: &[crate::commands::Spec],
        jump: super::sidebar::JumpAction,
    ) {
        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look::default();
        ui_kit::tokens::apply(&ctx, look, ui_kit::tokens::Palette::new(false, look.accent));
        let mut prefs = Preferences {
            open: true,
            ..Default::default()
        };
        prefs.sidebar.set_query_for_test("mohu");
        let _ = step_prefs_aux_frame(&ctx, table, &mut prefs, settings, 1.0, None);
        prefs.apply_jump(&ctx, jump);
        let mut t = 1.0_f64;
        let mut spot_out = egui::FullOutput::default();
        for _ in 0..24 {
            t += 0.02;
            spot_out = step_prefs_aux_frame(&ctx, table, &mut prefs, settings, t, None).0;
        }
        assert_eq!(prefs.page, Page::Appearance);
        assert_eq!(prefs.appearance_tab, AppearanceTab::Colors);
        assert_eq!(prefs.nav.spotlight.active_target(), Some(&jump.target));
        let has_yellow_spotlight = spot_out.shapes.iter().any(|cs| {
            let egui::Shape::Rect(r) = &cs.shape else {
                return false;
            };
            let [red, green, blue, alpha] = r.stroke.color.to_srgba_unmultiplied();
            r.stroke.width >= 1.5
                && alpha > 120
                && red > 200
                && green > 140
                && blue < 40
                && cs.clip_rect.intersects(r.rect)
        });
        assert!(
            has_yellow_spotlight,
            "expected visible luminous yellow spotlight rect in output"
        );
        let _ = step_prefs_aux_frame(&ctx, table, &mut prefs, settings, 4.5, None);
        assert_eq!(prefs.nav.spotlight.active_target(), None);
    }
}
