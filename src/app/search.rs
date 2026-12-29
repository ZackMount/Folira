pub(crate) mod advanced;

pub(super) const ADVANCED_ID: &str = "advanced-search";
pub(super) const LIBRARY_ID: &str = "search-library";
pub(super) use advanced::Window as Advanced;
mod export;
#[cfg(test)]
mod extension_tests;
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
    EditAdvanced(u64),
    DeleteAdvanced(u64),
    ClearAdvanced,
    Scope(Scope),
    Filter(FilterId),
    EditFilter(FilterId),
    CopyExpression(egui::Id, String),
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

fn volume_extension_search(
    jobs: &unified::Jobs,
    model: &crate::browser::Model,
    catalog: &crate::engine::Catalog,
    value: Vec<u8>,
) -> unified::Outcome<SearchState> {
    use crate::panels::extensions::{Distribution, distribution};

    // Use the same rows as the table and its keyboard cursor. In particular, a
    // recycled slot can already mean a different suffix in a pending projection.
    let request = model.disk.as_ref().ok_or(Error::Stale)?;
    let (rows, _) = distribution(model, catalog).ok_or(Error::Stale)?;
    let shown = match rows {
        Distribution::Projected(index, ids) => index
            .extension_id(&value)
            .is_some_and(|id| index.extension_stats()[id as usize].files != 0 && ids.contains(&id)),
        Distribution::Ready(rows) => rows.iter().any(|row| row.value == value),
    };
    if !shown {
        return Err(Error::Stale);
    }
    jobs.volume_extension(catalog, request, value)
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
    if f.original_name() != Some(f.name.as_str()) {
        return &f.name;
    }
    if let Some(preset) = f.preset {
        use crate::unified::Cleanup;
        return match preset {
            Cleanup::Code => s.code,
            Cleanup::Large => s.large,
            Cleanup::Huge => s.huge,
            Cleanup::Hogs => s.hogs,
            Cleanup::Dataless => s.dataless,
        };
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
    if !state.advanced.is_empty() && (include_text || !state.text.trim().is_empty()) {
        parts.push(if full {
            state.advanced.clone()
        } else {
            advanced::labels::chips(state, s).title.clone()
        });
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
    add_search_options(&mut parts, state, s);
    if full
        || state.sort != SearchState::default().sort
        || state.sort == fs_query::SearchSort::Relevance
    {
        parts.push(sort_label(state, s));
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

fn add_search_options(parts: &mut Vec<String>, state: &SearchState, s: &Strings) {
    if let Some(dirs) = state.effective_options().directories {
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
}

fn sort_label(state: &SearchState, s: &Strings) -> String {
    match state.sort {
        fs_query::SearchSort::Relevance => s.sort_relevance.into(),
        fs_query::SearchSort::Column(column, order) => {
            let arrow = if order == fs_index::sort::SortOrder::Asc {
                "↑"
            } else {
                "↓"
            };
            format!("{} {arrow}", col_label(column, s))
        }
    }
}

fn bookmark_summary(state: &SearchState, s: &Strings) -> (String, String) {
    let mut parts = query_parts(state, s, false, true);
    add_search_options(&mut parts, state, s);
    let mut scope = parts.remove(0);
    if matches!(state.scope, Scope::Folder(_, Depth::Recursive)) {
        scope.push_str(" · ");
        scope.push_str(s.recursive);
    }
    let details = format!("{} · {}", scope, sort_label(state, s));
    (details, parts.join(" · "))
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
            Tool::Advanced => self.open_advanced(
                ctx,
                advanced::Request::Search(self.files.model.filter.state.clone(), None),
            ),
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
                if self.search.busy() {
                    macos::focus_named(&Window::title(s));
                    return;
                }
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
                let location = if matches!(tool, Tool::Inside | Tool::Browse) {
                    Location::folder_for(v, key.entry)
                } else {
                    Location::at(v, key.entry)
                };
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
    fn extension_search(
        &self,
        ctx: &Context,
        value: Vec<u8>,
    ) -> unified::Outcome<(SearchState, Option<unified::Extension>)> {
        let model = &self.files.model;
        let jobs = &self.files.engine.jobs;
        if model.insights.origin == Origin::Volume {
            let catalog = super::frame_read(ctx, &self.files.engine.catalog).ok_or(Error::Busy)?;
            return Ok((volume_extension_search(jobs, model, &catalog, value)?, None));
        }
        let report = model.insights.extensions().ok_or(Error::Busy)?;
        let row = report
            .rows
            .iter()
            .position(|row| row.value == value)
            .ok_or(Error::Stale)?;
        // The extension text survives unrelated count changes within this view.
        if !jobs.same_view(&report.snapshot)? {
            return Err(Error::Stale);
        }
        let restore = if matches!(report.source, unified::Source::Results(_)) {
            model
                .insights
                .previous_extension
                .clone()
                .or_else(|| report.base.extension.clone())
        } else {
            None
        };
        Ok((report.find(row)?, restore))
    }

    pub(super) fn search_action(&mut self, ctx: &Context, action: Action) {
        let s = self.state.locale.strings();
        let mut state = self.files.model.filter.state.clone();
        match action {
            Action::EditAdvanced(id) => {
                self.open_advanced(ctx, advanced::Request::Search(state, Some(id)));
            }
            Action::ClearAdvanced => {
                state.clear_conditions();
                self.apply_search(ctx, state);
            }
            Action::DeleteAdvanced(id) => match state.remove_condition(id) {
                Ok(()) => self.apply_search(ctx, state),
                Err(_) => self.search_error(ctx, s.query_syntax_error_title),
            },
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
            Action::EditFilter(id) => {
                let busy = self.search.busy();
                self.search_tool(ctx, Tool::Filters);
                if !busy {
                    self.search.edit_filter(id, self.files.searches.data(), s);
                    ctx.request_repaint();
                }
            }
            Action::CopyExpression(id, text) => {
                ctx.copy_text(text);
                let feedback = ui_kit::motion::Feedback::start(ctx);
                ctx.data_mut(|d| d.insert_temp(id, feedback));
            }
            Action::Apply(state) => self.apply_search(ctx, state),
            Action::Origin(source) => {
                self.files.model.insights.origin = source;
                self.files.model.insights.reset_pick();
                self.files.model.selected.scroll_ext = Some(0);
            }
            Action::FindExtension(value) => match self.extension_search(ctx, value) {
                Ok((next, restore)) => {
                    self.apply_search(ctx, next);
                    self.files.model.insights.previous_extension = restore;
                }
                Err(e) => self.search_error(ctx, error_text(&e, s)),
            },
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
        match self.resolve_search_folder(ctx, path) {
            Ok(location) => self.search_action(
                ctx,
                Action::Scope(Scope::Folder(location, Depth::Recursive)),
            ),
            Err(error) => self.search_error(ctx, error),
        }
    }
    fn resolve_search_folder(&self, ctx: &Context, path: &Path) -> Result<Location, &'static str> {
        let s = self.state.locale.strings();
        let path = path.canonicalize().map_err(|_| s.scope_lost)?;
        let catalog = self.files.engine.catalog.clone();
        let c = super::frame_read(ctx, &catalog).ok_or(s.updating)?;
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
        match folder {
            Some((true, _, location)) => Ok(location),
            Some((false, _, _)) => Err(s.scope_off),
            None => Err(s.not_indexed),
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
