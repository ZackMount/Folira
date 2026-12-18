use super::super::{
    GUIDE_WIDTH, GuideReason,
    flow::{Feedback, Stage},
};
use super::{GuideAction, GuideContext, PermissionGuideState, PermissionSettings};
use crate::{commands::Command, i18n::Strings};
use egui::{Align, Context, Layout, Rect, Ui, vec2};
use std::path::Path;
use ui_kit::{
    components::{
        self as c, Icon,
        setup::{self, ActionPair, ActionState, Notice, OptionRow, State},
    },
    theme::{self, Radius, Space, Tone},
};

const COLUMN: f32 = 500.;
const TOP: f32 = 36.;
const BOTTOM: f32 = 18.;
const FOOTER: f32 = 60.;
const AFTER_HERO: f32 = 24.;
const BEFORE_STATUS: f32 = 20.;
const RULE_GAP: f32 = 18.;

struct Home<'a> {
    full: OptionRow<'a>,
    folder: OptionRow<'a>,
    status: Notice<'a>,
    controls: ActionPair<'a>,
    privacy: Notice<'a>,
}

impl<'a> Home<'a> {
    fn new(s: &'a Strings, guide: &PermissionGuideState, granted: bool) -> Self {
        let assisting = guide.disk.stage == Stage::Settings && guide.disk.returning.is_none();
        let full = OptionRow {
            title: if granted {
                s.perm_mode_full
            } else {
                s.perm_classic_full
            },
            description: s.fda_full_detail,
            action: s.fda_allow,
            texture: None,
            fallback: Icon::HardDrive,
            state: if granted {
                State::Done(s.done)
            } else {
                State::Action
            },
        };
        let folder = OptionRow {
            title: s.perm_mode_scoped,
            description: s.fda_folder_detail,
            action: s.fda_select,
            texture: None,
            fallback: Icon::Folder,
            state: if assisting || granted {
                State::Disabled
            } else {
                State::Alternative
            },
        };
        let recovery = if granted {
            None
        } else {
            recovery_note(s, guide)
        };
        let status = if granted {
            Notice {
                tone: Tone::Success,
                icon: Icon::Check,
                title: Some(s.fda_granted_notice),
                body: s.fda_granted_body,
                detail: None,
            }
        } else {
            recovery.unwrap_or(Notice {
                tone: Tone::Neutral,
                icon: Icon::Info,
                title: None,
                body: s.fda_review_hint,
                detail: None,
            })
        };
        let controls = ActionPair {
            state: if recovery.is_none() {
                ActionState::Hidden
            } else if guide.disk.stage == Stage::Settings {
                ActionState::Disabled
            } else {
                ActionState::Enabled
            },
            first: (Icon::Refresh, s.recheck_access),
            second: (Icon::Restart, s.fda_restart_more),
        };
        Self {
            full,
            folder,
            status,
            controls,
            privacy: Notice {
                tone: Tone::Neutral,
                icon: Icon::Shield,
                title: Some(s.fda_privacy_title),
                body: s.fda_privacy_local,
                detail: Some(s.fda_privacy_share),
            },
        }
    }
}

fn recovery_note<'a>(s: &'a Strings, guide: &PermissionGuideState) -> Option<Notice<'a>> {
    let (icon, title, body) = match guide.disk.feedback {
        Some(Feedback::OpenFailed) => (Icon::AlertTriangle, s.fda_open_failed, s.fda_restore_hint),
        Some(Feedback::CheckFailed) => {
            (Icon::AlertTriangle, s.fda_check_failed, s.perm_updated_body)
        }
        Some(Feedback::Waiting) => (Icon::Info, s.fda_denied_notice, s.fda_wait),
        None => match guide.reason {
            GuideReason::UpdatedReauth => (
                Icon::AlertTriangle,
                s.perm_updated_title,
                s.perm_updated_body,
            ),
            GuideReason::AfterRestart => (
                Icon::AlertTriangle,
                s.fda_after_restart,
                s.perm_updated_body,
            ),
            GuideReason::FdaRevoked => (Icon::PauseCircle, s.fda_index_paused, s.fda_restore_hint),
            GuideReason::FirstLaunch | GuideReason::Normal => return None,
        },
    };
    Some(Notice {
        tone: Tone::Warning,
        icon,
        title: Some(title),
        body,
        detail: None,
    })
}

