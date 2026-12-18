mod export;
mod tasks;
mod window;
use super::{App, Context, dialogs::DialogResult};
use crate::{
    browser::{InputFocus, Op},
    commands::{Panel, SearchTool as Tool},
    disk::Metric,
    i18n::Strings,
    notifications::Message,
    unified::{self, Depth, Error, FilterId, Location, Origin, Scope, SearchState, Unavailable},
};
pub(crate) use export::{ExportKind, Plan, progress};
use fs_index::{EntryId, sort::SortColumn};
use std::{os::unix::ffi::OsStrExt, path::Path};
pub(crate) use tasks::{Demand, Insights, disk_location};
use ui_kit::macos;
pub(super) use window::{Page, Window};

pub enum Action {
    Scope(Scope),
    Filter(FilterId),
    Apply(SearchState),
    Origin(Origin),
    FindExtension(Vec<u8>),
    ClearExtension,
    CloseOutside,
    Framed,
    StopExport,
    Export(ExportKind),
}
impl Action {
    pub(crate) fn op(self) -> Op {
        Op::Search(Box::new(self))
    }
}

pub(crate) fn unavailable(reason: Unavailable, s: &Strings) -> &'static str {
    match reason {
        Unavailable::Offline => s.vol_err_unavailable,
        Unavailable::Disabled => s.scope_off,
        Unavailable::Denied => s.vol_err_permission,
        Unavailable::Excluded => s.vol_err_excluded,
        Unavailable::NeedsRescan => s.vol_err_generic,
        Unavailable::Missing | Unavailable::Replaced => s.err_not_found,
        Unavailable::Ambiguous | Unavailable::NotDirectory | Unavailable::EmptyScope => {
            s.scope_lost
        }
    }
}
pub(crate) fn error_text(e: &Error, s: &Strings) -> &'static str {
    match e {
        Error::Unavailable(reason) => unavailable(*reason, s),
        Error::Stale => s.data_changed,
        Error::Busy | Error::Hidden => s.updating,
        Error::Io(std::io::ErrorKind::AlreadyExists) => s.export_exists,
        Error::Io(std::io::ErrorKind::PermissionDenied) => s.err_permission_denied,
        Error::Io(std::io::ErrorKind::NotFound) => s.err_not_found,
        Error::Io(_) | Error::Worker => s.err_import_export,
        Error::Invalid => s.err_invalid_input,
        Error::Cancelled => s.export_cancelled,
    }
}
pub(crate) fn filter_name<'a>(f: &'a unified::Definition, s: &Strings) -> &'a str {
    if f.id.original_name() != Some(f.name.as_str()) {
        return &f.name;
    }
    match f.id {
        FilterId::All => s.all_types,
        FilterId::Applications => s.apps,
        FilterId::Documents => s.perm_folder_documents,
        FilterId::Images => s.images,
        FilterId::Audio => s.audio,
        FilterId::Videos => s.video,
        FilterId::Archives => s.archives,
        FilterId::Folders => s.folders,
        FilterId::Custom(_) => &f.name,
    }
}
pub(crate) fn scope_name(scope: &Scope, s: &Strings, full: bool) -> String {
    let path_name = |path: &Path| {
        if full {
            path.display().to_string()
        } else {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned()
        }
    };
    match scope {
        Scope::Global => s.everywhere.into(),
        Scope::Volumes(roots) => roots
            .iter()
            .map(|r| path_name(Path::new(std::ffi::OsStr::from_bytes(&r.mount))))
            .collect::<Vec<_>>()
            .join(if full { "\n" } else { " + " }),
        Scope::Folder(location, depth) => {
            let path = path_name(location.display_path());
            if full || *depth == Depth::Children {
                format!(
                    "{} · {}",
                    path,
                    if *depth == Depth::Children {
                        s.direct_only
                    } else {
                        s.recursive
                    }
                )
            } else {
                path
            }
        }
        Scope::Exact(location) => path_name(location.display_path()),
    }
}
pub(crate) fn col_label(col: SortColumn, strings: &Strings) -> &'static str {
    match col {
        SortColumn::Name => strings.name,
        SortColumn::Path => strings.path,
        SortColumn::LogicalSize => strings.logical,
        SortColumn::AllocSize => strings.allocated,
        SortColumn::Created => strings.created,
        SortColumn::Modified => strings.modified,
        SortColumn::Extension => strings.extension,
    }
}

pub(crate) fn description(state: &SearchState, s: &Strings) -> String {
    query_parts(state, s, false, true).join(" · ")
}

fn query_parts(state: &SearchState, s: &Strings, full: bool, include_text: bool) -> Vec<String> {
    let mut parts = vec![scope_name(&state.scope, s, full)];
    if let Some(f) = &state.filter {
        parts.push(filter_name(f, s).into());
    }
    if let Some(e) = &state.extension {
        parts.push(extension_label(&e.value, s));
    }
    if include_text && !state.text.is_empty() {
        parts.push(state.text.clone());
    }
    parts
}

