use super::{App, Context, DialogResult, Window, disk_location, error_text, window::Focus};
use crate::{
    browser::Model,
    i18n::Strings,
    notifications::Message,
    unified::{
        Depth, Error, Export, ExportFrom, Field, Format, Job, Location, Receipt, ResultId, Stats,
    },
};
use std::{path::PathBuf, sync::Arc};
use ui_kit::{
    components as c,
    theme::{self, Space},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum ExportKind {
    #[default]
    Results,
    Selection,
    Folder,
    Extensions,
}
impl ExportKind {
    const ALL: [Self; 4] = [
        Self::Results,
        Self::Selection,
        Self::Folder,
        Self::Extensions,
    ];
    fn label(self, s: &Strings) -> &str {
        match self {
            Self::Results => s.source_results,
            Self::Selection => s.selected_items,
            Self::Folder => s.source_folder,
            Self::Extensions => s.extensions,
        }
    }
}
pub(crate) enum Input {
    Results(ResultId),
    Selection(u64),
    Folder(Location, Depth),
    Extensions(Arc<Stats>),
}
pub(crate) struct Plan {
    source: Input,
    format: Format,
}

#[derive(PartialEq, Clone, Copy)]
pub(super) enum FileFormat {
    Csv,
    Txt,
}
impl Window {
    pub(super) fn step_export(&mut self, back: bool) {
        if self.focus == Focus::Format {
            self.format = if self.format == FileFormat::Csv {
                FileFormat::Txt
            } else {
                FileFormat::Csv
            };
        } else {
            let choices = ExportKind::ALL;
            self.kind = choices
                [(self.kind as usize + if back { choices.len() - 1 } else { 1 }) % choices.len()];
        }
    }
    fn columns(&mut self, ui: &mut egui::Ui, s: &Strings) {
        if matches!(self.kind, ExportKind::Folder | ExportKind::Extensions) {
            self.format = FileFormat::Csv;
        }
        c::setting_row(ui, s.export_format, |ui| {
            if matches!(self.kind, ExportKind::Results | ExportKind::Selection) {
                let format = ui.scope(|ui| {
                    c::segmented(
                        ui,
                        &mut self.format,
                        &[(FileFormat::Csv, "CSV"), (FileFormat::Txt, "TXT")],
                    )
                });
                if format.inner {
                    self.focus = Focus::Format;
                }
                if self.control(ui, Focus::Format, &format.response) {
                    self.step_export(false);
                }
            } else {
                c::mono(ui, "CSV");
            }
        });
        let columns = self.format == FileFormat::Csv && self.kind != ExportKind::Extensions;
        c::animated_reveal(ui, "fields", columns, |ui| {
            c::small(ui, s.export_fields);
            ui.columns(2, |cols| {
                for (i, label) in [
                    s.name,
                    s.path,
                    s.source_volume,
                    s.type_size,
                    s.logical,
                    s.allocated,
                    s.modified,
                    s.created,
                ]
                .into_iter()
                .enumerate()
                {
                    let col = &mut cols[i % 2];
                    let response = c::checkbox(col, &mut self.fields[i], label);
                    if columns
                        && self.control(col, Focus::Field(i), &response)
                        && !response.changed()
                    {
                        self.fields[i] = !self.fields[i];
                    }
                }
            });
        });
        if self.format == FileFormat::Txt {
            c::muted(ui, s.path);
        } else if self.kind == ExportKind::Extensions {
            c::muted(
                ui,
                format!(
                    "{}  ·  {}  ·  {}  ·  {}",
                    s.extensions, s.files, s.logical, s.allocated
                ),
            );
        }
    }
    pub(super) fn export_options(&mut self, ui: &mut egui::Ui, model: &Model, s: &Strings) -> bool {
        c::small(ui, s.export_source);
        let source = ui.scope(|ui| {
            c::segmented_or_menu(
                ui,
                "export-source",
                &mut self.kind,
                &ExportKind::ALL.map(|k| (k, k.label(s))),
                ui.available_width(),
            )
        });
        if source.inner {
            self.focus = Focus::Source;
        }
        if self.control(ui, Focus::Source, &source.response) {
            self.step_export(false);
        }
        let info = match self.kind {
            ExportKind::Results => super::description(&model.filter.state, s),
            ExportKind::Selection => format!(
                "{} {}",
                crate::browser::grouped(model.selected.len()),
                s.selected
            ),
            ExportKind::Folder => self.folder.as_ref().map_or_else(
                || s.no_volume.into(),
                |l| l.display_path().display().to_string(),
            ),
            ExportKind::Extensions => model.insights.extensions().map_or_else(
                || s.updating.into(),
                |stats| super::description(&stats.base, s),
            ),
        };
        c::animated_inline(ui, "source-description", &info, |ui| {
            c::tooltip(
                c::truncate_label(ui, &info, theme::palette(ui.ctx()).subtext),
                &info,
            );
        });
        c::animated_reveal(ui, "recursive", self.kind == ExportKind::Folder, |ui| {
            let r = c::checkbox(ui, &mut self.recursive, s.recursive);
            if self.kind == ExportKind::Folder
                && self.control(ui, Focus::Recursive, &r)
                && !r.changed()
            {
                self.recursive = !self.recursive;
            }
        });
        self.columns(ui, s);
        ui.add_space(Space::SM);
        let ready = match self.kind {
            ExportKind::Results => model.insights.results().is_some(),
            ExportKind::Selection => !model.selected.is_empty(),
            ExportKind::Folder => self.folder.is_some(),
            ExportKind::Extensions => model.insights.extensions().is_some(),
        };
        let enabled = ready
            && model.insights.export.is_none()
            && (self.format == FileFormat::Txt
                || self.kind == ExportKind::Extensions
                || self.fields.contains(&true));
        let submit = c::button(
            ui,
            s.export_list,
            c::ButtonSpec {
                icon: Some(c::Icon::Export),
                variant: c::Variant::Primary,
                enabled,
                ..Default::default()
            },
        );
        self.control(ui, Focus::Export, &submit) && enabled
    }
}
impl App {
    pub(super) fn export_dialog(&mut self, ctx: &Context) {
        let s = self.state.locale.strings();
        let model = &self.files.model;
        let window = &self.search;
        let Some(c) = crate::app::frame_read(ctx, &self.files.engine.catalog) else {
            return;
        };
        let source = match window.kind {
            ExportKind::Results => c
                .result_id()
                .filter(|id| id.ticket == model.ticket)
                .map(Input::Results),
            ExportKind::Selection => Some(Input::Selection(model.selected.revision())),
            ExportKind::Folder => disk_location(model, &c).map(|l| {
                Input::Folder(
                    l,
                    if window.recursive {
                        Depth::Recursive
                    } else {
                        Depth::Children
                    },
                )
            }),
            ExportKind::Extensions => model.insights.extensions().cloned().map(Input::Extensions),
        };
        drop(c);
        let Some(source) = source else {
            self.search.error = Some(s.data_changed);
            return;
        };
        let ext = if window.format == FileFormat::Txt {
            "txt"
        } else {
            "csv"
        };
        let format = if window.format == FileFormat::Txt {
            Format::Txt
        } else if window.kind == ExportKind::Extensions {
            Format::Csv(vec![])
        } else {
            Format::Csv(
                Field::ALL
                    .into_iter()
                    .zip(window.fields)
                    .filter_map(|(f, on)| on.then_some(f))
                    .collect(),
            )
        };
        let tx = self.dialogs.tx.clone();
        let repaint = ctx.clone();
        self.search.open = false;
        if !ui_kit::macos::panel::save_file(
            s.export_list,
            &format!("Folira.{ext}"),
            &[ext],
            move |chosen| {
                if let Some(path) = chosen
                    && tx
                        .send(DialogResult::List(Plan { source, format }, path))
                        .is_ok()
                {
                    repaint.request_repaint();
                }
            },
        ) {
            self.search_error(ctx, s.err_import_export);
        }
    }
    pub(in crate::app) fn start_export(&mut self, ctx: &Context, plan: Plan, destination: PathBuf) {
        let s = self.state.locale.strings();
        let model = &self.files.model;
        if model.insights.export.is_some() {
            self.search_error(ctx, s.exporting_list);
            return;
        }
        let from = match plan.source {
            Input::Results(id) => ExportFrom::Snapshot(id),
            Input::Selection(rev) if rev == model.selected.revision() => {
                ExportFrom::Selection(&model.selected)
            }
            Input::Selection(_) => {
                self.search_error(ctx, s.data_changed);
                return;
            }
            Input::Folder(location, depth) => ExportFrom::Folder(location, depth),
            Input::Extensions(stats) => ExportFrom::Extensions(stats),
        };
        match self.files.engine.jobs.export(Export {
            from,
            destination,
            format: plan.format,
        }) {
            Ok(job) => self.files.model.insights.export = Some(job),
            Err(e) => self.search_error(ctx, error_text(&e, s)),
        }
    }
    pub(super) fn poll_export(&mut self, ctx: &Context) {
        let Some(job) = &self.files.model.insights.export else {
            return;
        };
        let result = match job.finished.try_recv() {
            Ok(result) => result,
            Err(crossbeam_channel::TryRecvError::Empty) => {
                if !ui_kit::macos::is_hidden() {
                    ctx.request_repaint_after(crate::engine::BACKGROUND_REPAINT);
                }
                return;
            }
            Err(crossbeam_channel::TryRecvError::Disconnected) => Err(Error::Worker),
        };
        self.files.model.insights.export = None;
        match result {
            Ok(receipt) => self.notices.push(ctx, Message::ListExported(receipt.rows)),
            Err(Error::Cancelled) => self.notices.push(ctx, Message::ExportCancelled),
            Err(e) => self.search_error(ctx, error_text(&e, self.state.locale.strings())),
        }
    }
}
pub(crate) fn progress(ui: &mut egui::Ui, job: &Job<Receipt>, s: &Strings) -> bool {
    let n = job.progress();
    let text = format!(
        "{}  {} / {}",
        s.exporting_list,
        crate::browser::grouped(n),
        crate::browser::grouped(job.total)
    );
    c::tooltip(
        c::status_chip(ui, Some(theme::Tone::Info), &text, theme::Tone::Info, true),
        s.cancel,
    )
    .clicked()
        || c::icon_button(ui, c::Icon::Close, s.cancel, false).clicked()
}
