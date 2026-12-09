mod format;
mod list;
mod nav;

pub(crate) use format::hover_card;

use crate::{browser::grouped, i18n::Strings};
use egui::{Align, Id, Key, Layout, Rect, ScrollArea, StrokeKind, Ui, pos2, vec2};
use format::{
    HOVER_PREVIEW_LIMIT, format_report, format_technical_meta, permission_label,
    permission_requirement, permission_tone, reason_description,
};
use fs_index::VolumeId;
use fs_macos::denials::{DenialLedger, DeniedEntry, MissingPermission, SettingsPane};
use list::{handle_list_keys, render_denied_list};
use nav::{DenialsNav, DenialsZone, NavCommand};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
};
use ui_kit::{
    components as c,
    motion::{ScalarTrack, Spring},
    text,
    theme::{self, Look, Radius, Space, TextRole, palette},
};

const SEARCH_INPUT_SALT: &str = "denials-filter-input";
pub(super) const DEFAULT_WINDOW_SIZE: [f32; 2] = [740., 700.];
pub(super) const MIN_WINDOW_SIZE: [f32; 2] = [560., 520.];
const MAX_ADAPTIVE_HEIGHT: f32 = 880.;
const COMFORTABLE_LIST_H: f32 = 224.;
const MIN_LIST_H: f32 = 156.;
const FOOTER_H: f32 = 44.;

#[derive(Default)]
pub(super) struct DenialsWindow {
    pub open: bool,
    pub volume: Option<VolumeId>,
    pub filter: Option<MissingPermission>,
    pub query: String,
    pub selected: Option<PathBuf>,
    nav: DenialsNav,
    scroll_to_row: Option<usize>,
    reset_scroll: bool,
    was_populated: bool,
    stage_epoch: u64,
    last_inner_w: f32,
    header_h: f32,
    detail_natural_h: f32,
    detail_h_frames: u8,
    hold_dir: Option<Key>,
    hold_start: Option<f64>,
    hold_last: f64,
    hold_repeats: u32,
}

impl DenialsWindow {
    pub fn open_for(&mut self, volume: VolumeId) {
        if self.volume != Some(volume) {
            self.volume = Some(volume);
            self.filter = None;
            self.query.clear();
            self.selected = None;
            self.scroll_to_row = None;
            self.reset_scroll = true;
            self.was_populated = false;
            self.detail_natural_h = 0.;
            self.detail_h_frames = 0;
            self.stage_epoch = self.stage_epoch.wrapping_add(1);
            self.nav.reset();
        }
        self.open = true;
    }

    pub fn on_closed(&mut self) {
        self.open = false;
        self.filter = None;
        self.query.clear();
        self.selected = None;
        self.scroll_to_row = None;
        self.reset_scroll = true;
        self.was_populated = false;
        self.detail_natural_h = 0.;
        self.detail_h_frames = 0;
        self.stage_epoch = self.stage_epoch.wrapping_add(1);
        self.nav.reset();
        self.clear_hold();
    }

    /// Adaptive window height passed to `AuxiliarySpec::target_height` so wrapped paths or extra
    /// chip rows expand the window smoothly instead of forcing a vertical scrollbar in the detail card.
    #[must_use]
    pub fn desired_window_height(&self, look: Look) -> Option<f32> {
        if !self.was_populated || self.detail_natural_h <= 0. {
            return None;
        }
        let chrome = 2. * look.margin + look.bar_height() + look.gap + 2. * Space::LG + 2.;
        let detail = self.detail_natural_h.max(224.);
        let needed = (chrome
            + self.header_h
            + COMFORTABLE_LIST_H
            + Space::SM
            + detail
            + Space::SM
            + FOOTER_H)
            .ceil();
        (needed > DEFAULT_WINDOW_SIZE[1] + 2.).then(|| needed.min(MAX_ADAPTIVE_HEIGHT))
    }

    fn clear_hold(&mut self) {
        self.hold_dir = None;
        self.hold_start = None;
        self.hold_repeats = 0;
    }
}

pub(super) enum DenialsAction {
    Close,
    OpenFullDiskSettings,
    OpenFilesAndFoldersSettings,
    RevealPath(PathBuf),
    CopyText(String),
    RescanVolume(VolumeId),
}

fn path_hash(path: &std::path::Path) -> u64 {
    let mut h = DefaultHasher::new();
    path.hash(&mut h);
    h.finish()
}

fn filter_key(filter: Option<MissingPermission>) -> u64 {
    match filter {
        None => 0,
        Some(MissingPermission::FullDiskAccess) => 1,
        Some(MissingPermission::FilesAndFolders) => 2,
        Some(MissingPermission::MediaLibrary) => 3,
        Some(MissingPermission::RemovableVolumes) => 4,
        Some(MissingPermission::OwnerReadPermission) => 5,
        Some(MissingPermission::AdministratorRoot) => 6,
        Some(MissingPermission::SystemProtected) => 7,
        Some(MissingPermission::OtherUserAccess) => 8,
    }
}

fn pane_key(pane: Option<SettingsPane>) -> u64 {
    match pane {
        None => 0,
        Some(SettingsPane::FullDiskAccess) => 1,
        Some(SettingsPane::FilesAndFolders) => 2,
    }
}

