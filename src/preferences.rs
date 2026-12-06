mod about;
mod colors;
mod general;
mod layouts;

use crate::{
    commands::{self, Command, Panel, Spec},
    i18n::{Language, Strings},
    updater::UpdateStatus,
};
use anyhow::{Result, ensure};
use egui::{Align, Layout, Ui};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};
use ui_kit::{
    components::{self as c, switch},
    theme::{self, BORDER, DIM, GAP, Look, MARGIN, ROUND, SPEED, TEXT, ThemeMode, palette},
    tiles::Tiles,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneralSettings {
    #[serde(default = "default_true")]
    pub show_in_dock: bool,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub search_enter: SearchEnterMode,
    #[serde(default)]
    pub middle_click_file: MiddleClickFileAction,
    #[serde(default)]
    pub auto_select_first_result: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            show_in_dock: true,
            auto_check_updates: true,
            search_enter: SearchEnterMode::FocusResults,
            middle_click_file: MiddleClickFileAction::QuickLook,
            auto_select_first_result: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub excluded_paths: Vec<std::path::PathBuf>,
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
                && SPEED.contains(&l.motion_speed),
            "Invalid appearance settings"
        );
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

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Page {
    #[default]
    General,
    Appearance,
    Layouts,
    Motion,
    Indexing,
    Shortcuts,
    About,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordTarget {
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
    CheckUpdates,
    InstallUpdate,
    CancelUpdate,
    LaunchAtLogin(bool),
    OpenUrl(String),
}

fn toggle(ui: &mut Ui, label: &str, value: &mut bool) {
    c::key_value_row(ui, label, |ui| c::tooltip(switch(ui, value, ""), label));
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

fn appearance(ui: &mut Ui, state: &mut Settings, s: &Strings) {
    c::small(ui, s.appearance_theme);
    let l = &mut state.look;
    c::key_value_row(ui, s.mode, |ui| {
        c::segmented(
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
    toggle(ui, s.fonts, &mut l.system_font);
    toggle(ui, s.split_path_bar, &mut state.split_path_bar);
    for (label, value, range) in [
        (s.size, &mut l.text_size, TEXT),
        (s.gap, &mut l.gap, GAP),
        (s.margin, &mut l.margin, MARGIN),
        (s.radius, &mut l.rounding, ROUND),
        (s.border, &mut l.border, BORDER),
    ] {
        c::key_value_row(ui, label, |ui| {
            c::setting_slider(ui, value, range, c::Unit::Points);
        });
    }
    c::key_value_row(ui, s.dim, |ui| {
        c::setting_slider(ui, &mut l.dim, DIM, c::Unit::Percent);
    });
}

pub fn access(ui: &mut Ui, s: &Strings, status: &str, send: &mut impl FnMut(Command)) {
    let p = palette(ui.ctx());
    c::strong(ui, s.access);
    c::colored_label(ui, p.subtext, status);
    ui.add_space(theme::Space::SM);
    c::wrap_label(ui, s.privacy, p.text);
    ui.add_space(theme::Space::SM);
    ui.horizontal_wrapped(|ui| {
        if c::secondary(ui, s.probe).clicked() {
            send(Command::Probe);
        }
        if c::secondary(ui, s.settings).clicked() {
            send(Command::Privacy);
        }
        if c::secondary(ui, s.fda_guide_title).clicked() {
            send(Command::PermissionGuide);
        }
    });
}

pub struct PrefsContext<'a> {
    pub table: &'a [Spec],
    pub status: &'a str,
    pub update: &'a UpdateStatus,
    pub registered: bool,
    pub launch_at_login: bool,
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
            Page::General => general::show(ui, state, info.launch_at_login, edits),
            Page::Appearance => {
                ui.horizontal(|ui| {
                    c::segmented(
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
                            if c::button(
                                ui,
                                s.reset_appearance,
                                c::ButtonSpec {
                                    icon: Some(c::Icon::Refresh),
                                    size: c::Size::Sm,
                                    enabled: modified,
                                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                                },
                            )
                            .clicked()
                            {
                                reset_general_appearance(state);
                            }
                        });
                    }
                });
                ui.add_space(theme::Space::MD);
                match self.appearance_tab {
                    AppearanceTab::General => appearance(ui, state, s),
                    AppearanceTab::Colors => self.colors.show(ui, state, edits),
                }
            }
            Page::Layouts => self.layouts.show(ui, state, edits),
            Page::Motion => {
                toggle(ui, s.reduce, &mut state.look.reduce_motion);
                toggle(ui, s.loop_border, &mut state.look.loop_border);
                c::key_value_row(ui, s.speed, |ui| {
                    c::setting_slider(ui, &mut state.look.motion_speed, SPEED, c::Unit::Speed);
                });
            }
            Page::Indexing => {
                access(ui, s, info.status, &mut |c| {
                    edits.push(Edit::Command(c));
                });
            }
            Page::Shortcuts => {
                self.shortcuts_page(ui, state, info.table, info.registered, edits);
            }
            Page::About => {
                self.about_content_height = about::show(ui, s, info.update, edits);
            }
        }
    }

    fn capture_recorded_key(
        &mut self,
        ctx: &egui::Context,
        state: &Settings,
        table: &[Spec],
        s: &Strings,
        edits: &mut Vec<Edit>,
    ) {
        let Some(target) = self.recording else {
            return;
        };
        let captured = ctx.input_mut(|input| {
            let mut got = None;
            input.events.retain(|ev| {
                if got.is_none()
                    && let egui::Event::Key {
                        key,
                        modifiers,
                        pressed: true,
                        ..
                    } = ev
                {
                    got = Some((*key, *modifiers));
                    return false;
                }
                true
            });
            got
        });
        let Some((key, modifiers)) = captured else {
            return;
        };
        if key == egui::Key::Escape {
            self.stop_recording();
            return;
        }
        let Some(candidate) = commands::Binding::from_event(key, modifiers) else {
            return;
        };
        match target {
            RecordTarget::Global => {
                if !candidate.has_modifier() {
                    self.shortcut_error = Some(s.modifier_required.into());
                    return;
                }
                let encoded = candidate.to_global_hotkey_string();
                self.stop_recording();
                edits.push(Edit::Bind(encoded));
            }
            RecordTarget::Local(cmd) => {
                if !candidate.is_valid_for(cmd.allows_bare_key()) {
                    self.shortcut_error = Some(s.shortcut_need_mod.into());
                    return;
                }
                let conflicts_local = table.iter().any(|spec| {
                    spec.command.conflicts_with(cmd) && spec.binding == Some(candidate)
                });
                let conflicts_global = crate::native::shortcut_hotkey(&state.hotkey)
                    .is_some_and(|hk| candidate.accelerator().matches(hk.mods, hk.key));
                if conflicts_local || conflicts_global {
                    self.shortcut_error = Some(s.conflict.into());
                    return;
                }
                self.stop_recording();
                edits.push(Edit::Shortcut(cmd, Some(candidate)));
            }
        }
    }

    fn global_shortcut_section(
        &mut self,
        ui: &mut Ui,
        state: &Settings,
        registered: bool,
        edits: &mut Vec<Edit>,
    ) {
        let s = state.locale.strings();
        let p = palette(ui.ctx());
        c::strong(ui, s.global);
        c::wrap_caption(ui, s.global_hint, p.subtext);
        ui.add_space(theme::Space::XS);
        let global_rec = self.recording == Some(RecordTarget::Global);
        let global_hint = commands::format_global_hotkey(&state.hotkey);
        ui.horizontal(|ui| {
            ui.set_min_height(30.);
            c::label(ui, s.summon);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = theme::Space::XS;
                if !global_rec
                    && state.hotkey != commands::DEFAULT_HOTKEY
                    && c::icon_button(ui, c::Icon::Refresh, s.shortcut_reset, false).clicked()
                {
                    self.shortcut_error = None;
                    edits.push(Edit::Bind(commands::DEFAULT_HOTKEY.into()));
                }
                let rec = c::shortcut_recorder(
                    ui,
                    "sc-rec-global",
                    &global_hint,
                    global_rec,
                    s.shortcut_record,
                    s.shortcut_unset,
                );
                let rec = if global_rec {
                    rec
                } else {
                    c::tooltip(rec, s.shortcut_click_tip)
                };
                if rec.clicked() {
                    self.shortcut_error = None;
                    self.recording = (!global_rec).then_some(RecordTarget::Global);
                }
            });
        });
        if !registered {
            c::colored_label(ui, p.yellow, s.unavailable);
        }
    }

    fn shortcuts_page(
        &mut self,
        ui: &mut Ui,
        state: &Settings,
        table: &[Spec],
        registered: bool,
        edits: &mut Vec<Edit>,
    ) {
        let s = state.locale.strings();
        let p = palette(ui.ctx());
        self.capture_recorded_key(ui.ctx(), state, table, s, edits);
        self.global_shortcut_section(ui, state, registered, edits);

        ui.separator();
        ui.horizontal(|ui| {
            c::strong(ui, s.shortcuts);
            if !state.shortcuts.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if c::ghost(ui, s.shortcut_reset).clicked() {
                        self.stop_recording();
                        edits.push(Edit::ResetAllShortcuts);
                    }
                });
            }
        });
        if let Some(error) = &self.shortcut_error {
            let (_, dismissed) = c::banner(ui, theme::Tone::Warning, error, None, true);
            if dismissed {
                self.shortcut_error = None;
            }
        }
        ui.add_space(theme::Space::XS);

        // Grouped macOS System Settings style rows: section heading, label flush-left, keycaps flush-right.
        let mut first_group = true;
        for group in commands::Group::SHORTCUT_GROUPS {
            let group_specs: Vec<_> = table
                .iter()
                .filter(|spec| spec.group == group && spec.command.shortcut_id().is_some())
                .collect();
            if group_specs.is_empty() {
                continue;
            }
            if !first_group {
                ui.add_space(theme::Space::SM);
            }
            first_group = false;
            c::small(ui, group.title(s));
            ui.add_space(2.);
            for (idx, spec) in group_specs.iter().enumerate() {
                let is_rec = self.recording == Some(RecordTarget::Local(spec.command));
                let hint = spec.hint(&state.hotkey);
                let row_resp = ui.horizontal(|ui| {
                    ui.set_min_height(32.);
                    c::label(ui, &spec.label);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = theme::Space::XS;
                        if is_rec
                            && spec.binding.is_some()
                            && c::icon_button(ui, c::Icon::Close, s.shortcut_clear, false).clicked()
                        {
                            self.stop_recording();
                            edits.push(Edit::Shortcut(spec.command, None));
                        } else if !is_rec
                            && spec.customized()
                            && c::icon_button(ui, c::Icon::Refresh, s.shortcut_reset, false)
                                .clicked()
                        {
                            self.shortcut_error = None;
                            edits.push(Edit::ResetShortcut(spec.command));
                        }
                        let rec = c::shortcut_recorder(
                            ui,
                            ("sc-rec", spec.command),
                            &hint,
                            is_rec,
                            s.shortcut_record,
                            s.shortcut_unset,
                        );
                        let rec = if is_rec {
                            rec
                        } else {
                            c::tooltip(rec, s.shortcut_click_tip)
                        };
                        if rec.clicked() {
                            self.shortcut_error = None;
                            self.recording = (!is_rec).then_some(RecordTarget::Local(spec.command));
                        }
                    });
                });
                if idx + 1 < group_specs.len() {
                    let r = row_resp.response.rect;
                    ui.painter().line_segment(
                        [r.left_bottom(), r.right_bottom()],
                        (1_f32, p.surface0.gamma_multiply(0.55)),
                    );
                }
            }
        }
    }

    fn handle_window_keys(&mut self, ctx: &egui::Context) {
        if self.is_recording() || egui::Popup::is_any_open(ctx) {
            return;
        }
        let pages = [
            (egui::Key::Num1, Page::General),
            (egui::Key::Num2, Page::Appearance),
            (egui::Key::Num3, Page::Layouts),
            (egui::Key::Num4, Page::Motion),
            (egui::Key::Num5, Page::Indexing),
            (egui::Key::Num6, Page::Shortcuts),
            (egui::Key::Num7, Page::About),
        ];
        let wants_kb = c::is_text_input_focused(ctx);
        let (close_win, picked) = ctx.input_mut(|i| {
            let close = i.consume_key(egui::Modifiers::COMMAND, egui::Key::W)
                || (!wants_kb && i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            let mut page = None;
            for (key, target) in pages {
                if i.consume_key(egui::Modifiers::COMMAND, key) {
                    page = Some(target);
                    break;
                }
            }
            (close, page)
        });
        if let Some(target) = picked {
            self.page = target;
        }
        if close_win {
            self.open = false;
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
        self.handle_window_keys(ui.ctx());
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
            let (nav_rect, _) =
                ui.allocate_exact_size(egui::vec2(nav_w, height), egui::Sense::hover());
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
            c::navigation_list(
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
            );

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
        edits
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
        assert!(state.tiles.valid());
        state.locale = Language::Fixed(Locale::by_code("zh-CN").expect("zh-CN locale"));
        state.look.reduce_motion = true;
        state.split_path_bar = false;
        state.tiles.detach(Panel::Inspector);
        state.save(&path)?;
        assert_eq!(Settings::load(&path)?, state);
        Ok(())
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
}