pub(in crate::app::permission_guide) fn initial_height(
    ctx: &Context,
    s: &Strings,
    guide: &PermissionGuideState,
    granted: bool,
) -> f32 {
    let page = Home::new(s, guide, granted);
    let width = COLUMN.min(GUIDE_WIDTH - 2. * Space::XL);
    TOP + setup::hero_height(ctx, width, s.fda_headline, s.fda_intro)
        + AFTER_HERO
        + page.full.height(ctx, width)
        + Space::LG
        + page.folder.height(ctx, width)
        + BEFORE_STATUS
        + page.status.height(ctx, width)
        + page.controls.height(ctx, width)
        + RULE_GAP * 2.
        + 1.
        + page.privacy.height(ctx, width)
        + BOTTOM
        + FOOTER
}

pub(super) fn home(
    ui: &mut Ui,
    g: &GuideContext<'_>,
    perms: &PermissionSettings,
    guide: &mut PermissionGuideState,
    actions: &mut Vec<GuideAction>,
    initial: bool,
) -> f32 {
    let s = g.s;
    let frame = ui.available_rect_before_wrap();
    let pad = ((frame.width() - COLUMN) * 0.5).max(Space::XL);
    let page = Home::new(s, guide, g.granted);
    let mut natural = 0.;
    let active = g.granted
        || (perms.mode == crate::preferences::permissions::PermissionMode::Scoped
            && perms.scoped_folders.iter().any(|entry| entry.enabled));
    egui::ScrollArea::vertical()
        .id_salt("access-setup-scroll")
        .max_height((frame.height() - FOOTER).max(1.))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin {
                    left: pad as i8,
                    right: pad as i8,
                    top: TOP as i8,
                    bottom: BOTTOM as i8,
                })
                .show(ui, |ui| {
                    let y = ui.cursor().top();
                    ui.set_width((frame.width() - pad * 2.).max(200.));
                    ui.spacing_mut().item_spacing.y = 0.;
                    let icon = c::file_icon_texture(
                        ui.ctx(),
                        Path::new("/System/Applications/System Settings.app"),
                        64.,
                    );
                    setup::hero(ui, icon.as_ref(), s.fda_headline, s.fda_intro);
                    if initial {
                        c::clear_transition(ui.ctx(), ui.make_persistent_id("folder-status"));
                    }
                    ui.add_space(AFTER_HERO);
                    cards(ui, g, &page, guide, actions);
                    ui.add_space(BEFORE_STATUS);
                    let above = ui.cursor().top() - y;
                    let notice_h = guidance(ui, &page, guide, actions, initial);
                    let below = ui.cursor().top();
                    ui.add_space(RULE_GAP);
                    setup::divider(ui);
                    ui.add_space(RULE_GAP);
                    page.privacy.show(ui);
                    // Give the window the destination height, not the partially
                    // revealed section, so its own spring starts on the same frame.
                    natural = TOP + above + notice_h + (ui.min_rect().bottom() - below) + BOTTOM;
                });
        });
    let mut footer = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                frame.left_bottom() + vec2(12., -42.),
                frame.right_bottom() - vec2(12., 12.),
            ))
            .layout(Layout::left_to_right(Align::Center)),
    );
    footer.set_clip_rect(frame.intersect(ui.clip_rect()));
    let previous = setup::back(&mut footer, s.disk_back);
    if guide.nav.click_res(&footer, &previous, 14.) {
        actions.push(super::back(guide));
    }
    footer.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if initial {
            c::clear_transition(ui.ctx(), ui.make_persistent_id("continue"));
        }
        let enabled = active && guide.disk.stage == Stage::Overview;
        let next = c::animated_inline(ui, "continue", enabled, |ui| {
            setup::button(ui, s.fda_continue, enabled)
        });
        if enabled && guide.nav.click_res(ui, &next, 14.) {
            actions.push(GuideAction::Close);
        }
    });
    natural + FOOTER
}