/// Render the Denied Events workbench inside a native `auxiliary_window` card matching Preferences.
pub(super) fn window_body(
    ui: &mut Ui,
    volume_id: VolumeId,
    ledger: &DenialLedger,
    win: &mut DenialsWindow,
    s: &Strings,
) -> Option<DenialsAction> {
    let l = theme::look(ui.ctx());
    let p = palette(ui.ctx());
    let rect = ui.available_rect_before_wrap();
    if !rect.is_positive() {
        return None;
    }
    theme::shadow(ui.painter(), rect);
    ui.painter().rect(
        rect,
        l.rounding,
        p.base,
        (1., p.surface0),
        StrokeKind::Inside,
    );
    let inner = rect.shrink(Space::LG);
    if !inner.is_positive() {
        return None;
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("denials-window-inner")
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(rect.shrink(1.));
    child.spacing_mut().item_spacing.y = Space::SM;
    let action = render_content(&mut child, inner, volume_id, ledger, win, s);
    win.nav.end_frame();
    action
}

fn filter_entries<'a>(
    sorted: Vec<&'a DeniedEntry>,
    filter: Option<MissingPermission>,
    query: &str,
    s: &Strings,
) -> Vec<&'a DeniedEntry> {
    let query = query.trim().to_ascii_lowercase();
    sorted
        .into_iter()
        .filter(|e| filter.is_none_or(|f| e.missing == f))
        .filter(|e| {
            query.is_empty()
                || e.path
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains(&query)
                || permission_label(e.missing, s)
                    .to_ascii_lowercase()
                    .contains(&query)
        })
        .collect()
}

