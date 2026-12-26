//! Non-blocking native macOS open/save dialog orchestration.
//!
//! Dispatches `NSOpenPanel` / `NSSavePanel` sheets asynchronously via `ui_kit::macos::panel`
//! and drains completed paths back into `App` during `App::background`, completely avoiding
//! synchronous `runModal` event-loop nesting inside `winit::EventHandler::handle_event`.

use super::{App, Context, Panel};
use crate::notifications::Message;
use crossbeam_channel::{Receiver, Sender, unbounded};
use fs_events::Format;
use std::path::PathBuf;
use ui_kit::{
    macos::{panel, pasteboard},
    theme,
    tiles::LayoutBundle,
};

pub(super) enum DialogResult {
    McpFolder(u64, Option<PathBuf>),
    McpKey {
        ticket: u64,
        original: Option<String>,
        result: anyhow::Result<Option<super::mcp::KeyResult>>,
    },
    SearchFolder(PathBuf),
    AdvancedFolder(u64, Option<PathBuf>),
    List(Box<super::search::Plan>, PathBuf),
    ExclusionFolder(PathBuf),
    ColorExport(PathBuf),
    ColorImport(PathBuf),
    LayoutExport {
        indices: Vec<usize>,
        path: PathBuf,
    },
    LayoutImport {
        replace: bool,
        path: PathBuf,
    },
    ShareFolder(PathBuf),
    EventsExport {
        format: Format,
        path: PathBuf,
    },
    PasteDone {
        cut_revision: Option<isize>,
        result: std::io::Result<fs_macos::actions::BatchOutcome<PathBuf>>,
    },
}

pub(super) struct DialogQueue {
    pub(super) tx: Sender<DialogResult>,
    rx: Receiver<DialogResult>,
    moving: Option<isize>,
}

impl Default for DialogQueue {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self {
            tx,
            rx,
            moving: None,
        }
    }
}

impl App {
    pub(super) fn pick_exclusion_folder(&self, ctx: &Context) {
        let tx = self.dialogs.tx.clone();
        let repaint = ctx.clone();
        let _ = panel::pick_directory("", move |chosen| {
            if let Some(dir) = chosen {
                let _ = tx.send(DialogResult::ExclusionFolder(dir));
                repaint.request_repaint();
            }
        });
    }

    pub(super) fn export_colors_dialog(&self, ctx: &Context) {
        let tx = self.dialogs.tx.clone();
        let repaint = ctx.clone();
        let _ = panel::save_file("", "Folira-Colors.json", &["json"], move |chosen| {
            if let Some(path) = chosen {
                let _ = tx.send(DialogResult::ColorExport(path));
                repaint.request_repaint();
            }
        });
    }

    pub(super) fn import_colors_dialog(&self, ctx: &Context) {
        let tx = self.dialogs.tx.clone();
        let repaint = ctx.clone();
        let _ = panel::pick_file("", &["json"], move |chosen| {
            if let Some(path) = chosen {
                let _ = tx.send(DialogResult::ColorImport(path));
                repaint.request_repaint();
            }
        });
    }

    pub(super) fn export_layouts_dialog(&self, ctx: &Context, indices: Vec<usize>) {
        let tx = self.dialogs.tx.clone();
        let repaint = ctx.clone();
        let _ = panel::save_file("", "Folira-Layouts.json", &["json"], move |chosen| {
            if let Some(path) = chosen {
                let _ = tx.send(DialogResult::LayoutExport { indices, path });
                repaint.request_repaint();
            }
        });
    }

    pub(super) fn import_layouts_dialog(&self, ctx: &Context, replace: bool) {
        let tx = self.dialogs.tx.clone();
        let repaint = ctx.clone();
        let _ = panel::pick_file("", &["json"], move |chosen| {
            if let Some(path) = chosen {
                let _ = tx.send(DialogResult::LayoutImport { replace, path });
                repaint.request_repaint();
            }
        });
    }

    pub(super) fn pick_share_folder_dialog(&self, ctx: &Context) {
        let tx = self.dialogs.tx.clone();
        let repaint = ctx.clone();
        let _ = panel::pick_directory("", move |chosen| {
            if let Some(path) = chosen {
                let _ = tx.send(DialogResult::ShareFolder(path));
                repaint.request_repaint();
            }
        });
    }

