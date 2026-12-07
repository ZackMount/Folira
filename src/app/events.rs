use crate::{commands::Command, i18n::Strings, timeline::Timeline};
use anyhow::{Result, ensure};
use egui::Context;
use fs_events::{Filter, Format, Source};
use fs_macos::{
    actions,
    deep_io::{Session, Stats},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering::Relaxed},
    time::Duration,
};

#[derive(Default, Clone, PartialEq, Eq)]
pub struct Criteria {
    pub path: String,
    pub regex: bool,
    pub process: String,
    pub source: Source,
    pub mask: u32,
}
pub enum Action {
    Filter(Criteria),
    Run(Command),
    Select(Option<u64>),
    Scrolled,
    FilterFocused,
    Copy(PathBuf),
    Reveal(PathBuf),
    Search(PathBuf),
    Authorize,
    Cancel,
}
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum FilterFocus {
    #[default]
    Idle,
    Focus,
}

pub struct Monitor {
    pub criteria: Criteria,
    pub invalid: Option<String>,
    pub follow: bool,
    pub selected_seq: Option<u64>,
    pub scroll_row: Option<usize>,
    pub focus_filter: FilterFocus,
    pub stats: Arc<Stats>,
    pub stopping: bool,
    pub confirm: bool,
    session: Option<Session>,
}
impl Default for Monitor {
    fn default() -> Self {
        Self {
            criteria: Criteria::default(),
            invalid: None,
            follow: true,
            selected_seq: None,
            scroll_row: None,
            focus_filter: FilterFocus::Idle,
            stats: Arc::default(),
            stopping: false,
            confirm: false,
            session: None,
        }
    }
}
impl Monitor {
    pub fn active(&self) -> bool {
        self.session.is_some()
    }
    pub fn running(&self) -> bool {
        self.stats.running.load(Relaxed)
    }
    pub fn tick(&mut self, ctx: &Context, timeline: &mut Timeline) -> Result<Option<usize>> {
        if ui_kit::macos::presentation() != ui_kit::macos::Presentation::Occluded
            && (self.active() || timeline.exporting())
        {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        if self.session.as_ref().is_some_and(Session::finished) {
            self.shutdown()?;
            ctx.request_repaint();
        }
        timeline.exported()
    }
    pub fn shutdown(&mut self) -> Result<()> {
        self.stopping = false;
        if let Some(mut session) = self.session.take() {
            session.finish()?;
        }
        Ok(())
    }
    pub fn command(
        &mut self,
        ctx: &Context,
        timeline: &mut Timeline,
        command: Command,
        s: &Strings,
    ) -> Result<()> {
        match command {
            Command::EventPause => {
                timeline.pause()?;
            }
            Command::EventFollow => self.follow = !self.follow,
            Command::EventClear => timeline.clear()?,
            Command::Deep => {
                if let Some(session) = &self.session {
                    self.stopping = true;
                    session.stop();
                } else {
                    self.confirm = true;
                }
            }
            Command::ExportCsv | Command::ExportJson => {
                ensure!(self.invalid.is_none(), "{}", s.filter_error);
                let format = if command == Command::ExportCsv {
                    Format::Csv
                } else {
                    Format::Json
                };
                let ext = format.extension();
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter(ext, &[ext])
                    .set_file_name(format!("Folira-events.{ext}"))
                    .save_file()
                {
                    timeline.export(path, format, ctx.clone())?;
                }
            }
            _ => unreachable!("event command"),
        }
        ctx.request_repaint();
        Ok(())
    }
    pub fn apply(
        &mut self,
        ctx: &Context,
        home: &Path,
        timeline: &Timeline,
        action: Action,
    ) -> Result<Option<PathBuf>> {
        match action {
            Action::Filter(criteria) => {
                let result = Filter::new(
                    criteria.source,
                    criteria.mask,
                    &criteria.path,
                    criteria.regex,
                    &criteria.process,
                );
                self.criteria = criteria;
                match result {
                    Ok(f) => {
                        self.invalid = None;
                        timeline.filter(f)?;
                    }
                    Err(e) => self.invalid = Some(e.to_string()),
                }
            }
            Action::Select(seq) => {
                self.selected_seq = seq;
                if seq.is_some() {
                    self.follow = false;
                }
            }
            Action::Scrolled => self.scroll_row = None,
            Action::FilterFocused => self.focus_filter = FilterFocus::Idle,
            Action::Copy(path) => ctx.copy_text(path.to_string_lossy().into_owned()),
            Action::Reveal(path) => actions::reveal_in_finder(&[path])?,
            Action::Search(path) => return Ok(Some(path)),
            Action::Cancel => self.confirm = false,
            Action::Authorize => {
                self.confirm = false;
                let feed = timeline.deep.clone();
                let session = Session::start(&home.join("Library/Caches/Folira"), move |events| {
                    feed.publish(events.into(), 0);
                })?;
                self.stats = session.stats.clone();
                self.session = Some(session);
            }
            Action::Run(_) => unreachable!("routed to command table"),
        }
        ctx.request_repaint();
        Ok(None)
    }
    pub fn dialog(&self, ui: &mut egui::Ui, s: &Strings) -> Option<Action> {
        if !self.confirm {
            return None;
        }
        let p = ui_kit::tokens::palette(ui.ctx());
        ui.set_width(430.);

        ui_kit::components::wrap_label(ui, s.explanation, p.text);
        ui_kit::components::surface(
            ui,
            ui_kit::components::SurfaceKind::Inset,
            ui_kit::tokens::Space::MD,
            |ui| ui_kit::components::mono(ui, "/usr/bin/fs_usage -w -f filesys"),
        );
        ui_kit::components::confirm_buttons(ui, s.cancel, s.authorize, false).map(|yes| {
            if yes {
                Action::Authorize
            } else {
                Action::Cancel
            }
        })
    }
}
