mod about;
mod colors;
pub mod exclusions;
mod general;
mod layouts;
mod nav;
mod shortcuts;

use crate::{
    commands::{self, Command, Panel, Spec},
    i18n::{Language, Strings},
    updater::UpdateStatus,
};
use anyhow::{Result, ensure};
use egui::{Align, Layout, Ui};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use ui_kit::{
    components as c,
    theme::{
        self, BORDER, DIM, ENTER_SCALE, GAP, Look, MARGIN, ROUND, SPEED, TEXT, ThemeMode, palette,
    },
    tiles::Tiles,
    tokens::Radius,
};

const fn default_true() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchEnterMode {
    #[default]
    FocusResults,
    OpenFirst,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MiddleClickFileAction {
    #[default]
    QuickLook,
    Reveal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DragBehavior {
    /// Normal left drag marquee-selects a region; hold Control + drag to drag files.
    #[default]
    MarqueeSelect,
    /// Normal left drag drags files to other apps; hold Control + drag to marquee-select.
    DragFiles,
}

impl DragBehavior {
    #[must_use]
    pub const fn wants_file_drag(self, ctrl_held: bool) -> bool {
        match self {
            Self::MarqueeSelect => ctrl_held,
            Self::DragFiles => !ctrl_held,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DockSettings {
    #[serde(default = "default_true")]
    pub show_in_dock: bool,
    #[serde(default)]
    pub hide_dock_on_close: bool,
}

impl Default for DockSettings {
    fn default() -> Self {
        Self {
            show_in_dock: true,
            hide_dock_on_close: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneralSettings {
    #[serde(flatten)]
    pub dock: DockSettings,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub search_enter: SearchEnterMode,
    #[serde(default)]
    pub middle_click_file: MiddleClickFileAction,
    #[serde(default)]
    pub drag_behavior: DragBehavior,
    #[serde(default)]
    pub auto_select_first_result: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            dock: DockSettings::default(),
            auto_check_updates: true,
            search_enter: SearchEnterMode::FocusResults,
            middle_click_file: MiddleClickFileAction::QuickLook,
            drag_behavior: DragBehavior::MarqueeSelect,
            auto_select_first_result: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_paths: Vec<PathBuf>,
    #[serde(default)]
    pub exclusions: exclusions::ExclusionSettings,
    #[serde(default)]
    pub locale: Language,
    pub look: Look,
    pub hotkey: String,
    pub tiles: Tiles<Panel>,
    #[serde(default = "default_widths")]
    pub widths: [f32; 6],
    #[serde(default)]
    pub fda_guide_shown: bool,
    #[serde(default = "default_true")]
    pub split_path_bar: bool,
    #[serde(default)]
    pub shortcuts: commands::ShortcutMap,
    #[serde(default)]
    pub colors: theme::ColorScheme,
    #[serde(default)]
    pub custom_colors: Vec<theme::SavedColorPreset>,
    #[serde(default)]
    pub active_color_preset: Option<usize>,
    #[serde(default)]
    pub general: GeneralSettings,
}
const LEGACY_COLUMNS: [f32; 6] = [220., 260., 112., 112., 158., 84.];

fn default_widths() -> [f32; 6] {
    theme::COLUMNS
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            excluded_paths: vec![],
            exclusions: exclusions::ExclusionSettings::default(),
            locale: Language::System,
            look: Look::default(),
            hotkey: commands::DEFAULT_HOTKEY.into(),
            tiles: commands::defaults(),
            widths: default_widths(),
            fda_guide_shown: false,
            split_path_bar: true,
            shortcuts: commands::ShortcutMap::new(),
            colors: theme::ColorScheme::default(),
            custom_colors: Vec::new(),
            active_color_preset: None,
            general: GeneralSettings::default(),
        }
    }
}
impl Settings {
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = match fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        let mut state: Self = serde_json::from_slice(&bytes)?;
        ensure!(
            state
                .widths
                .iter()
                .all(|v| (theme::COLUMN_MIN..=theme::COLUMN_MAX).contains(v)),
            "Invalid column widths"
        );
        if state.widths == LEGACY_COLUMNS {
            state.widths = theme::COLUMNS;
        }
        let l = state.look;
        ensure!(state.tiles.valid(), "Invalid workspace tree");
        ensure!(
            GAP.contains(&l.gap)
                && MARGIN.contains(&l.margin)
                && ROUND.contains(&l.rounding)
                && BORDER.contains(&l.border)
                && TEXT.contains(&l.text_size)
                && DIM.contains(&l.dim)
                && SPEED.contains(&l.motion_speed)
                && ENTER_SCALE.contains(&l.enter_scale),
            "Invalid appearance settings"
        );
        state.shortcuts.remove("hide");
        state.shortcuts.remove("quit");
        state.normalize_color_presets();
        Ok(state)
    }
    pub fn load_or_recover(path: &Path) -> (Self, Option<String>) {
        match Self::load(path) {
            Ok(state) => (state, None),
            Err(err) => {
                let backup = path.with_extension("json.bak");
                if path.exists()
                    && let Err(copy_err) = fs::copy(path, &backup)
                {
                    eprintln!("backup preferences failed: {copy_err}");
                }
                (Self::default(), Some(format!("{err:#}")))
            }
        }
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let dir = path.parent().expect("settings path has parent");
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut tmp, self)?;
        tmp.as_file().sync_data()?;
        tmp.persist(path)?;
        Ok(())
    }
}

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

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum AppearanceTab {
    #[default]
    General,
    Colors,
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
    about_content_height: f32,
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
        if self.page != Page::About || self.about_content_height <= 0. {
            return None;
        }
        let chrome = 2. * look.margin
            + theme::BAR
            + look.gap
            + theme::HEADER
            + 4.
            + 2. * theme::Space::MD
            + 2.;
        let needed = (chrome + self.about_content_height).ceil();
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
}

fn toggle(ui: &mut Ui, label: &str, value: &mut bool, nav: &mut nav::PrefsNav) {
    c::key_value_row(ui, label, |ui| {
        let _ = nav.switch_slot(ui, value, label);
    });
}

fn general_appearance_is_default(state: &Settings) -> bool {
    let def = Look::default();
    let l = state.look;
    l.mode == def.mode
        && l.system_font == def.system_font
        && state.split_path_bar
        && (l.text_size - def.text_size).abs() < 1e-4
        && (l.gap - def.gap).abs() < 1e-4
        && (l.margin - def.margin).abs() < 1e-4
        && (l.rounding - def.rounding).abs() < 1e-4
        && (l.border - def.border).abs() < 1e-4
        && (l.dim - def.dim).abs() < 1e-4
}

fn reset_general_appearance(state: &mut Settings) {
    let def = Look::default();
    state.look.mode = def.mode;
    state.look.system_font = def.system_font;
    state.split_path_bar = true;
    state.look.text_size = def.text_size;
    state.look.gap = def.gap;
    state.look.margin = def.margin;
    state.look.rounding = def.rounding;
    state.look.border = def.border;
    state.look.dim = def.dim;
}

fn appearance(ui: &mut Ui, state: &mut Settings, s: &Strings, nav: &mut nav::PrefsNav) {
    c::small(ui, s.appearance_theme);
    let l = &mut state.look;
    c::key_value_row(ui, s.mode, |ui| {
        nav.segmented_slot(
            ui,
            &mut l.mode,
            &[
                (ThemeMode::System, s.system),
                (ThemeMode::Dark, s.dark),
                (ThemeMode::Light, s.light),
            ],
        )
    });
    ui.separator();
    c::small(ui, s.layout_geometry);
    toggle(ui, s.fonts, &mut l.system_font, nav);
    toggle(ui, s.split_path_bar, &mut state.split_path_bar, nav);
    for (label, value, range) in [
        (s.size, &mut l.text_size, TEXT),
        (s.gap, &mut l.gap, GAP),
        (s.margin, &mut l.margin, MARGIN),
        (s.radius, &mut l.rounding, ROUND),
        (s.border, &mut l.border, BORDER),
    ] {
        c::key_value_row(ui, label, |ui| {
            nav.slider_slot(ui, value, range, c::Unit::Points);
        });
    }
    c::key_value_row(ui, s.dim, |ui| {
        nav.slider_slot(ui, &mut l.dim, DIM, c::Unit::Percent);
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
            Page::Appearance => {
                ui.horizontal(|ui| {
                    self.nav.segmented_slot(
                        ui,
                        &mut self.appearance_tab,
                        &[
                            (AppearanceTab::General, s.appearance_general),
                            (AppearanceTab::Colors, s.appearance_colors),
                        ],
                    );
                    if self.appearance_tab == AppearanceTab::General {
                        let modified = !general_appearance_is_default(state);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let reset = c::button(
                                ui,
                                s.reset_appearance,
                                c::ButtonSpec {
                                    icon: Some(c::Icon::Refresh),
                                    size: c::Size::Sm,
                                    enabled: modified,
                                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                                },
                            );
                            if modified && self.nav.click_res(ui, &reset, Radius::CONTROL) {
                                reset_general_appearance(state);
                            }
                        });
                    }
                });
                ui.add_space(theme::Space::MD);
                match self.appearance_tab {
                    AppearanceTab::General => appearance(ui, state, s, &mut self.nav),
                    AppearanceTab::Colors => self.colors.show(ui, state, &mut self.nav, edits),
                }
            }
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
                self.about_content_height = about::show(ui, s, info.update, &mut self.nav, edits);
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
        let p = palette(ui.ctx());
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
        let nav_w = 176_f32.min((room.width() * 0.28).max(132.));
        let content_w = (room.width() - nav_w - l.gap).max(200.);
        let (page_icon, page_title) = match self.page {
            Page::General => (c::Icon::Settings, s.general),
            Page::Appearance => (c::Icon::Sun, s.appearance),
            Page::Layouts => (c::Icon::Stack, s.layouts),
            Page::Motion => (c::Icon::Pulse, s.motion),
            Page::Indexing => (c::Icon::HardDrive, s.indexing),
            Page::Shortcuts => (c::Icon::Grid, s.shortcuts),
            Page::About => (c::Icon::Info, s.about),
        };
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = l.gap;
            self.show_sidebar(ui, s, nav_w, height);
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
            let (head, scroll_area) = inner.split_top_bottom_at_y(inner.top() + theme::HEADER + 4.);
            let mut head_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("prefs-page-header")
                    .max_rect(head.shrink2(egui::vec2(theme::PAD, 0.)))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            c::glyph(&mut head_ui, page_icon, p.accent[0]);
            c::strong(&mut head_ui, page_title);
            ui.painter()
                .line_segment([head.left_bottom(), head.right_bottom()], (1., p.surface0));
            let scroll_rect = scroll_area.shrink(theme::Space::MD);
            let mut content_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("prefs-content", self.page as u8))
                    .max_rect(scroll_rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            content_ui.set_clip_rect(scroll_area);
            egui::ScrollArea::vertical()
                .id_salt(("prefs-scroll", self.page as u8))
                .auto_shrink([false, false])
                .show(&mut content_ui, |ui| {
                    let w = scroll_rect.width().max(160.);
                    ui.set_width(w);
                    ui.set_max_width(w);
                    self.content(ui, state, info, &mut edits);
                });
        });
        self.nav.end_frame();
        edits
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

#[cfg(test)]
mod tests {
    use super::{Language, Panel, Settings};
    use crate::i18n::Locale;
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
    fn dock_policy_truth_table_and_legacy_json_compat() {
        use super::{DockSettings, GeneralSettings};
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
        // Existing preferences.json without `hide_dock_on_close` deserializes cleanly.
        let legacy: GeneralSettings =
            serde_json::from_str(r#"{"show_in_dock":false}"#).expect("legacy general json");
        assert!(!legacy.dock.show_in_dock);
        assert!(!legacy.dock.hide_dock_on_close);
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
        assert!(super::general_appearance_is_default(&state));
        state.locale = Language::Fixed(Locale::by_code("zh-CN").expect("zh-CN"));
        state.look.mode = super::ThemeMode::Dark;
        state.look.accent = super::theme::Accent::Ocean;
        state.look.motion_speed = 2.0;
        state.look.gap = 5.0;
        state.look.margin = 5.0;
        state.look.rounding = 5.0;
        state.look.border = 3.0;
        state.look.text_size = 15.0;
        state.look.dim = 0.25;
        state.look.system_font = false;
        state.split_path_bar = false;
        assert!(!super::general_appearance_is_default(&state));

        super::reset_general_appearance(&mut state);
        assert!(super::general_appearance_is_default(&state));
        assert_eq!(
            state.locale,
            Language::Fixed(Locale::by_code("zh-CN").expect("zh-CN"))
        );
        assert_eq!(state.look.accent, super::theme::Accent::Ocean);
        assert!((state.look.motion_speed - 2.0).abs() < 1e-4);
    }

    #[test]
    fn preferences_window_is_fully_operable_by_keyboard() {
        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look::default();
        ui_kit::tokens::apply(&ctx, look, ui_kit::tokens::Palette::new(true, look.accent));
        let mut prefs = super::Preferences {
            open: true,
            ..Default::default()
        };
        let mut settings = Settings::default();
        let table = crate::commands::table(Locale::EN, &settings.tiles, &settings.shortcuts, false);
        let step =
            |prefs: &mut super::Preferences, settings: &mut Settings, key: Option<egui::Key>| {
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
                            let info = super::PrefsContext {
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
        assert_eq!(prefs.page, super::Page::General);
        for _ in 0..3 {
            step(&mut prefs, &mut settings, Some(egui::Key::ArrowDown));
        }
        assert_eq!(prefs.page, super::Page::Motion);
        step(&mut prefs, &mut settings, None);
        step(&mut prefs, &mut settings, Some(egui::Key::Tab));
        assert_eq!(prefs.nav.zone, super::nav::PrefsZone::Content(0));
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
        assert_eq!(prefs.nav.zone, super::nav::PrefsZone::Sidebar);
        step(&mut prefs, &mut settings, Some(egui::Key::Escape));
        assert!(!prefs.open);
    }
}
