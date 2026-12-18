use super::{
    App, Stage,
    flow::{DiskGuide, Feedback, ReturnTo},
};
use crate::i18n::Strings;
use egui::{Context, ViewportId};
use fs_macos::permissions::Access;
use std::path::Path;
use ui_kit::{
    macos::{
        self,
        companion::{Companion, Event, Observation, Proxy, Spec},
    },
    theme,
};

const SETTINGS_APP: &str = "com.apple.systempreferences";

impl App {
    pub(super) fn show_access_companion(
        &mut self,
        ctx: &Context,
        bundle: Option<&Path>,
        frame: &eframe::Frame,
    ) {
        if !self.overlays.permission_guide.open {
            return;
        }
        let guide = &mut self.overlays.permission_guide.disk;
        if guide.stage != Stage::Settings {
            return;
        }
        let Some(source) = guide.source else {
            return;
        };
        let Some(panel) = guide.companion.as_mut() else {
            // A click can start guidance after the viewport has already painted.
            ctx.request_repaint_of(ViewportId::ROOT);
            return;
        };
        let gpu = frame.wgpu_render_state().expect("Folira uses Metal");
        if !panel.update_origin(ctx, gpu, source) {
            return;
        }
        let event = panel.event();

        if let Some(event) = event
            && guide.returning.is_none()
        {
            match event {
                Event::Back => guide.finish(false),
                Event::Reveal => {
                    if let Some(path) = bundle
                        && let Err(e) = macos::workspace::reveal_in_finder(&[path])
                    {
                        self.error_with(ctx, "permission", &e.into());
                    }
                }
                Event::Step(n) => guide.steps.choose(n),
                Event::Drop(accepted) => guide.steps.dropped(accepted),
            }
        }

        let guide = &mut self.overlays.permission_guide.disk;
        if guide.returning.is_none()
            && let Some(panel) = &mut guide.companion
        {
            let status = panel.observe(ctx, &guide.captions.pane_title);
            match status {
                Observation::Unavailable => {
                    guide.leave();
                    guide.feedback = Some(Feedback::OpenFailed);
                    ctx.request_repaint_of(ViewportId::ROOT);
                    return;
                }
                Observation::Visible(surfaces) => guide.steps.observe(surfaces),
                Observation::Closed | Observation::Paused => (),
            }
            let dismissed = status == Observation::Closed;
            let prompt = matches!(status, Observation::Visible(_)) && guide.steps.finished_prompt();
            let ready = ui_kit::motion::Presence::dwell(
                ctx,
                egui::Id::new("access-sheet-dismissed"),
                prompt.then_some(1),
                0.45,
            );
            if dismissed || ready.is_some() {
                if let Err(e) = self.refresh_access(ctx, false) {
                    self.error_with(ctx, "permission", &e);
                }
                self.overlays
                    .permission_guide
                    .disk
                    .finish(ready.is_some() && self.access != Access::LikelyGranted);
            }
        }
        let state = &mut self.overlays.permission_guide;
        let guide = &mut state.disk;
        if guide.render(ctx, self.state.locale.strings(), bundle) {
            let retry = guide.returning == Some(ReturnTo::Retry);
            guide.leave();
            if retry {
                guide.feedback = Some(Feedback::Waiting);
            }
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }
}

impl DiskGuide {
    pub(super) fn prepare_companion(&mut self, ctx: &Context, title: &str, s: &Strings) {
        if self.stage == Stage::Settings
            && self.companion.is_none()
            && let Some(source) = self.source
        {
            self.captions = super::steps::Captions::new(s);
            self.companion = Companion::new(ctx, title, source, SETTINGS_APP);
            if self.companion.is_none() {
                self.leave();
                self.feedback = Some(Feedback::OpenFailed);
            }
        }
    }

    fn render(&mut self, ctx: &Context, s: &Strings, bundle: Option<&Path>) -> bool {
        let Some(panel) = &mut self.companion else {
            return true;
        };

        let returning = self.returning.is_some();
        let render = |panel: &mut Companion, steps: &super::steps::Steps, standby: bool| {
            let active = steps.active();
            let mut rows: Vec<_> = steps
                .rows()
                .iter()
                .map(|step| self.captions.label(*step, s))
                .collect();
            let proxy = steps.proxy_row().and_then(|index| {
                let Some(path) = bundle else {
                    rows[index] = s.fda_no_bundle;
                    return None;
                };
                Some(Proxy {
                    index,
                    path,
                    label: path
                        .file_stem()
                        .and_then(|name| name.to_str())
                        .unwrap_or(crate::NAME),
                })
            });
            let font = (theme::look(ctx).text_size + 1.).clamp(12., 17.);
            let spec = Spec {
                title: s.perm_mode_full,
                rows: &rows,
                active,
                proxy,
                back: s.disk_back,
                width: self.captions.widths(font),
                font,
            };
            if standby {
                panel.preload(&spec);
                false
            } else {
                panel.show(ctx, &spec, returning)
            }
        };
        let done = render(panel, &self.steps, false);
        if !returning
            && panel.take_idle_slot()
            && let Some(next) = self.steps.next_layout()
        {
            render(panel, &next, true);
        }
        done
    }
}