fn render_content(
    ui: &mut Ui,
    inner: Rect,
    volume_id: VolumeId,
    ledger: &DenialLedger,
    win: &mut DenialsWindow,
    s: &Strings,
) -> Option<DenialsAction> {
    let query_before = win.query.clone();
    let nav_cmd = win.nav.begin_frame(ui.ctx(), &mut win.query);
    if win.query != query_before {
        win.selected = None;
        win.reset_scroll = true;
    }
    if nav_cmd == Some(NavCommand::Close) {
        return Some(DenialsAction::Close);
    }

    let resizing = (win.last_inner_w - inner.width()).abs() > 0.5 && win.last_inner_w > 0.;
    win.last_inner_w = inner.width();

    let sorted = ledger.sorted_recent();
    let summary = s
        .denied_summary_tpl
        .replace("{paths}", &grouped(ledger.unique_count()))
        .replace("{events}", &grouped(ledger.total_events() as usize));
    c::caption(ui, summary, true);

    render_category_chips(ui, &sorted, win, !resizing, s);
    render_search_bar(ui, ledger, win, s);
    let filtered = filter_entries(sorted, win.filter, &win.query, s);

    let mut selected_idx = win
        .selected
        .as_ref()
        .and_then(|sel| filtered.iter().position(|e| &e.path == sel))
        .or_else(|| (!filtered.is_empty()).then_some(0));

    let populated = !filtered.is_empty();
    if populated {
        win.nav.mark_list_present();
        handle_list_keys(ui, win, &filtered, &mut selected_idx);
    } else {
        win.clear_hold();
    }

    let mut action = dispatch_nav_command(nav_cmd, volume_id, &filtered, selected_idx);

    if populated && !win.was_populated {
        win.stage_epoch = win.stage_epoch.wrapping_add(1);
    }
    win.was_populated = populated;

    let stage_top = ui.cursor().top();
    win.header_h = (stage_top - inner.top()).max(0.);
    let footer_top = (inner.bottom() - FOOTER_H).max(stage_top + 120.);
    let stage_rect = Rect::from_min_max(
        pos2(inner.left(), stage_top),
        pos2(inner.right(), (footer_top - Space::SM).max(stage_top + 80.)),
    );
    let footer_rect = Rect::from_min_max(
        pos2(inner.left(), footer_top),
        pos2(inner.right(), inner.bottom()),
    );

    let stage_meta = StageMeta {
        rect: stage_rect,
        volume_id,
        resizing,
    };
    let stage_action = render_stage(ui, stage_meta, &filtered, &mut selected_idx, win, s);
    action = stage_action.or(action);

    let selected_entry = selected_idx.and_then(|i| filtered.get(i).copied());
    if let Some(entry) = selected_entry {
        win.selected = Some(entry.path.clone());
    }

    let mut footer_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("denials-footer-child")
            .max_rect(footer_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    render_footer(
        &mut footer_ui,
        volume_id,
        ledger,
        &filtered,
        selected_entry,
        &mut win.nav,
        s,
    )
    .or(action)
}

#[derive(Clone, Copy)]
struct StageMeta {
    rect: Rect,
    volume_id: VolumeId,
    resizing: bool,
}

fn render_stage(
    ui: &mut Ui,
    meta: StageMeta,
    filtered: &[&DeniedEntry],
    selected_idx: &mut Option<usize>,
    win: &mut DenialsWindow,
    s: &Strings,
) -> Option<DenialsAction> {
    let populated = !filtered.is_empty();
    let stage_key = (u64::from(meta.volume_id.0) << 1) | u64::from(populated);
    c::animated_content_fade(
        ui,
        Id::new("denials-stage-fade"),
        stage_key,
        meta.rect,
        |ui| {
            let mut stage_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("denials-stage-child")
                    .max_rect(meta.rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            if populated {
                render_populated_stage(
                    &mut stage_ui,
                    meta.rect,
                    filtered,
                    selected_idx,
                    win,
                    meta.resizing,
                    s,
                )
            } else {
                c::empty_state(
                    &mut stage_ui,
                    c::Icon::Shield,
                    s.denied_empty_filter,
                    "",
                    None,
                );
                None
            }
        },
    )
}

fn dispatch_nav_command(
    cmd: Option<NavCommand>,
    volume_id: VolumeId,
    filtered: &[&DeniedEntry],
    selected_idx: Option<usize>,
) -> Option<DenialsAction> {
    let selected = selected_idx.and_then(|i| filtered.get(i).copied());
    match cmd? {
        NavCommand::Close => Some(DenialsAction::Close),
        NavCommand::FocusSearch => None,
        NavCommand::CopySelected => {
            selected.map(|e| DenialsAction::CopyText(e.path.display().to_string()))
        }
        NavCommand::RevealSelected => selected.map(|e| DenialsAction::RevealPath(e.path.clone())),
        NavCommand::RescanVolume => Some(DenialsAction::RescanVolume(volume_id)),
    }
}

fn render_search_bar(ui: &mut Ui, ledger: &DenialLedger, win: &mut DenialsWindow, s: &Strings) {
    let show_search = ledger.unique_count() > HOVER_PREVIEW_LIMIT || !win.query.is_empty();
    if show_search {
        win.nav.mark_search_present();
    }
    let request_focus = win.nav.request_search_focus;
    let search_zone = win.nav.zone == DenialsZone::Search;

    c::animated_reveal(ui, Id::new("denials-search-reveal"), show_search, |ui| {
        let edit = c::text_input(
            ui,
            &mut win.query,
            c::TextInputSpec {
                placeholder: s.denied_search_placeholder,
                leading_icon: Some(c::Icon::Search),
                clearable: true,
                width: ui.available_width(),
                ..c::TextInputSpec::new(SEARCH_INPUT_SALT)
            },
        );
        if request_focus {
            edit.request_focus();
        }
        if edit.has_focus() {
            win.nav.zone = DenialsZone::Search;
        } else if search_zone {
            let frame_rect = c::text_input_frame_rect(ui.ctx(), edit.id).unwrap_or(edit.rect);
            c::paint_focus_ring_if(ui, frame_rect, Radius::CONTROL, true);
        }
        if edit.changed() {
            win.selected = None;
            win.reset_scroll = true;
        }
    });
}

fn render_populated_stage(
    ui: &mut Ui,
    stage_rect: Rect,
    filtered: &[&DeniedEntry],
    selected_idx: &mut Option<usize>,
    win: &mut DenialsWindow,
    resizing: bool,
    s: &Strings,
) -> Option<DenialsAction> {
    let l = theme::look(ui.ctx());
    let wanted_detail = if win.detail_natural_h > 0. {
        win.detail_natural_h.max(224.)
    } else {
        256.
    };
    let max_detail = (stage_rect.height() - MIN_LIST_H - Space::SM).max(160.);
    let target_detail = wanted_detail.min(max_detail);
    // Snap cleanly on the first two frames (seed + first exact measurement), then spring smoothly
    // whenever switching between paths of different wrapped heights.
    let animate_h = !resizing && l.motion.pages.reveals && win.detail_h_frames >= 2;
    let (anim_detail, _) = ScalarTrack::spring_tracked_if(
        ui.ctx(),
        Id::new("denials-detail-h"),
        target_detail,
        target_detail,
        Spring::Layout,
        animate_h,
    );
    let detail_h = anim_detail.clamp(160., max_detail);
    let list_h = (stage_rect.height() - detail_h - Space::SM).max(112.);
    let list_rect = Rect::from_min_size(stage_rect.min, vec2(stage_rect.width(), list_h));
    let detail_rect = Rect::from_min_max(
        pos2(stage_rect.left(), list_rect.bottom() + Space::SM),
        stage_rect.max,
    );

    let list_action = c::animated_content_fade(
        ui,
        Id::new(("denials-list-filter-fade", win.stage_epoch)),
        filter_key(win.filter),
        list_rect,
        |ui| {
            let mut list_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("denials-list-box")
                    .max_rect(list_rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            render_denied_list(&mut list_ui, filtered, selected_idx, win, list_h, s)
        },
    );

    let entry = selected_idx
        .and_then(|i| filtered.get(i).copied())
        .or_else(|| filtered.first().copied())?;
    let mut detail_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("denials-detail-box")
            .max_rect(detail_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    let (detail_action, measured_h) = render_detail_card(
        &mut detail_ui,
        detail_rect,
        entry,
        win.stage_epoch,
        &mut win.nav,
        s,
    );
    if (win.detail_natural_h - measured_h).abs() > 1.0 {
        win.detail_natural_h = measured_h;
        ui.ctx().request_repaint();
    }
    win.detail_h_frames = win.detail_h_frames.saturating_add(1);
    detail_action.or(list_action)
}

fn render_category_chips(
    ui: &mut Ui,
    entries: &[&DeniedEntry],
    win: &mut DenialsWindow,
    animate: bool,
    s: &Strings,
) {
    let counts: Vec<(MissingPermission, usize)> = MissingPermission::ALL
        .into_iter()
        .filter_map(|perm| {
            let n = entries.iter().filter(|e| e.missing == perm).count();
            (n > 0).then_some((perm, n))
        })
        .collect();
    if win
        .filter
        .is_some_and(|active| !counts.iter().any(|(p, _)| *p == active))
    {
        win.filter = None;
        win.selected = None;
        win.reset_scroll = true;
    }
    c::animated_reveal(
        ui,
        Id::new("denials-chips-reveal"),
        !counts.is_empty(),
        |ui| {
            c::animated_flow_height(ui, Id::new("denials-chips-flow"), animate, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(Space::XS, Space::XS);
                    if counts.len() > 1 {
                        let all_label = format!("{} · {}", s.all, grouped(entries.len()));
                        let res = c::filter_chip(ui, &all_label, win.filter.is_none());
                        let kb = win.nav.chip_slot(ui, res.rect, Radius::CONTROL);
                        if res.clicked() || kb {
                            win.filter = None;
                            win.selected = None;
                            win.reset_scroll = true;
                        }
                    }
                    for &(perm, count) in &counts {
                        let label = format!("{} · {}", permission_label(perm, s), grouped(count));
                        let active = win.filter == Some(perm);
                        let res = c::filter_chip(ui, &label, active);
                        let kb = win.nav.chip_slot(ui, res.rect, Radius::CONTROL);
                        if res.clicked() || kb {
                            win.filter = if active { None } else { Some(perm) };
                            win.selected = None;
                            win.reset_scroll = true;
                        }
                    }
                });
            });
        },
    );
}

fn render_detail_card(
    ui: &mut Ui,
    detail_rect: Rect,
    entry: &DeniedEntry,
    stage_epoch: u64,
    nav: &mut DenialsNav,
    s: &Strings,
) -> (Option<DenialsAction>, f32) {
    let p = palette(ui.ctx());
    let bleed = theme::FOCUS_RING_BLEED;
    // Split `Space::MD` across surface padding + inner ScrollArea margin so edge icon buttons keep
    // full `FOCUS_RING_BLEED` clearance on all 4 sides without changing visual margins.
    let pad = (Space::MD - bleed).max(0.);
    let mut action = None;
    let mut measured_card_h = detail_rect.height();
    c::surface(ui, c::SurfaceKind::Inset, pad, |ui| {
        let scroll_w = (detail_rect.width() - pad * 2. - 2.).max(160.);
        let scroll_h = (detail_rect.height() - pad * 2. - 2.).max(110.);
        ui.set_width(scroll_w);
        ui.set_height(scroll_h);
        let stage = Rect::from_min_size(ui.cursor().min, vec2(scroll_w, scroll_h));
        let geom = DetailScrollGeom {
            scroll_w,
            scroll_h,
            bleed,
        };
        let (act, inner_h) = c::animated_content_fade(
            ui,
            Id::new(("denials-detail-fade", stage_epoch)),
            path_hash(&entry.path),
            stage,
            |ui| render_detail_scroll(ui, entry, geom, p, nav, s),
        );
        action = act;
        measured_card_h = (inner_h + pad * 2. + 4.).ceil();
    });
    (action, measured_card_h)
}

#[derive(Clone, Copy)]
struct DetailScrollGeom {
    scroll_w: f32,
    scroll_h: f32,
    bleed: f32,
}

fn render_detail_scroll_body(
    ui: &mut Ui,
    entry: &DeniedEntry,
    content_w: f32,
    p: theme::Palette,
    nav: &mut DenialsNav,
    s: &Strings,
) -> Option<DenialsAction> {
    let mut inner_action = None;
    ui.set_width(content_w);
    ui.spacing_mut().item_spacing.y = Space::SM;

    ui.horizontal(|ui| {
        c::small(ui, s.path);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // Right-to-left places Reveal on the right (slot 1) and Copy on the left (slot 0)
            // so keyboard Tab / ArrowRight moves visually left -> right.
            let reveal = c::icon_button(ui, c::Icon::ExternalLink, s.reveal, false);
            let reveal_kb = nav.detail_slot(ui, 1, reveal.rect, Radius::CONTROL);
            if reveal.clicked() || reveal_kb {
                inner_action = Some(DenialsAction::RevealPath(entry.path.clone()));
            }
            let copy = c::icon_button(ui, c::Icon::Copy, s.copy_event, false);
            let copy_kb = nav.detail_slot(ui, 0, copy.rect, Radius::CONTROL);
            if copy.clicked() || copy_kb {
                inner_action = Some(DenialsAction::CopyText(entry.path.display().to_string()));
            }
        });
    });
    text::wrap_label_role(
        ui,
        entry.path.display().to_string(),
        TextRole::Mono,
        false,
        p.text,
    );

    ui.separator();

    c::small(ui, s.denied_why_label);
    c::wrap_label(ui, reason_description(entry.reason, s), p.text);

    ui.horizontal(|ui| {
        c::small(ui, s.denied_missing_label);
        c::badge(
            ui,
            permission_label(entry.missing, s),
            permission_tone(entry.missing),
        );
    });
    c::wrap_label(ui, permission_requirement(entry.missing, s), p.subtext);

    let meta = format_technical_meta(entry, s);
    c::wrap_caption(
        ui,
        format!("{} · {meta}", s.denied_details_label),
        p.overlay,
    );
    inner_action
}

