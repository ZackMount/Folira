mod about;
mod appearance;
mod colors;
pub mod exclusions;
mod general;
mod layouts;
mod model;
mod nav;
pub mod permissions;
mod shortcuts;

pub use model::{
    DockSettings, DragBehavior, DragConfig, DragModifier, DragTransferMode, MiddleClickFileAction,
    SearchEnterMode, Settings,
};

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
    theme::{self, ENTER_SCALE, Look, SPEED, palette},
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

fn toggle(ui: &mut Ui, label: &str, value: &mut bool, nav: &mut nav::PrefsNav) {
    c::key_value_row(ui, label, |ui| {
        let _ = nav.switch_slot(ui, value, label);
    });
}

fn access(
    ui: &mut Ui,
    s: &Strings,
    status: &str,
    nav: &mut nav::PrefsNav,
    send: &mut impl FnMut(Command),
) {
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
            Page::Motion => {
                toggle(ui, s.reduce, &mut state.look.reduce_motion, &mut self.nav);
                toggle(
                    ui,
                    s.loop_border,
                    &mut state.look.loop_border,
                    &mut self.nav,
                );
                c::key_value_row(ui, s.speed, |ui| {
                    self.nav
                        .slider_slot(ui, &mut state.look.motion_speed, SPEED, c::Unit::Speed);
                });
                c::key_value_row(ui, s.enter_scale, |ui| {
                    self.nav.slider_slot(
                        ui,
                        &mut state.look.enter_scale,
                        ENTER_SCALE,
                        c::Unit::Percent,
                    );
                });
            }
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
        let has_subpanel = (self.page == Page::Appearance
            && self.appearance_tab == AppearanceTab::Colors
            && self.colors.has_open_picker())
            || (self.page == Page::Layouts && self.layouts.is_renaming());
        let close_win =
            self.nav
                .begin_frame(ui.ctx(), &mut self.page, is_recording, has_subpanel, || {
                    self.colors.close_picker();
                    self.layouts.cancel_rename();
                });
        if close_win {
            self.open = false;
            return edits;
        }
        let room = ui.available_rect_before_wrap();
        let height = room.height().max(240.);
        let nav_w = sidebar_width(ui.ctx(), s, room.width());
        let content_w = (room.width() - nav_w - l.gap).max(200.);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = l.gap;
            self.show_sidebar(ui, s, nav_w, height);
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
                let scroll_rect = scroll_area.shrink(theme::Space::MD);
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
                        let w = scroll_rect.width().max(160.);
                        let start_y = ui.cursor().top();
                        ui.set_width(w);
                        ui.set_max_width(w);
                        self.content(ui, state, info, edits);
                        if page != Page::About {
                            self.page_content_height = (ui.min_rect().max.y - start_y).max(0.);
                        }
                    });
            },
        );
    }

    fn show_sidebar(&mut self, ui: &mut Ui, s: &Strings, nav_w: f32, height: f32) {
        let l = theme::look(ui.ctx());
        let p = palette(ui.ctx());
        let (nav_rect, _) = ui.allocate_exact_size(egui::vec2(nav_w, height), egui::Sense::hover());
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
                .max_rect(nav_rect.shrink(theme::Space::SM))
                .layout(Layout::top_down(Align::Min)),
        );
        nav_ui.set_clip_rect(nav_rect.shrink(1.));
        if c::navigation_list_focused(
            &mut nav_ui,
            "prefs-nav",
            &mut self.page,
            &[
                (Page::General, c::Icon::Settings, s.general),
                (Page::Appearance, c::Icon::Sun, s.appearance),
                (Page::Layouts, c::Icon::Stack, s.layouts),
                (Page::Motion, c::Icon::Pulse, s.motion),
                (Page::Indexing, c::Icon::HardDrive, s.indexing),
                (Page::Shortcuts, c::Icon::Grid, s.shortcuts),
                (Page::About, c::Icon::Info, s.about),
            ],
            self.nav.is_sidebar_focused(),
        ) {
            self.nav.zone = nav::PrefsZone::Sidebar;
            self.nav.on_page_changed(self.page);
        }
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
    (max_nav_label + 58.)
        .max(176.)
        .min((room_width * 0.30).max(140.))
}

#[cfg(test)]
mod tests {
    use super::appearance::{general_appearance_is_default, reset_general_appearance};
    use super::{
        DockSettings, DragModifier, Page, Preferences, PrefsContext, Settings,
        model::GeneralSettings, nav,
    };
    use crate::{
        commands::Panel,
        i18n::{Language, Locale},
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
}
