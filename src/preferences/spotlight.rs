//! Spotlight scroll-and-highlight effect for jumping directly to any setting from Preferences Search.

use crate::commands::Command;
use egui::{Align, Context, Rect, Ui};
use ui_kit::{
    components as c,
    motion::SpotlightPulse,
    theme::{Accent, Radius, ThemeColorSlot, TreemapCategory},
};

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
    pulse: SpotlightPulse,
    intensity: f32,
    scroll_frames: u8,
}

impl Spotlight {
    pub(super) fn trigger(&mut self, target: SettingTarget, ctx: &Context) {
        self.target = Some(target);
        self.pulse = SpotlightPulse::start(ctx);
        self.begin_frame(ctx);
        // Keep scroll armed for 2 frames so page/tab switches settle before centering the row.
        self.scroll_frames = 2;
    }

    pub(super) fn clear(&mut self) {
        self.target = None;
        self.scroll_frames = 0;
    }

    pub(super) fn begin_frame(&mut self, ctx: &Context) {
        if self.target.is_none() {
            return;
        }
        if let Some(intensity) = self.pulse.sample(ctx) {
            self.intensity = intensity;
        } else {
            self.clear();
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
        c::paint_spotlight(
            ui.painter(),
            rect.expand(3.0),
            Radius::CONTROL,
            self.intensity,
        );
    }
}