fn cards(
    ui: &mut Ui,
    g: &GuideContext<'_>,
    page: &Home<'_>,
    guide: &mut PermissionGuideState,
    actions: &mut Vec<GuideAction>,
) {
    let s = g.s;
    let assisting = guide.disk.stage == Stage::Settings;
    let icon = c::image_bytes_texture(ui.ctx(), "folira-brand", crate::APP_ICON_PNG, 42.);
    let full = OptionRow {
        texture: icon.as_ref(),
        ..page.full
    };
    // One transition owns the card. Replaying the inline slide here would
    // move it a second time after the native panel had already landed.
    let (rect, permit) = if let Some(panel) = &mut guide.disk.companion {
        let vacancy = panel.vacant().then_some(s.fda_waiting);
        (
            setup::transferring_row(ui, full, panel.snapshot(), vacancy),
            None,
        )
    } else if assisting {
        setup::option_row(
            ui,
            OptionRow {
                state: State::Waiting(s.fda_waiting),
                ..full
            },
        )
    } else {
        setup::option_row(ui, full)
    };
    guide.disk.source = Some(rect);
    if let Some(res) = permit {
        let res = if let Some(bundle) = g.bundle {
            c::tooltip(res, bundle.to_string_lossy())
        } else {
            res
        };
        if guide.nav.click_res(ui, &res, 22.) {
            actions.push(GuideAction::Run(Command::Privacy));
        }
    }
    ui.add_space(Space::LG);
    let folder = c::file_icon_texture(ui.ctx(), Path::new("/Users/Shared"), 42.);
    let (_, select) = c::animated_inline(ui, "folder-status", page.folder.state, |ui| {
        setup::option_row(
            ui,
            OptionRow {
                texture: folder.as_ref(),
                ..page.folder
            },
        )
    });
    if !assisting
        && let Some(response) = select
        && guide.nav.click_res(ui, &response, 22.)
    {
        actions.push(GuideAction::ChooseScope);
    }
}

fn guidance(
    ui: &mut Ui,
    page: &Home<'_>,
    guide: &mut PermissionGuideState,
    actions: &mut Vec<GuideAction>,
    initial: bool,
) -> f32 {
    if initial {
        c::clear_flow_height(ui.ctx(), ui.make_persistent_id("access-guidance"));
    }
    let ((), height) = c::animated_height_measured(ui, "access-guidance", |ui| {
        if initial {
            c::clear_transition(ui.ctx(), ui.make_persistent_id("access-info"));
        }
        let key = (page.status.title, page.status.body);
        c::animated_inline(ui, "access-info", key, |ui| page.status.show(ui));
    });
    if let Some((check, relaunch)) = page.controls.show(ui, !initial) {
        if guide.nav.click_res(ui, &check, Radius::CARD) {
            actions.push(GuideAction::Run(Command::Probe));
        }
        if guide.nav.click_res(ui, &relaunch, Radius::CARD) {
            actions.push(GuideAction::GoTo(Stage::Restart));
        }
    }
    height + page.controls.height(ui.ctx(), ui.available_width())
}

const RESTART_INSET: i8 = 80;
const RESTART_GAP: f32 = 2. * Space::XL;

fn restart_message<'a>(s: &'a Strings, guide: &PermissionGuideState) -> &'a str {
    if guide.disk.restart_busy {
        s.fda_restart_busy
    } else if guide.disk.feedback == Some(Feedback::CheckFailed) {
        s.fda_check_failed
    } else {
        s.fda_restart_confirm
    }
}

pub(in crate::app::permission_guide) fn restart_height(
    ctx: &Context,
    s: &Strings,
    guide: &PermissionGuideState,
) -> f32 {
    let hero = setup::hero_height(ctx, COLUMN, s.fda_restart_title, restart_message(s, guide));
    2. * f32::from(RESTART_INSET) + hero + RESTART_GAP + theme::bar_height(ctx)
}

pub(super) fn restart(
    ui: &mut Ui,
    s: &Strings,
    guide: &mut PermissionGuideState,
    actions: &mut Vec<GuideAction>,
) -> f32 {
    let busy = guide.disk.restart_busy;
    let side = ((ui.available_width() - COLUMN) * 0.5) as i8;
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(side, RESTART_INSET))
        .show(ui, |ui| {
            ui.set_width(COLUMN);
            ui.spacing_mut().item_spacing.y = RESTART_GAP;
            let icon = c::image_bytes_texture(ui.ctx(), "folira-brand", crate::APP_ICON_PNG, 64.);
            setup::hero(
                ui,
                icon.as_ref(),
                s.fda_restart_title,
                restart_message(s, guide),
            );
            let row = vec2(COLUMN, theme::bar_height(ui.ctx()));
            ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_height(row.y);
                let cancel = c::secondary(ui, s.cancel);
                if guide.nav.click_res(ui, &cancel, Radius::CONTROL) {
                    actions.push(GuideAction::GoTo(Stage::Overview));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ok = setup::button(ui, s.fda_restart, !busy);
                    if !busy && guide.nav.click_res(ui, &ok, 14.) {
                        actions.push(GuideAction::Restart);
                    }
                });
            });
        })
        .response
        .rect
        .height()
}