pub(crate) fn saved_details(
    state: &SearchState,
    s: &Strings,
    full: bool,
    include_text: bool,
) -> String {
    let mut parts = query_parts(state, s, full, include_text);
    if let Some(dirs) = state.options.directories {
        parts.push(
            if dirs {
                s.filter_show_folders
            } else {
                s.filter_show_files
            }
            .into(),
        );
    }
    if state.options.regex {
        parts.push(".*".into());
    }
    if state.options.case {
        parts.push("Aa".into());
    }
    match state.sort {
        fs_query::SearchSort::Relevance => parts.push(s.sort_relevance.into()),
        fs_query::SearchSort::Column(column, order)
            if full || state.sort != SearchState::default().sort =>
        {
            let arrow = if order == fs_index::sort::SortOrder::Asc {
                "↑"
            } else {
                "↓"
            };
            parts.push(format!("{} {arrow}", col_label(column, s)));
        }
        fs_query::SearchSort::Column(..) => {}
    }
    if full {
        if state.options.fuzzy {
            parts.push(s.pinyin_fuzzy_search.into());
        }
        if state.options.typo.is_enabled() {
            parts.push(s.ac_typo.into());
        }
        if let Some(f) = &state.filter {
            parts.push(f.expression.clone());
        }
    }
    parts.join(" · ")
}
pub(crate) fn extension_label(ext: &[u8], s: &Strings) -> String {
    if ext.is_empty() {
        s.no_ext.into()
    } else {
        format!(".{}", String::from_utf8_lossy(ext))
    }
}