    pub(super) fn export_events_dialog(&self, ctx: &Context, format: Format) {
        let tx = self.dialogs.tx.clone();
        let repaint = ctx.clone();
        let ext = format.extension();
        let default_name = format!("Folira-events.{ext}");
        let _ = panel::save_file("", &default_name, &[ext], move |chosen| {
            if let Some(path) = chosen {
                let _ = tx.send(DialogResult::EventsExport { format, path });
                repaint.request_repaint();
            }
        });
    }

    pub(super) fn start_paste_files(&mut self, ctx: &Context) -> anyhow::Result<()> {
        let s = self.state.locale.strings();
        let dest_dir = self.files.paste_destination(s)?;
        let clip = pasteboard::read_files(super::CUT_MARKER)?;
        anyhow::ensure!(!clip.paths.is_empty(), "{}", s.clipboard_empty);
        let revision = clip.cut.as_ref().map(|(id, _)| *id);
        if revision.is_some() && revision == self.dialogs.moving {
            return Ok(());
        }
        let tx = self.dialogs.tx.clone();
        let repaint = ctx.clone();
        std::thread::Builder::new()
            .name("folira-paste".into())
            .spawn(move || {
                let result = super::files::cut::sources(
                    clip.paths,
                    clip.cut.as_ref().map(|(_, text)| text.as_str()),
                )
                .and_then(|sources| {
                    fs_macos::actions::paste_sources_into_dir(
                        &sources,
                        &dest_dir,
                        revision.is_some(),
                        &std::sync::atomic::AtomicBool::new(false),
                    )
                });
                if tx
                    .send(DialogResult::PasteDone {
                        cut_revision: revision,
                        result,
                    })
                    .is_ok()
                {
                    repaint.request_repaint();
                }
            })?;
        if revision.is_some() {
            self.dialogs.moving = revision;
        }
        Ok(())
    }

    pub(super) fn poll_dialogs(&mut self, ctx: &Context) {
        let results: Vec<DialogResult> = self.dialogs.rx.try_iter().collect();
        if results.is_empty() {
            return;
        }
        for result in results {
            self.handle_dialog_result(ctx, result);
        }
        ctx.request_repaint();
    }

    fn handle_dialog_result(&mut self, ctx: &Context, result: DialogResult) {
        match result {
            DialogResult::McpFolder(ticket, path) => self.mcp_folder(ticket, path.as_deref()),
            DialogResult::McpKey {
                ticket,
                original,
                result,
            } => self.finish_mcp(ctx, ticket, original.as_deref(), result),
            DialogResult::AdvancedFolder(ticket, path) => {
                self.advanced_folder(ctx, ticket, path.as_deref());
            }
            DialogResult::SearchFolder(path) => self.folder_chosen(ctx, &path),
            DialogResult::List(plan, path) => self.start_export(ctx, *plan, path),
            DialogResult::ExclusionFolder(dir) => {
                if let Some(raw) = dir.to_str() {
                    self.state.exclusions.append_path(raw, &self.home);
                }
            }
            DialogResult::ColorExport(path) => self.finish_color_export(ctx, &path),
            DialogResult::ColorImport(path) => self.finish_color_import(ctx, &path),
            DialogResult::LayoutExport { indices, path } => {
                self.finish_layout_export(ctx, &indices, &path);
            }
            DialogResult::LayoutImport { replace, path } => {
                self.finish_layout_import(ctx, replace, &path);
            }
            DialogResult::ShareFolder(path) => {
                if self.sharing.server.is_some() {
                    let msg = anyhow::anyhow!(self.state.locale.strings().stop_first);
                    self.error_with(ctx, "share", &msg);
                } else if let Err(e) = self.sharing.propose(&path) {
                    self.error_with(ctx, "share", &e);
                }
            }
            DialogResult::EventsExport { format, path } => {
                if let Err(e) = self.files.engine.timeline.export(path, format, ctx.clone()) {
                    self.error_with(ctx, "events", &e);
                }
            }
            DialogResult::PasteDone {
                cut_revision,
                result,
            } => {
                if self.dialogs.moving == cut_revision {
                    self.dialogs.moving = None;
                }
                let moved = cut_revision.is_some();
                let s = self.state.locale.strings();
                match result {
                    Ok(outcome) => {
                        if let Some(revision) = cut_revision
                            && outcome.is_complete()
                        {
                            pasteboard::clear_if_unchanged(revision);
                        }
                        let done = outcome.succeeded.len();
                        if outcome.is_complete() {
                            if done > 0 {
                                self.notices
                                    .push(ctx, Message::Pasted { count: done, moved });
                            }
                        } else if done > 0 && !outcome.failed.is_empty() {
                            self.notices.push(
                                ctx,
                                crate::notifications::batch_partial_notice(
                                    "paste",
                                    done,
                                    &outcome.failed,
                                    s,
                                ),
                            );
                        } else if let Some(first) = outcome.failed.first() {
                            let reason =
                                crate::notifications::failure_reason_label(first.reason, s);
                            let detail = outcome
                                .summary_error()
                                .map_or_else(|| first.message.clone(), |e| e.to_string());
                            let has_log =
                                crate::logging::record_error_detail("paste", &detail).is_some();
                            self.notices.push(
                                ctx,
                                Message::Error {
                                    summary: reason.into(),
                                    has_log,
                                },
                            );
                        } else if !outcome.cancelled.is_empty() {
                            self.notices.push(ctx, Message::Cancelled);
                        }
                    }
                    Err(e) => self.error_with(ctx, "paste", &e.into()),
                }
            }
        }
    }

