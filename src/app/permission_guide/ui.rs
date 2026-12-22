mod disk;
pub(super) use disk::{initial_height, restart_height};
pub(super) mod scoped;

use super::{
    GuideAction, GuideContext, PermissionGuideState, PermissionTab, flow::Stage,
    nav::GuideNavCommand,
};
use crate::{commands::Command, preferences::permissions::PermissionSettings};
use egui::{Align, Id, Layout, Rect, Ui, vec2};
use ui_kit::{
    components::{self as c, PageAxis},
    theme::{self, Space},
};

pub(super) fn body(
    ui: &mut Ui,
    gctx: &GuideContext<'_>,
    perms: &mut PermissionSettings,
    guide: &mut PermissionGuideState,
) -> (Vec<GuideAction>, f32) {
    if !guide.modern() {
        return super::legacy::body(ui, gctx, perms, guide);
    }
    let mut actions = Vec::new();
    let initial = guide.view.is_none();
    guide.prepare(gctx.granted);
    let busy = guide.is_busy();
    if let Some(cmd) = guide
        .nav
        .begin_frame(ui.ctx(), &mut guide.tab, gctx.granted, busy)
    {
        actions.push(match cmd {
            GuideNavCommand::Close => GuideAction::Close,
            GuideNavCommand::Escape => back(guide),
            GuideNavCommand::Probe => GuideAction::Run(Command::Probe),
        });
    }
    if guide.tab == PermissionTab::Scoped && guide.disk.stage == Stage::Settings {
        guide.disk.leave();
    }
    let area = ui.available_rect_before_wrap();
    let page = if guide.tab == PermissionTab::Scoped {
        1
    } else if guide.disk.stage == Stage::Restart {
        2
    } else {
        0
    };
    let stage_id = Id::new("permission-guide-stage");
    if initial {
        c::clear_transition(ui.ctx(), stage_id);
    }
    let height = c::animated_page_switch(ui, stage_id, page, PageAxis::Horizontal, area, |ui| {
        ui.set_width(area.width());
        match page {
            1 => folder_page(ui, gctx, perms, guide, &mut actions),
            2 => disk::restart(ui, gctx.s, guide, &mut actions),
            _ => disk::home(ui, gctx, perms, guide, &mut actions, initial),
        }
    });
    guide.nav.end_frame();
    (actions, height)
}

fn back(guide: &PermissionGuideState) -> GuideAction {
    if guide.tab == PermissionTab::Scoped {
        return GuideAction::Resume;
    }
    match guide.disk.stage {
        Stage::Overview => GuideAction::Close,
        Stage::Settings => GuideAction::Return,
        Stage::Restart => GuideAction::GoTo(Stage::Overview),
    }
}

fn folder_page(
    ui: &mut Ui,
    gctx: &GuideContext<'_>,
    perms: &mut PermissionSettings,
    guide: &mut PermissionGuideState,
    actions: &mut Vec<GuideAction>,
) -> f32 {
    let bounds = ui
        .available_rect_before_wrap()
        .shrink2(vec2(Space::XL, Space::LG));
    let mut inner = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(bounds.min + vec2(0., 18.), bounds.max))
            .layout(Layout::top_down(Align::Min)),
    );
    inner.set_clip_rect(
        bounds
            .expand(theme::FOCUS_RING_BLEED)
            .intersect(ui.clip_rect()),
    );
    inner.spacing_mut().item_spacing.y = Space::MD;
    inner.horizontal(|ui| {
        let previous = c::setup::back(ui, gctx.s.disk_back);
        if guide.nav.click_res(ui, &previous, 14.) {
            actions.push(GuideAction::Resume);
        }
        c::heading(ui, gctx.s.perm_mode_scoped);
    });
    let header = inner.cursor().top() - ui.max_rect().top();
    let natural = scoped::scoped_tab_body(&mut inner, gctx.s, gctx.home, perms, guide, actions);
    header + natural + Space::LG + theme::FOCUS_RING_BLEED
}

/// The two tab bodies keep their footer fixed while a long form scrolls.
pub(super) fn scroll_form(
    ui: &mut Ui,
    salt: &str,
    measured: f32,
    footer: f32,
    body: impl FnOnce(&mut Ui),
) -> f32 {
    let bleed = theme::FOCUS_RING_BLEED;
    let width = (ui.available_width() - 2. * bleed).max(200.);
    let visibility = if measured > super::GUIDE_MAX_HEIGHT - 110. {
        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
    } else {
        egui::scroll_area::ScrollBarVisibility::AlwaysHidden
    };
    let height = egui::ScrollArea::vertical()
        .id_salt(salt)
        .max_height((ui.available_height() - footer - Space::SM).max(160.))
        .auto_shrink([false, true])
        .scroll_bar_visibility(visibility)
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::same(bleed as i8))
                .show(ui, |ui| {
                    let y = ui.cursor().top();
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = Space::MD;
                    body(ui);
                    (ui.min_rect().max.y - y).max(0.) + 2. * bleed
                })
                .inner
        })
        .inner;
    height + Space::MD + footer
}

pub(super) fn form_footer(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    let bleed = theme::FOCUS_RING_BLEED;
    let width = (ui.available_width() - 2. * bleed).max(200.);
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(bleed as i8, 0))
        .show(ui, |ui| {
            ui.set_width(width);
            ui.horizontal(body);
        });
}
