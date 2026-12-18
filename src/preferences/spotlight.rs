//! Spotlight scroll-and-highlight effect for jumping directly to any setting from Preferences Search.

use crate::commands::Command;
use egui::{Align, Context, Rect, Ui};
use ui_kit::{
    components as c,
    motion::request_repaint_if_visible,
    theme::{Accent, Radius, ThemeColorSlot, TreemapCategory, look},
};

const SPOTLIGHT_DURATION: f64 = 2.6;

/// Stable target identifier for every searchable row, section, and user-custom item in Preferences.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingTarget {
    GeneralLaunchAtLogin,
    GeneralShowInDock,
    GeneralHideDockOnClose,
    GeneralLanguage,
    GeneralAutoCheckUpdates,
    GeneralSearchEnter,
    GeneralMiddleClickFile,
    GeneralDragBehavior,
    GeneralDragModifier,
    GeneralDragTransfer,
    GeneralAutoSelectFirst,
    GeneralRecordHistory,
    GeneralHideFoldersInSearch,
    GeneralPinyinFuzzy,
    GeneralTypoTolerance,
    GeneralShowCreatedColumn,
    GeneralEventLogMaxMb,
    AppearanceMode,
    AppearanceFileIcons,
    AppearanceSystemFont,
    AppearanceSplitPathBar,
    AppearanceTextSize,
    AppearanceGap,
    AppearanceMargin,
    AppearanceRounding,
    AppearanceBorder,
    AppearanceDim,
    AppearanceReset,
    ColorsToolbar,
    ColorsBuiltinAccent(Accent),
    ColorsCustomPreset(usize),
    ColorsThemeSlot(ThemeColorSlot),
    ColorsTreemapCategory(TreemapCategory),
    ColorsCustomTreemapCategory(usize),
    LayoutsToolbar,
    LayoutsWorkspace(usize),
    LayoutsRestore,
    MotionReduce,
    MotionLoopBorder,
    MotionSpeed,
    MotionSpringStiffness,
    MotionSpringBounce,
    MotionFadeBlurEnabled,
    MotionFadeBlurRadius,
    MotionFadeBlurCurve,
    MotionFadeBlurPreview,
    MotionWindows,
    MotionOverlays,
    MotionEnterScale,
    MotionSlideDistance,
    MotionTooltipDelay,
    MotionPageTransitions,
    MotionPageTravel,
    MotionReveals,
    MotionSelectionGlide,
    MotionSmoothScroll,
    MotionHoverTransitions,
    MotionTreemapEnabled,
    MotionTreemapStagger,
    IndexingAccess,
    IndexingExclusionsToggle,
    IndexingExclusionsEditor,
    ShortcutsGlobal,
    ShortcutsCommand(Command),
    AboutInfo,
    AboutUpdates,
    McpAccess,
    McpConnections,
    McpFormat,
    McpExtra,
    McpScope,
    McpContent,
    McpEvents,
    McpLibrary,
    McpActions,
    McpSave,
}

#[derive(Default)]
pub(super) struct Spotlight {
    target: Option<SettingTarget>,
    started_at: f64,
    scroll_frames: u8,
}

impl Spotlight {
    pub(super) fn trigger(&mut self, target: SettingTarget, ctx: &Context) {
        self.target = Some(target);
        self.started_at = ctx.input(|i| i.time);
        // Keep scroll armed for 2 frames so page/tab switches settle before centering the row.
        self.scroll_frames = 2;
        request_repaint_if_visible(ctx);
    }

    pub(super) fn clear(&mut self) {
        self.target = None;
        self.scroll_frames = 0;
    }

    pub(super) fn begin_frame(&mut self, ctx: &Context) {
        if self.target.is_none() {
            return;
        }
        let elapsed = (ctx.input(|i| i.time) - self.started_at).max(0.0);
        if elapsed >= SPOTLIGHT_DURATION {
            self.clear();
        } else {
            request_repaint_if_visible(ctx);
        }
    }

    pub(super) fn end_frame(&mut self) {
        self.scroll_frames = self.scroll_frames.saturating_sub(1);
    }

    #[cfg(test)]
    pub(super) fn active_target(&self) -> Option<&SettingTarget> {
        self.target.as_ref()
    }

    /// Scroll to `rect` if newly targeted and paint a pulsing luminous yellow spotlight frame.
    pub(super) fn mark(&self, ui: &Ui, target: SettingTarget, rect: Rect) {
        if self.target.as_ref() != Some(&target) {
            return;
        }
        if self.scroll_frames > 0 {
            ui.scroll_to_rect(rect.expand(42.), Some(Align::Center));
        }
        let ctx = ui.ctx();
        let elapsed = (ctx.input(|i| i.time) - self.started_at).max(0.0);
        if elapsed >= SPOTLIGHT_DURATION {
            return;
        }
        let intensity = if look(ctx).reduce_motion {
            if elapsed < 2.0 {
                0.88
            } else {
                ((SPOTLIGHT_DURATION - elapsed) / 0.6).clamp(0.0, 1.0) as f32 * 0.88
            }
        } else if elapsed < 0.16 {
            (elapsed / 0.16) as f32
        } else if elapsed < 1.80 {
            let phase = (elapsed - 0.16) * std::f64::consts::TAU * 1.15;
            0.78 + 0.22 * phase.cos() as f32
        } else {
            ((SPOTLIGHT_DURATION - elapsed) / (SPOTLIGHT_DURATION - 1.80)).clamp(0.0, 1.0) as f32
        };
        c::paint_spotlight(ui.painter(), rect.expand(3.0), Radius::CONTROL, intensity);
    }
}