    fn finish_color_export(&mut self, ctx: &Context, path: &std::path::Path) {
        let preset = theme::ColorPresetFile::new(
            self.state.look.mode,
            self.state.look.accent,
            self.state.colors.clone(),
        );
        match serde_json::to_vec_pretty(&preset)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| std::fs::write(path, bytes).map_err(anyhow::Error::from))
        {
            Ok(()) => self.notices.push(ctx, Message::ColorsExported),
            Err(e) => self.error_with(ctx, "import_export", &e),
        }
    }

    fn finish_color_import(&mut self, ctx: &Context, path: &std::path::Path) {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(ToOwned::to_owned);
        let res = std::fs::read(path)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| {
                serde_json::from_slice::<theme::ColorPresetFile>(&bytes)
                    .map_err(anyhow::Error::from)
            })
            .and_then(|preset| {
                anyhow::ensure!(preset.valid(), "Unsupported color preset version");
                self.state.look.mode = preset.mode;
                if preset.colors.is_empty() {
                    self.state.select_builtin_accent(preset.accent);
                } else {
                    self.state
                        .add_imported_color_preset(stem, preset.accent, preset.colors);
                }
                Ok(())
            });
        match res {
            Ok(()) => self.notices.push(ctx, Message::ColorsImported),
            Err(e) => self.error_with(ctx, "import_export", &e),
        }
    }

    fn finish_layout_export(&mut self, ctx: &Context, indices: &[usize], path: &std::path::Path) {
        let bundle = self.state.tiles.export_bundle(indices);
        let count = bundle.layouts.len();
        match serde_json::to_vec_pretty(&bundle)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| std::fs::write(path, bytes).map_err(anyhow::Error::from))
        {
            Ok(()) => self.notices.push(ctx, Message::LayoutsExported(count)),
            Err(e) => self.error_with(ctx, "import_export", &e),
        }
    }

    fn finish_layout_import(&mut self, ctx: &Context, replace: bool, path: &std::path::Path) {
        let res = std::fs::read(path)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| {
                serde_json::from_slice::<LayoutBundle<Panel>>(&bytes).map_err(anyhow::Error::from)
            })
            .and_then(|bundle| {
                self.state
                    .tiles
                    .import_bundle(bundle, replace)
                    .map_err(|msg| anyhow::anyhow!(msg))
            });
        match res {
            Ok(count) => self.notices.push(ctx, Message::LayoutsImported(count)),
            Err(e) => self.error_with(ctx, "import_export", &e),
        }
    }
}