fn render_detail_scroll(
    ui: &mut Ui,
    entry: &DeniedEntry,
    geom: DetailScrollGeom,
    p: theme::Palette,
    nav: &mut DenialsNav,
    s: &Strings,
) -> (Option<DenialsAction>, f32) {
    let mut inner_action = None;
    let mut inner_h = geom.scroll_h;
    let content_w = (geom.scroll_w - geom.bleed * 2.).max(120.);
    ScrollArea::vertical()
        .id_salt("denials-detail-scroll")
        .max_height(geom.scroll_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let out = egui::Frame::NONE
                .inner_margin(egui::Margin::same(geom.bleed as i8))
                .show(ui, |ui| {
                    inner_action = render_detail_scroll_body(ui, entry, content_w, p, nav, s);
                });
            inner_h = out.response.rect.height();
        });
    (inner_action, inner_h)
}

fn render_footer(
    ui: &mut Ui,
    volume_id: VolumeId,
    ledger: &DenialLedger,
    filtered: &[&DeniedEntry],
    selected: Option<&DeniedEntry>,
    nav: &mut DenialsNav,
    s: &Strings,
) -> Option<DenialsAction> {
    ui.separator();
    let mut action = None;
    let pane = selected
        .and_then(|e| e.missing.settings_pane())
        .or_else(|| {
            ledger
                .entries()
                .iter()
                .find_map(|e| e.missing.settings_pane())
        });

    let row_rect = ui.available_rect_before_wrap();
    let split_x = (row_rect.left() + row_rect.width() * 0.48).clamp(
        row_rect.left() + 140.,
        (row_rect.right() - 200.).max(row_rect.left() + 140.),
    );
    let (left_rect, right_rect) = row_rect.split_left_right_at_x(split_x);

    let left_act = c::animated_content_fade(
        ui,
        Id::new("denials-footer-cta-fade"),
        pane_key(pane),
        left_rect,
        |ui| {
            let target_pane = pane?;
            let (label, icon, act) = match target_pane {
                SettingsPane::FullDiskAccess => (
                    s.denied_open_fda,
                    c::Icon::Shield,
                    DenialsAction::OpenFullDiskSettings,
                ),
                SettingsPane::FilesAndFolders => (
                    s.denied_open_files_folders,
                    c::Icon::Folder,
                    DenialsAction::OpenFilesAndFoldersSettings,
                ),
            };
            let mut left_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("denials-footer-left")
                    .max_rect(left_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            let res = c::button(
                &mut left_ui,
                label,
                c::ButtonSpec {
                    variant: c::Variant::Primary,
                    icon: Some(icon),
                    ..c::ButtonSpec::default()
                },
            );
            let kb = nav.footer_slot(&left_ui, 0, res.rect, Radius::CONTROL);
            (res.clicked() || kb).then_some(act)
        },
    );
    if left_act.is_some() {
        action = left_act;
    }

    let mut right_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("denials-footer-right")
            .max_rect(right_rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    let rescan = c::button(
        &mut right_ui,
        s.denied_rescan_volume,
        c::ButtonSpec {
            variant: c::Variant::Secondary,
            icon: Some(c::Icon::Refresh),
            ..c::ButtonSpec::default()
        },
    );
    let rescan_kb = nav.footer_slot(&right_ui, 2, rescan.rect, Radius::CONTROL);
    if rescan.clicked() || rescan_kb {
        action = Some(DenialsAction::RescanVolume(volume_id));
    }
    let copy_all = c::button(
        &mut right_ui,
        s.denied_copy_all,
        c::ButtonSpec {
            variant: c::Variant::Ghost,
            size: c::Size::Sm,
            icon: Some(c::Icon::Copy),
            enabled: !filtered.is_empty(),
            ..c::ButtonSpec::default()
        },
    );
    let copy_all_kb =
        !filtered.is_empty() && nav.footer_slot(&right_ui, 1, copy_all.rect, Radius::CONTROL);
    if copy_all.clicked() || copy_all_kb {
        action = Some(DenialsAction::CopyText(format_report(filtered, s)));
    }

    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{i18n::Locale, panels::ScrollMetrics};
    use egui::{Event, Modifiers};
    use fs_macos::denials::{DenialReason, DenialSource};
    use list::{SCROLL_ID_SALT, list_row_height};

    fn sample_ledger(extra: usize) -> DenialLedger {
        let mut ledger = DenialLedger::default();
        let samples = [
            (
                "/Users/alex/Library/Safari",
                DenialReason::TccFullDiskAccess,
                MissingPermission::FullDiskAccess,
                DenialSource::Scan,
                Some(1),
                Some(501),
                Some(0o755),
                false,
                4,
                1_700_000_100_000_000,
            ),
            (
                "/private/var/root",
                DenialReason::RootOrDaemonOnly,
                MissingPermission::AdministratorRoot,
                DenialSource::Journal,
                Some(13),
                Some(0),
                Some(0o750),
                false,
                12,
                1_700_000_200_000_000,
            ),
            (
                "/private/var/db/ConfigurationProfiles/Store",
                DenialReason::SystemIntegrityOrDataVault,
                MissingPermission::SystemProtected,
                DenialSource::Repair,
                Some(1),
                Some(0),
                Some(0o700),
                true,
                3,
                1_700_000_300_000_000,
            ),
        ];
        for (path, reason, missing, source, errno, owner_uid, mode, sip, occ, ts) in samples {
            ledger.record_entry(DeniedEntry {
                path: PathBuf::from(path),
                reason,
                missing,
                source,
                errno,
                owner_uid,
                mode,
                sip_restricted: sip,
                occurrences: occ,
                last_seen_us: ts,
            });
        }
        for i in 0..extra {
            ledger.record_entry(DeniedEntry {
                path: PathBuf::from(format!("/private/var/audit/session_{i:04}")),
                reason: DenialReason::RootOrDaemonOnly,
                missing: MissingPermission::AdministratorRoot,
                source: DenialSource::Journal,
                errno: Some(13),
                owner_uid: Some(0),
                mode: Some(0o700),
                sip_restricted: false,
                occurrences: 1,
                last_seen_us: 1_700_000_010_000_000 + i64::try_from(i).unwrap_or(0),
            });
        }
        ledger
    }

    fn key_ev(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn ledger_has_no_512_cap_and_hover_card_ellipsizes_cleanly() {
        let ledger = sample_ledger(650);
        assert_eq!(ledger.unique_count(), 653);
        let s = Locale::by_code("zh-CN").expect("zh-CN").strings();
        let (title, subtitle, rows) = hover_card(&ledger, s);
        assert!(title.contains(s.denied_events), "{title}");
        assert!(
            subtitle
                .as_deref()
                .is_some_and(|sub| sub.contains(s.denied_click_details)),
            "{subtitle:?}"
        );
        assert_eq!(rows.len(), HOVER_PREVIEW_LIMIT + 1);
        assert_eq!(rows.last().expect("ellipsis row").0, "...");
        assert!(rows.last().expect("ellipsis row").1.contains("647"));
    }

    #[test]
    fn window_renders_cleanly_across_all_locales_without_clipping() {
        let ledger = sample_ledger(6);
        let ctx = egui::Context::default();
        let look = theme::Look::default();
        theme::apply(&ctx, look, theme::Palette::new(true, look.accent));

        for locale in Locale::ALL {
            let s = locale.strings();
            let mut win = DenialsWindow::default();
            win.open_for(VolumeId(0));
            ui_kit::text::begin_capture(&ctx);
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(0.2),
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(740., 720.))),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let _ = window_body(ui, VolumeId(0), &ledger, &mut win, s);
                    });
                },
            );
            let captured = ui_kit::text::take_captured(&ctx).join(" ");
            assert!(
                captured.contains(s.denied_why_label),
                "{locale:?}: {captured}"
            );
            assert!(
                captured.contains(s.denied_missing_label),
                "{locale:?}: {captured}"
            );
            assert!(
                captured.contains("/private/var/db/ConfigurationProfiles/Store"),
                "{locale:?}: {captured}"
            );
            assert!(
                captured.contains(s.denied_why_sip),
                "{locale:?}: {captured}"
            );
            assert!(
                captured.contains(s.denied_req_sip),
                "{locale:?}: {captured}"
            );
        }
    }

    #[test]
    fn keyboard_navigation_auto_scrolls_and_keeps_selection_pill_aligned() {
        let ledger = sample_ledger(40);
        let s = Locale::by_code("en").expect("en").strings();
        let ctx = egui::Context::default();
        let look = theme::Look {
            reduce_motion: true,
            ..theme::Look::default()
        };
        theme::apply(&ctx, look, theme::Palette::new(false, look.accent));

        let mut win = DenialsWindow::default();
        win.open_for(VolumeId(0));
        let row_h = list_row_height(&ctx);

        // Seed layout metrics, then arrow down 18 rows past the initial visible viewport.
        for step in 0..22 {
            let events = if (2..20).contains(&step) {
                vec![key_ev(Key::ArrowDown, Modifiers::NONE)]
            } else {
                vec![]
            };
            let output = ctx.run(
                egui::RawInput {
                    time: Some(f64::from(step) * 0.05),
                    events,
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(740., 720.))),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let _ = window_body(ui, VolumeId(0), &ledger, &mut win, s);
                    });
                },
            );
            if step == 21 {
                let metrics =
                    ScrollMetrics::load(&ctx, Id::new(SCROLL_ID_SALT).with("metrics"), 200.);
                assert!(
                    metrics.offset > 0.,
                    "keyboard navigation past viewport must auto-scroll: offset={}",
                    metrics.offset
                );
                let pill_rect = output
                    .shapes
                    .iter()
                    .find_map(|cs| match &cs.shape {
                        egui::epaint::Shape::Rect(r)
                            if (r.stroke.width - 1.5).abs() < 0.05
                                && (r.rect.height() - (row_h - 2.)).abs() < 1.5 =>
                        {
                            Some(r.rect)
                        }
                        _ => None,
                    })
                    .expect("visible selection pill after auto-scroll");
                assert!(
                    metrics.rect.contains(pill_rect.center()),
                    "selection pill {pill_rect:?} must stay inside scrolled viewport {:?}",
                    metrics.rect
                );
            }
        }
    }

    #[test]
    fn keyboard_zones_traverse_chips_search_list_detail_and_footer_end_to_end() {
        let ledger = sample_ledger(8);
        let s = Locale::by_code("zh-CN").expect("zh-CN").strings();
        let ctx = egui::Context::default();
        let look = theme::Look {
            reduce_motion: true,
            ..theme::Look::default()
        };
        theme::apply(&ctx, look, theme::Palette::new(false, look.accent));

        let mut win = DenialsWindow::default();
        win.open_for(VolumeId(0));
        let screen = Rect::from_min_size(pos2(0., 0.), vec2(740., 720.));

        let step = |win: &mut DenialsWindow, t: f64, events: Vec<Event>| -> Option<DenialsAction> {
            let mut act = None;
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(t),
                    events,
                    screen_rect: Some(screen),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        act = window_body(ui, VolumeId(0), &ledger, win, s);
                    });
                },
            );
            act
        };

        // Frame 1: seed slots; default zone is List.
        assert!(step(&mut win, 0.1, vec![]).is_none());
        assert_eq!(win.nav.zone, DenialsZone::List);

        // Tab: List -> Detail(0) Copy -> Detail(1) Reveal -> Footer(0) FDA -> Footer(1) Copy all -> Footer(2) Rescan.
        let _ = step(&mut win, 0.2, vec![key_ev(Key::Tab, Modifiers::NONE)]);
        assert_eq!(win.nav.zone, DenialsZone::Detail(0));
        let copy_act = step(&mut win, 0.3, vec![key_ev(Key::Enter, Modifiers::NONE)]);
        assert!(
            matches!(copy_act, Some(DenialsAction::CopyText(_))),
            "Enter on Detail(0) must copy selected path"
        );

        let _ = step(
            &mut win,
            0.4,
            vec![key_ev(Key::ArrowRight, Modifiers::NONE)],
        );
        assert_eq!(win.nav.zone, DenialsZone::Detail(1));
        let reveal_act = step(&mut win, 0.5, vec![key_ev(Key::Space, Modifiers::NONE)]);
        assert!(
            matches!(reveal_act, Some(DenialsAction::RevealPath(_))),
            "Space on Detail(1) must reveal selected path"
        );

        let _ = step(&mut win, 0.6, vec![key_ev(Key::ArrowDown, Modifiers::NONE)]);
        assert_eq!(win.nav.zone, DenialsZone::Footer(0));
        let fda_act = step(&mut win, 0.7, vec![key_ev(Key::Enter, Modifiers::NONE)]);
        assert!(
            matches!(fda_act, Some(DenialsAction::OpenFullDiskSettings)),
            "Enter on Footer(0) must open Full Disk Access settings"
        );

        let _ = step(
            &mut win,
            0.8,
            vec![key_ev(Key::ArrowRight, Modifiers::NONE)],
        );
        assert_eq!(win.nav.zone, DenialsZone::Footer(1));
        let _ = step(
            &mut win,
            0.9,
            vec![key_ev(Key::ArrowRight, Modifiers::NONE)],
        );
        assert_eq!(win.nav.zone, DenialsZone::Footer(2));

        // Tab wraps to Chips(0) ("All"), ArrowRight -> Chips(1) ("Full Disk Access"), Space toggles filter!
        let _ = step(&mut win, 1.0, vec![key_ev(Key::Tab, Modifiers::NONE)]);
        assert_eq!(win.nav.zone, DenialsZone::Chips(0));
        let _ = step(
            &mut win,
            1.1,
            vec![key_ev(Key::ArrowRight, Modifiers::NONE)],
        );
        assert_eq!(win.nav.zone, DenialsZone::Chips(1));
        let _ = step(&mut win, 1.2, vec![key_ev(Key::Space, Modifiers::NONE)]);
        assert_eq!(win.filter, Some(MissingPermission::FullDiskAccess));

        // Esc from non-List zone returns cleanly to List; second Esc closes window.
        assert!(step(&mut win, 1.3, vec![key_ev(Key::Escape, Modifiers::NONE)]).is_none());
        assert_eq!(win.nav.zone, DenialsZone::List);
        let close_act = step(&mut win, 1.4, vec![key_ev(Key::Escape, Modifiers::NONE)]);
        assert!(matches!(close_act, Some(DenialsAction::Close)));
    }

    #[test]
    fn detail_card_expands_to_natural_height_and_requests_adaptive_window_height_for_long_paths() {
        let mut ledger = sample_ledger(10);
        let long_path = format!(
            "/Users/zack/Library/Containers/{}/Data/Documents/Projects/NestedFolder/VeryLongComponentName/Report.pdf",
            "com.example.ExtremelyLongApplicationBundleIdentifierSegment".repeat(4)
        );
        ledger.record_entry(DeniedEntry {
            path: PathBuf::from(long_path),
            reason: DenialReason::TccFullDiskAccess,
            missing: MissingPermission::FullDiskAccess,
            source: DenialSource::Repair,
            errno: Some(1),
            owner_uid: Some(501),
            mode: Some(0o700),
            sip_restricted: false,
            occurrences: 1,
            last_seen_us: 1_700_000_900_000_000,
        });
        let s = Locale::by_code("zh-CN").expect("zh-CN").strings();
        let ctx = egui::Context::default();
        let look = theme::Look {
            reduce_motion: true,
            ..theme::Look::default()
        };
        theme::apply(&ctx, look, theme::Palette::new(false, look.accent));

        let mut win = DenialsWindow::default();
        win.open_for(VolumeId(0));
        for step in 0..3 {
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(f64::from(step) * 0.1),
                    screen_rect: Some(Rect::from_min_size(
                        pos2(0., 0.),
                        vec2(DEFAULT_WINDOW_SIZE[0], DEFAULT_WINDOW_SIZE[1]),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let _ = window_body(ui, VolumeId(0), &ledger, &mut win, s);
                    });
                },
            );
        }
        assert!(
            win.detail_natural_h > 250.,
            "wrapped long path should measure full natural detail height: {}",
            win.detail_natural_h
        );
        let adaptive = win.desired_window_height(look);
        assert!(
            adaptive.is_some_and(|h| h > DEFAULT_WINDOW_SIZE[1]),
            "long wrapped path should request adaptive window expansion: {adaptive:?}"
        );
    }

    #[test]
    fn empty_filter_renders_single_empty_state_and_animates_transitions() {
        let ledger = sample_ledger(10);
        let s = Locale::by_code("zh-CN").expect("zh-CN").strings();
        let ctx = egui::Context::default();
        let look = theme::Look::default();
        theme::apply(&ctx, look, theme::Palette::new(false, look.accent));

        let mut win = DenialsWindow::default();
        win.open_for(VolumeId(0));

        // Frame 1: populated steady state.
        let populated_out = ctx.run(
            egui::RawInput {
                time: Some(1.0),
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(740., 720.))),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = window_body(ui, VolumeId(0), &ledger, &mut win, s);
                });
            },
        );
        // Frame 2: filter to zero matches -> mid-transition should trigger animated crossfade repaint.
        win.query = "nonexistent-123123".into();
        let trans_out = ctx.run(
            egui::RawInput {
                time: Some(1.02),
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(740., 720.))),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = window_body(ui, VolumeId(0), &ledger, &mut win, s);
                });
            },
        );
        assert!(
            trans_out.shapes.len() > populated_out.shapes.len() / 2,
            "departing ghost should still be painted mid-transition"
        );
        assert!(
            trans_out
                .viewport_output
                .values()
                .any(|v| v.repaint_delay.as_secs_f32() < 0.1),
            "empty <-> populated transition must animate smoothly"
        );

        // Frame 3: settled empty state -> exactly 1 empty label, never duplicated.
        ui_kit::text::begin_capture(&ctx);
        let _ = ctx.run(
            egui::RawInput {
                time: Some(2.5),
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(740., 720.))),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = window_body(ui, VolumeId(0), &ledger, &mut win, s);
                });
            },
        );
        let captured = ui_kit::text::take_captured(&ctx);
        let empty_hits = captured
            .iter()
            .filter(|t| t.as_str() == s.denied_empty_filter)
            .count();
        assert_eq!(
            empty_hits, 1,
            "expected exactly 1 empty state: {captured:?}"
        );

        // Frame 4: clear filter back to populated -> reverse Empty -> Populated also animates!
        win.query.clear();
        let back_out = ctx.run(
            egui::RawInput {
                time: Some(2.52),
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(740., 720.))),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = window_body(ui, VolumeId(0), &ledger, &mut win, s);
                });
            },
        );
        assert!(
            back_out
                .viewport_output
                .values()
                .any(|v| v.repaint_delay.as_secs_f32() < 0.1),
            "empty -> populated reverse transition must also animate smoothly"
        );

        let sorted = ledger.sorted_recent();
        let report = format_report(&sorted, s);
        assert!(report.contains("/Users/alex/Library/Safari"));
        assert!(report.contains("EPERM"));
        assert!(report.contains("EACCES"));
    }

    #[test]
    fn detail_scroll_preserves_focus_ring_bleed_and_footer_buttons_align() {
        let ledger = sample_ledger(2);
        let s = Locale::by_code("en").expect("en").strings();
        let ctx = egui::Context::default();
        let look = theme::Look {
            reduce_motion: true,
            ..theme::Look::default()
        };
        theme::apply(&ctx, look, theme::Palette::new(false, look.accent));
        c::set_keyboard_focus_visible(&ctx, true);

        let mut win = DenialsWindow::default();
        win.open_for(VolumeId(0));
        let out = ctx.run(
            egui::RawInput {
                time: Some(0.5),
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(740., 720.))),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = window_body(ui, VolumeId(0), &ledger, &mut win, s);
                });
            },
        );
        // Primary CTA on the left and Secondary Rescan button on the right live inside the bottom
        // footer band (y > 640) and must share the exact same vertical center.
        let mut footer_btn_centers: Vec<f32> = out
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::epaint::Shape::Rect(r)
                    if r.rect.top() > 640.
                        && r.rect.height() >= 24.
                        && r.rect.height() <= 36.
                        && r.rect.width() >= 90. =>
                {
                    Some(r.rect.center().y)
                }
                _ => None,
            })
            .collect();
        footer_btn_centers.sort_by(f32::total_cmp);
        assert!(
            footer_btn_centers.len() >= 2,
            "expected footer CTA and Rescan buttons: {footer_btn_centers:?}"
        );
        let spread = footer_btn_centers[footer_btn_centers.len() - 1] - footer_btn_centers[0];
        assert!(
            spread < 1.0,
            "footer left/right buttons must share exact vertical baseline: {footer_btn_centers:?}"
        );
    }

    #[test]
    fn switching_between_similar_denied_paths_keeps_static_detail_shapes_unblurred() {
        let mut ledger = DenialLedger::default();
        for (path, ts) in [
            (
                "/System/Library/Templates/Data/private/var/spool/postfix/trace",
                1_700_000_200_000_000,
            ),
            (
                "/System/Library/Templates/Data/private/var/spool/postfix/saved",
                1_700_000_100_000_000,
            ),
        ] {
            ledger.record_entry(DeniedEntry {
                path: PathBuf::from(path),
                reason: DenialReason::RootOrDaemonOnly,
                missing: MissingPermission::AdministratorRoot,
                source: DenialSource::Scan,
                errno: Some(13),
                owner_uid: Some(0),
                mode: Some(0o700),
                sip_restricted: false,
                occurrences: 1,
                last_seen_us: ts,
            });
        }
        let s = Locale::by_code("zh-CN").expect("zh-CN").strings();
        let ctx = egui::Context::default();
        let look = theme::Look::default();
        theme::apply(&ctx, look, theme::Palette::new(false, look.accent));

        let mut win = DenialsWindow::default();
        win.open_for(VolumeId(0));
        let screen = Rect::from_min_size(pos2(0., 0.), vec2(740., 720.));
        let run = |t: f64, win: &mut DenialsWindow| {
            ctx.run(
                egui::RawInput {
                    time: Some(t),
                    screen_rect: Some(screen),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let _ = window_body(ui, VolumeId(0), &ledger, win, s);
                    });
                },
            )
            .shapes
        };

        // Steady frames on `trace` so detail height settles first.
        let _ = run(0.9, &mut win);
        let steady_shapes = run(1.0, &mut win);
        let steady_meshes = steady_shapes
            .iter()
            .filter(|cs| matches!(cs.shape, egui::Shape::Mesh(_)))
            .count();

        // Switch selection to `saved` (same reason, permission, uid, mode, occurrences).
        win.selected = Some(PathBuf::from(
            "/System/Library/Templates/Data/private/var/spool/postfix/saved",
        ));
        let _ = run(1.02, &mut win);
        let mid_shapes = run(1.08, &mut win);
        let mid_meshes = mid_shapes
            .iter()
            .filter(|cs| matches!(cs.shape, egui::Shape::Mesh(_)))
            .count();

        let extra_ghost_meshes = mid_meshes.saturating_sub(steady_meshes);
        assert!(
            (2..=6).contains(&extra_ghost_meshes),
            "expected only changed path/meta character spans to crossfade (2..=6 extra meshes), got {extra_ghost_meshes} (steady={steady_meshes}, mid={mid_meshes})"
        );
        // Character-level diff must keep `/System/Library/Templates/Data/private/var/spool/postfix/`
        // and the unchanged metadata prefix static, animating only `trace` -> `saved` (~40 pt)
        // and the single differing timestamp digit (~8 pt) inside the detail card (`y > 260`).
        let detail_fading_widths: Vec<f32> = mid_shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Mesh(m) if !m.vertices.is_empty() && m.vertices[0].color.a() < 255 => {
                    let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
                    let mut min_y = f32::INFINITY;
                    for v in &m.vertices {
                        min_x = min_x.min(v.pos.x);
                        max_x = max_x.max(v.pos.x);
                        min_y = min_y.min(v.pos.y);
                    }
                    (min_y > 260.).then_some(max_x - min_x)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            detail_fading_widths.len(),
            4,
            "expected departing+arriving slices only for suffix and changed digit: {detail_fading_widths:?}"
        );
        assert!(
            detail_fading_widths.iter().all(|&w| w < 50.),
            "only narrow changed character spans should fade, never the full path line: {detail_fading_widths:?}"
        );
    }
}