impl App {
    pub(super) fn commit_search_history(&mut self, ctx: &Context) {
        if !self.ime.is_composing()
            && let Err(e) = self.files.finish_history()
        {
            crate::logging::warn("search_history", &format!("{e:?}"));
            self.search_error(ctx, self.state.locale.strings().library_error);
        }
    }
    fn search_error(&mut self, ctx: &Context, text: &str) {
        self.notices.push(
            ctx,
            Message::Error {
                summary: text.into(),
                has_log: false,
            },
        );
    }
    pub(super) fn search_tool(&mut self, ctx: &Context, tool: Tool) {
        let s = self.state.locale.strings();
        match tool {
            Tool::Global => self.search_action(ctx, Action::Scope(Scope::Global)),
            Tool::Folder => {
                let tx = self.dialogs.tx.clone();
                let repaint = ctx.clone();
                if !macos::panel::pick_directory(s.scope_label, move |result| {
                    if let Some(path) = result
                        && tx.send(DialogResult::SearchFolder(path)).is_ok()
                    {
                        repaint.request_repaint();
                    }
                }) {
                    self.search_error(ctx, s.scope_lost);
                }
            }
            Tool::Filters | Tool::History | Tool::Bookmarks | Tool::Save | Tool::Export => {
                self.commit_search_history(ctx);
                crate::panels::search::autocomplete_dismiss(ctx);
                if tool == Tool::Export {
                    self.search.kind = match self.state.tiles.focused() {
                        Some(Panel::Extensions) => ExportKind::Extensions,
                        Some(Panel::Tree | Panel::Map) => ExportKind::Folder,
                        Some(Panel::Inspector) => ExportKind::Selection,
                        _ => ExportKind::Results,
                    };
                }
                self.search
                    .show_page(tool, &self.files.model, self.files.searches.data(), s);
                macos::focus_named(&Window::title(s));
            }
            Tool::Inside | Tool::Browse | Tool::Locate | Tool::Exact => {
                let catalog = self.files.engine.catalog.clone();
                let Some(c) = super::frame_read(ctx, &catalog) else {
                    return;
                };
                let Some(key) = self.files.model.selected.primary_current(&c) else {
                    self.search_error(ctx, s.selection);
                    return;
                };
                let v = c.volumes[&key.volume].index();
                let id = if matches!(tool, Tool::Inside | Tool::Browse) && !v.is_dir(key.entry) {
                    v.parent(key.entry)
                } else {
                    key.entry
                };
                let location = Location::at(v, id);
                drop(c);
                match tool {
                    Tool::Inside => self.search_action(
                        ctx,
                        Action::Scope(Scope::Folder(location, Depth::Recursive)),
                    ),
                    Tool::Browse => {
                        let col = if self
                            .files
                            .model
                            .disk
                            .as_ref()
                            .is_some_and(|d| d.metric == Metric::Logical)
                        {
                            SortColumn::LogicalSize
                        } else {
                            SortColumn::AllocSize
                        };
                        self.apply_search(
                            ctx,
                            SearchState::browse(location, Depth::Recursive, col),
                        );
                    }
                    Tool::Exact => self.apply_search(ctx, SearchState::exact(location)),
                    Tool::Locate => {
                        self.files.model.insights.locate(location);
                        self.focus_panel(Panel::Search);
                        self.files.model.input_focus = InputFocus::Blur;
                    }
                    _ => unreachable!(),
                }
            }
        }
        ctx.request_repaint();
    }
    fn apply_search(&mut self, ctx: &Context, state: SearchState) {
        if let Err(e) = self.present_search(ctx, state) {
            self.error(ctx, &e);
        } else {
            self.files.history_edited(ctx);
        }
    }
    pub(super) fn present_search(
        &mut self,
        ctx: &Context,
        state: SearchState,
    ) -> anyhow::Result<()> {
        self.files.model.insights.previous_extension = None;
        unified::apply(&mut self.files, state)?;
        self.sync_saved_search_sort();
        self.focus_panel(Panel::Search);
        self.files.model.input_focus = InputFocus::FocusEnd;
        self.nav.search = super::navigation::SearchFocus::Input;
        ctx.request_repaint();
        Ok(())
    }
    pub(super) fn search_action(&mut self, ctx: &Context, action: Action) {
        let s = self.state.locale.strings();
        let mut state = self.files.model.filter.state.clone();
        match action {
            Action::Scope(scope) => {
                state.set_scope(scope);
                self.apply_search(ctx, state);
            }
            Action::Filter(id) => {
                if self.files.searches.data().activate(&mut state, id).is_err() {
                    self.search_error(ctx, s.query_syntax_error_title);
                } else {
                    self.apply_search(ctx, state);
                }
            }
            Action::Apply(state) => self.apply_search(ctx, state),
            Action::Origin(source) => {
                self.files.model.insights.origin = source;
                self.files.model.insights.reset_pick();
                self.files.model.extension = None;
                self.files.model.selected.scroll_ext = Some(0);
            }
            Action::FindExtension(value) => {
                let Some(report) = self.files.model.insights.extensions() else {
                    self.search_error(ctx, s.updating);
                    return;
                };
                let next = report
                    .rows
                    .iter()
                    .position(|row| row.value == value)
                    .ok_or(Error::Stale)
                    .and_then(|i| {
                        // This constructs a new query from the extension text. Index edits
                        // may change the count while the user double-clicks the same row.
                        if !self.files.engine.jobs.same_view(&report.snapshot)? {
                            return Err(Error::Stale);
                        }
                        report.find(i)
                    });
                match next {
                    Ok(next) => {
                        let restore = if matches!(report.source, unified::Source::Results(_)) {
                            self.files
                                .model
                                .insights
                                .previous_extension
                                .clone()
                                .or_else(|| report.base.extension.clone())
                        } else {
                            None
                        };
                        self.apply_search(ctx, next);
                        self.files.model.insights.previous_extension = restore;
                    }
                    Err(e) => self.search_error(ctx, error_text(&e, s)),
                }
            }
            Action::ClearExtension => {
                state.extension = self.files.model.insights.previous_extension.take();
                self.apply_search(ctx, state);
            }
            Action::Framed => self.files.model.insights.frame_target = None,
            Action::CloseOutside => self.files.model.insights.outside = None,
            Action::Export(kind) => {
                self.search_tool(ctx, Tool::Export);
                self.search.kind = kind;
            }
            Action::StopExport => {
                if let Some(job) = &self.files.model.insights.export {
                    job.cancel();
                }
            }
        }
        ctx.request_repaint();
    }
    pub(super) fn folder_chosen(&mut self, ctx: &Context, path: &Path) {
        let s = self.state.locale.strings();
        let Ok(path) = path.canonicalize() else {
            self.search_error(ctx, s.scope_lost);
            return;
        };
        let catalog = self.files.engine.catalog.clone();
        let Some(c) = super::frame_read(ctx, &catalog) else {
            return;
        };
        let folder = c
            .volumes
            .values()
            .filter_map(|l| {
                let v = l.index();
                let Ok(suffix) = path.strip_prefix(&v.volume.mount) else {
                    return None;
                };
                let id = suffix
                    .iter()
                    .try_fold(EntryId::ROOT, |p, n| v.child(p, n.as_bytes()))?;
                v.is_dir(id).then(|| {
                    (
                        self.files.model.filter.enabled.contains(&v.volume.id),
                        v.volume.mount.components().count(),
                        Location::at(v, id),
                    )
                })
            })
            .max_by_key(|(enabled, n, _)| (*enabled, *n));
        drop(c);
        if let Some((_, _, location)) = folder {
            self.search_action(
                ctx,
                Action::Scope(Scope::Folder(location, Depth::Recursive)),
            );
        } else {
            self.search_error(ctx, s.not_indexed);
        }
    }
}

#[cfg(test)]
pub(crate) fn poll_disk_insights(
    ctx: &Context,
    engine: &crate::engine::Engine,
    model: &mut crate::browser::Model,
) {
    let demand = Demand::new(
        model,
        &Window::default(),
        &|p| matches!(p, Panel::Tree | Panel::Map | Panel::Extensions),
        false,
    );
    tasks::poll_insights(ctx, engine, model, demand);
}
