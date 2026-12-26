use super::{App, GuideReason, PermissionGuideState, PermissionTab, steps::Steps};
use crate::{commands::Command, preferences::permissions::PermissionMode};
use egui::Context;
use fs_macos::permissions::Access;
use std::time::{Duration, Instant};
use ui_kit::macos::{self, companion::Companion};

const PRIVACY: &str = "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension";
const ALL_FILES: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
const WATCH: Duration = Duration::from_secs(90);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingsPane {
    AllFiles,
    Privacy,
}

impl SettingsPane {
    pub(super) fn for_version(version: (isize, isize)) -> Self {
        // macOS 27.3 retired Privacy_AllFiles and direct drops onto the list.
        if version >= (27, 3) {
            Self::Privacy
        } else {
            Self::AllFiles
        }
    }
    fn url(self) -> &'static str {
        match self {
            Self::Privacy => PRIVACY,
            Self::AllFiles => ALL_FILES,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Hash)]
pub(super) enum Stage {
    #[default]
    Overview,
    Settings,
    Restart,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(super) enum Feedback {
    Waiting,
    OpenFailed,
    CheckFailed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReturnTo {
    Home,
    Retry,
}

pub(super) struct DiskGuide {
    pub pane: SettingsPane,
    pub captions: super::steps::Captions,
    pub stage: Stage,
    pub feedback: Option<Feedback>,
    pub restart_busy: bool,
    pub pending_open: bool,
    pub companion: Option<Companion>,
    pub source: Option<egui::Rect>,
    pub steps: Steps,
    pub returning: Option<ReturnTo>,
    started: Option<Instant>,
    away: bool,
}

impl Default for DiskGuide {
    fn default() -> Self {
        Self {
            pane: SettingsPane::for_version(macos::system_version()),
            captions: super::steps::Captions::default(),
            stage: Stage::Overview,
            feedback: None,
            restart_busy: false,
            pending_open: false,
            companion: None,
            source: None,
            steps: Steps::default(),
            returning: None,
            started: None,
            away: false,
        }
    }
}

impl DiskGuide {
    pub fn leave(&mut self) {
        self.companion = None;
        self.returning = None;
        self.stage = Stage::Overview;
        self.feedback = None;
        self.started = None;
        self.away = false;
        self.pending_open = false;
    }

    pub fn opened(&mut self, now: Instant) {
        self.stage = Stage::Settings;
        self.steps = Steps::default();
        self.returning = None;
        self.feedback = self.feedback.map(|_| Feedback::Waiting);
        self.started = Some(now);
        self.away = false;
    }

    pub fn finish(&mut self, retry: bool) {
        if self.companion.is_some() {
            self.feedback = retry.then_some(Feedback::Waiting);
            self.returning = Some(if retry {
                ReturnTo::Retry
            } else {
                ReturnTo::Home
            });
        } else {
            self.leave();
            if retry {
                self.feedback = Some(Feedback::Waiting);
            }
        }
    }

    pub fn returned(&mut self, active: bool) -> bool {
        if self.stage != Stage::Settings {
            return false;
        }
        let returned = self.away && active;
        self.away = !active;
        returned
    }

    pub fn watching(&self, now: Instant) -> bool {
        self.started.is_some_and(|t| now.duration_since(t) < WATCH)
    }
}

impl PermissionGuideState {
    pub(super) fn page(&mut self, stage: Stage) {
        self.disk.stage = stage;
        self.disk.feedback = None;
        self.nav.reset();
        if stage == Stage::Overview {
            self.disk.leave();
        }
    }

    pub(in crate::app) fn probe_schedule(&mut self, active: bool, now: Instant) -> (bool, bool) {
        if !self.open || self.tab != PermissionTab::FullDisk {
            return (false, false);
        }
        let visible = self.disk.companion.as_ref().is_none_or(Companion::has_host);
        (
            self.disk.returned(active),
            visible && self.disk.watching(now),
        )
    }

    pub(super) fn prepare(&mut self, granted: bool) {
        if self.tab == PermissionTab::Scoped {
            self.disk.leave();
        }
        if granted {
            self.tab = PermissionTab::FullDisk;
            self.disk.finish(false);
        }
        let view = (
            self.tab,
            self.disk.stage,
            granted,
            self.disk.feedback == Some(Feedback::Waiting),
        );
        if self.view.replace(view) != Some(view) {
            self.nav.reset();
        }
    }
}

impl App {
    pub(in crate::app) fn start_disk_guide(&mut self, ctx: &Context) -> anyhow::Result<()> {
        let guide = &mut self.overlays.permission_guide;
        if !guide.modern() || self.access == Access::LikelyGranted {
            macos::workspace::open_url(guide.disk.pane.url())?;
            if guide.open && !guide.modern() {
                guide.disk.started = Some(Instant::now());
            }
            self.probe_on_focus = true;
            return Ok(());
        }
        if !guide.open {
            guide.open_for(guide.reason, PermissionMode::FullDisk, false);
            // Materialize our window first: a new viewport would otherwise
            // take key focus back from System Settings.
            guide.disk.pending_open = true;
            ctx.request_repaint();
            return Ok(());
        }
        if guide.is_busy() {
            return Ok(());
        }
        guide.tab = PermissionTab::FullDisk;
        if let Err(e) = macos::workspace::open_url(guide.disk.pane.url()) {
            guide.disk.feedback = Some(Feedback::OpenFailed);
            return Err(e.into());
        }
        guide.disk.opened(Instant::now());
        self.state.permissions.setup_started_at = Some(chrono::Utc::now().timestamp());
        guide.nav.reset();
        ctx.request_repaint();
        Ok(())
    }

    pub(super) fn restart_for_access(&mut self, ctx: &Context) {
        let guide = &self.overlays.permission_guide;
        if !guide.open
            || guide.disk.stage != Stage::Restart
            || self.restart_busy()
            || self.lifecycle != crate::app::Lifecycle::Running
        {
            return;
        }
        if let Err(err) = self.refresh_access(ctx, false) {
            self.overlays.permission_guide.disk.feedback = Some(Feedback::CheckFailed);
            self.error_with(ctx, "permission", &err);
            return;
        }
        if self.access != Access::LikelyGranted
            && let Err(err) = self.quit(ctx, true)
        {
            self.error_with(ctx, "restart", &err);
        }
    }

    pub(super) fn restart_busy(&self) -> bool {
        self.updater.is_updating()
            || self.overlays.permission_guide.is_busy()
            || self.files.engine.timeline.exporting()
            || self.files.model.insights.export.is_some()
            || self.files.confirmation.is_some()
            || self.files.file_operation_active()
            || (self.sharing.server.is_some() && !self.sharing.log.active().0.is_empty())
    }

    pub(in crate::app) fn access_check_failed(&mut self) {
        if self.overlays.permission_guide.open {
            self.overlays.permission_guide.disk.feedback = Some(Feedback::CheckFailed);
        }
    }

    pub(in crate::app) fn access_checked(&mut self, interactive: bool) {
        let guide = &mut self.overlays.permission_guide;
        if self.access == Access::LikelyGranted {
            self.state.permissions.setup_started_at = None;
            guide.reason = GuideReason::Normal;
            guide.disk.finish(false);
        } else if interactive && guide.open && guide.tab == PermissionTab::FullDisk {
            guide.disk.feedback = Some(Feedback::Waiting);
        }
    }

    pub(super) fn open_pending_settings(&mut self, ctx: &Context) {
        let guide = &mut self.overlays.permission_guide;
        if std::mem::take(&mut guide.disk.pending_open) && guide.open {
            self.dispatch(ctx, crate::shell::Action::Run(Command::Privacy));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn macos_273_switches_to_the_supported_settings_pane() {
        for version in [(14, 0), (15, 5), (26, 0), (27, 2)] {
            assert_eq!(SettingsPane::for_version(version).url(), ALL_FILES);
        }
        for version in [(27, 3), (27, 4), (28, 0)] {
            assert_eq!(SettingsPane::for_version(version).url(), PRIVACY);
        }
    }

    #[test]
    fn check_access_on_return_even_after_bounded_watch_ends() {
        let mut guide = PermissionGuideState::default();
        guide.open_for(GuideReason::Normal, PermissionMode::Undecided, false);
        let t = Instant::now();
        assert_eq!(guide.probe_schedule(true, t), (false, false));
        guide.disk.opened(t);
        assert_eq!(guide.probe_schedule(true, t), (false, true));
        assert_eq!(guide.probe_schedule(false, t), (false, true));
        assert_eq!(guide.probe_schedule(true, t), (true, true));
        assert_eq!(guide.probe_schedule(true, t), (false, true));
        let late = t + WATCH;
        assert_eq!(guide.probe_schedule(false, late), (false, false));
        assert_eq!(guide.probe_schedule(true, late), (true, false));
        assert_eq!(guide.probe_schedule(true, late), (false, false));
        guide.disk.opened(late);
        guide.page(Stage::Overview);
        assert_eq!(guide.probe_schedule(false, late), (false, false));
        guide.disk.opened(late);
        guide.open = false;
        assert_eq!(guide.probe_schedule(false, late), (false, false));
    }

    #[test]
    fn grant_and_scope_switch_end_a_pending_restart() {
        for granted in [true, false] {
            let mut guide = PermissionGuideState::default();
            guide.open_for(GuideReason::Normal, PermissionMode::Undecided, false);
            guide.disk.opened(Instant::now());
            guide.page(Stage::Restart);
            if !granted {
                guide.tab = PermissionTab::Scoped;
            }
            guide.prepare(granted);
            assert_eq!(guide.disk.stage, Stage::Overview);
            assert_eq!(guide.probe_schedule(false, Instant::now()), (false, false));
            assert!(!guide.disk.pending_open);
        }
    }
}
