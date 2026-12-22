use super::{
    Backend,
    index::Index,
    schema::{Args, Tool},
};
use crate::{
    engine::Filter,
    unified::{Definition, Depth, Extension, FilterId, Location, Origin, Root, Scope, SearchState},
};
use anyhow::{Context, Result, bail, ensure};
use fs_index::sort::{SortColumn, SortOrder};
use fs_query::{
    SearchSort, complete,
    executor::Generation,
    lint,
    parser::{self, Options, TypoMode},
    time::{LocalTimeSource, QueryValidity, TimeSource},
    volumes::{MergedRows, VolumeSearch},
};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const CACHE_LIFETIME: Duration = Duration::from_secs(30);
const STALE: &str = "Search snapshot changed. Restart at offset 0 without snapshot.";

pub(super) struct Cached {
    fingerprint: blake3::Hash,
    validity: QueryValidity,
    saved: Instant,
    results: Results,
}

#[derive(Clone)]
pub(super) struct Results {
    pub rows: MergedRows,
    pub snapshot: String,
    pub incomplete: bool,
}

impl Backend {
    pub async fn expire_cache(&self) {
        loop {
            self.cache_changed.notified().await;
            loop {
                let Some(deadline) = self
                    .cache
                    .lock()
                    .expect("MCP cache")
                    .as_ref()
                    .map(|c| c.saved + CACHE_LIFETIME)
                else {
                    break;
                };
                tokio::time::sleep_until(deadline.into()).await;
                let mut slot = self.cache.lock().expect("MCP cache");
                if slot
                    .as_ref()
                    .is_some_and(|c| c.saved.elapsed() >= CACHE_LIFETIME)
                {
                    *slot = None;
                }
            }
        }
    }
}

fn options(args: &Args) -> Options {
    Options {
        case: args.flag("case_sensitive", false),
        regex: args.flag("regex", false),
        fuzzy: args.flag("fuzzy", true),
        directories: match args.text("kind") {
            Some("file") => Some(false),
            Some("folder") => Some(true),
            _ => None,
        },
        typo: if args.flag("typo", false) {
            TypoMode::Edit1
        } else {
            TypoMode::Off
        },
    }
}

pub(super) fn validate(args: &Args) -> Value {
    let text = args.text("query").unwrap_or("");
    let options = options(args);
    let parsed = parser::parse_with(text, options);
    let report = lint::lint(text, options);
    let issues = report
        .diagnostics
        .iter()
        .take(24)
        .map(|d| {
            json!({"severity": if d.severity==lint::Severity::Error {"error"} else {"warning"},
                "start_byte":d.span.start, "end_byte":d.span.end,
                "issue":format!("{:?}",d.kind),
                "suggested_query":d.fix.as_ref().and_then(|f|lint::apply_text_fix(text,f))
            })
        })
        .collect::<Vec<_>>();
    let suggestions =
        complete::complete(text, text.len(), options, &[]).map_or_else(Vec::new, |menu| {
            menu.items
                .iter()
                .map(|item| complete::apply_completion(text, menu.replace_range.clone(), item).0)
                .collect::<Vec<_>>()
        });
    json!({
        "valid":parsed.is_ok() && !report.has_errors(),
        "parse_error":parsed.err().map(|e|e.to_string()),
        "diagnostics":issues, "diagnostic_count":report.diagnostics.len(),
        "completions":suggestions
    })
}

fn sort(args: &Args, text: &str) -> Result<SearchSort> {
    let key = args.text("sort").unwrap_or(if text.trim().is_empty() {
        "allocated"
    } else {
        "relevance"
    });
    let column = match key {
        "name" => SortColumn::Name,
        "path" => SortColumn::Path,
        "size" => SortColumn::LogicalSize,
        "modified" => SortColumn::Modified,
        "created" => SortColumn::Created,
        "extension" => SortColumn::Extension,
        "allocated" => SortColumn::AllocSize,
        "relevance" => {
            ensure!(
                args.text("order").is_none(),
                "Relevance is always best first. Omit order."
            );
            return Ok(SearchSort::Relevance);
        }
        _ => unreachable!("validated sort"),
    };
    let text_column = matches!(
        column,
        SortColumn::Name | SortColumn::Path | SortColumn::Extension
    );
    Ok(SearchSort::Column(column, direction(args, text_column)))
}

pub(super) fn direction(args: &Args, ascending: bool) -> SortOrder {
    if args.text("order").map_or(ascending, |s| s == "asc") {
        SortOrder::Asc
    } else {
        SortOrder::Desc
    }
}

impl Index<'_> {
    pub fn filters(&self) -> std::borrow::Cow<'_, [Definition]> {
        if self.access.desktop.library {
            self.view.library.filters().into()
        } else {
            FilterId::defaults().into()
        }
    }

    fn requested_scope(&self, args: &Args) -> Result<Scope> {
        if let Some(path) = args.text("folder").or_else(|| args.text("path")) {
            ensure!(
                args.paths("roots").is_none(),
                "Choose either folder or roots."
            );
            let key = self.key(path)?;
            let v = self.catalog.volumes[&key.volume].index();
            ensure!(v.is_dir(key.entry), "Expected an indexed folder.");
            let recursive = args.flag("recursive", args.text("path").is_none());
            return Ok(Scope::Folder(
                Location::at(v, key.entry),
                if recursive {
                    Depth::Recursive
                } else {
                    Depth::Children
                },
            ));
        }
        ensure!(
            !args.keys().any(|k| k == "recursive"),
            "recursive requires folder."
        );
        if let Some(paths) = args.paths("roots") {
            let mut roots = Vec::new();
            for path in paths {
                if let Some(folder) = &self.access.folder {
                    ensure!(
                        folder.display_path() == std::path::Path::new(path),
                        "Unknown authorized root."
                    );
                    continue;
                }
                let key = self.key(path)?;
                ensure!(
                    key.entry == fs_index::EntryId::ROOT,
                    "Use folder for a subdirectory."
                );
                let root = Root::capture(self.catalog.volumes[&key.volume].index());
                if !roots.contains(&root) {
                    roots.push(root);
                }
            }
            if !roots.is_empty() {
                return Ok(Scope::Volumes(roots));
            }
        }
        Ok(self.scope())
    }

    pub fn history_prefix(&self) -> String {
        format!(
            "{:x}-{:x}-",
            self.epoch,
            self.view.library.history_revision()
        )
    }

    pub fn request(&self, tool: Tool, args: &Args) -> Result<SearchState> {
        let current = args.flag("current", false);
        let bookmark = args.number("bookmark_id");
        let history = args.text("history_id");
        if current || bookmark.is_some() || history.is_some() {
            ensure!(
                u8::from(current) + u8::from(bookmark.is_some()) + u8::from(history.is_some()) == 1
                    && args.keys().all(|k| matches!(
                        k,
                        "current"
                            | "bookmark_id"
                            | "history_id"
                            | "offset"
                            | "limit"
                            | "snapshot"
                            | "by"
                            | "format"
                            | "name"
                    ) || (k == "order" && tool == Tool::Extensions)),
                "Use one saved search without extra search options."
            );
            if let Some(id) = history {
                let row = id
                    .strip_prefix(&self.history_prefix())
                    .context("History changed. Request folira_history again.")?
                    .parse::<usize>()?;
                return self
                    .view
                    .library
                    .history()
                    .get(row)
                    .cloned()
                    .context("Unknown history entry.");
            }
            return match bookmark {
                Some(id) => self
                    .view
                    .library
                    .bookmark(id)
                    .cloned()
                    .map_err(|_| anyhow::anyhow!("Unknown bookmark.")),
                None => self.view.current.clone().context("No current search."),
            };
        }
        let text = args.text("query").unwrap_or("");
        let mut state = SearchState {
            text: text.into(),
            advanced: String::new(),
            options: options(args),
            sort: if matches!(tool, Tool::Space | Tool::Extensions) {
                SearchSort::Column(SortColumn::AllocSize, SortOrder::Desc)
            } else {
                sort(args, text)?
            },
            scope: self.requested_scope(args)?,
            filter: None,
            extension: None,
        };
        if let Some(name) = args.text("filter") {
            let filters = self.filters();
            let item = filters
                .iter()
                .find(|f| f.name == name)
                .context("Unknown filter. Check folira_filters.")?;
            if item.id != FilterId::All {
                state.filter = Some(item.clone());
            }
        }
        if let Some(ext) = args.text("extension") {
            ensure!(
                !ext.starts_with('.') && !ext.contains('/'),
                "Use an extension without a dot or path."
            );
            state.extension = Some(Extension {
                origin: Origin::Results,
                value: fs_index::fold(ext.as_bytes()),
            });
        }
        Ok(state)
    }

    pub fn resolve(&self, state: &SearchState) -> Result<crate::unified::Resolution> {
        let mut filter = Filter {
            state: state.clone(),
            enabled: self.enabled.iter().copied().collect(),
        };
        let scope = filter.resolve(&self.catalog);
        if let Some(reason) = scope.unavailable {
            bail!("Search scope unavailable ({reason:?}).")
        }
        ensure!(!scope.bindings.is_empty(), "No index ready in scope.");
        Ok(scope)
    }

    pub fn fingerprint(
        &self,
        state: &SearchState,
        scope: &crate::unified::Resolution,
    ) -> Result<blake3::Hasher> {
        let mut hash = blake3::Hasher::new();
        hash.update(&self.epoch.to_le_bytes());
        hash.update(&serde_json::to_vec(state)?);
        hash.update(&self.catalog.policy.to_le_bytes());
        for binding in &scope.bindings {
            hash.update(&binding.volume.0.to_le_bytes());
            hash.update(&binding.revision.0.to_le_bytes());
            hash.update(&binding.revision.1.to_le_bytes());
            hash.update(
                &self.catalog.volumes[&binding.volume]
                    .index()
                    .trash_epoch()
                    .to_le_bytes(),
            );
        }
        Ok(hash)
    }

    pub fn search(
        &self,
        backend: &Backend,
        state: &SearchState,
        args: &Args,
        cancel: &Arc<Generation>,
    ) -> Result<Results> {
        let scope = self.resolve(state)?;
        let hash = self.fingerprint(state, &scope)?;
        let fingerprint = hash.finalize();
        let snapshot = args.text("snapshot");
        let incomplete = scope.incomplete || self.incomplete;
        {
            let mut slot = backend.cache.lock().expect("MCP cache");
            if let Some(cached) = slot.as_mut()
                && cached.fingerprint == fingerprint
                && cached.saved.elapsed() < CACHE_LIFETIME
                && (!cached.validity.relative || !cached.validity.is_stale(LocalTimeSource.now()))
            {
                ensure!(snapshot.is_none_or(|s| s == cached.results.snapshot), STALE);
                cached.saved = Instant::now();
                return Ok(Results {
                    incomplete,
                    ..cached.results.clone()
                });
            }
            *slot = None;
        }
        let query = compile(state)?;
        let validity = query.validity();
        let stamp = stamp(hash, validity, snapshot)?;
        let rows = VolumeSearch::default().prepare_domains(
            scope
                .bindings
                .iter()
                .map(|b| (self.catalog.volumes[&b.volume].index(), b.domain)),
            &query,
            state.sort,
            cancel,
            0,
        )?;
        cancel.check(0)?;
        let results = Results {
            rows,
            snapshot: stamp,
            incomplete,
        };
        if results.rows.len() > args.limit() {
            *backend.cache.lock().expect("MCP cache") = Some(Cached {
                fingerprint,
                validity,
                saved: Instant::now(),
                results: results.clone(),
            });
            backend.cache_changed.notify_one();
        }
        Ok(results)
    }
}

pub(super) fn compile(state: &SearchState) -> Result<parser::Query> {
    Ok(parser::combined_at(
        &state.text,
        state.effective_options(),
        &state.expression(),
        state.extension.as_ref().map(|e| e.value.as_slice()),
        &LocalTimeSource,
    )?)
}

pub(super) fn stamp(
    mut hash: blake3::Hasher,
    validity: QueryValidity,
    snapshot: Option<&str>,
) -> Result<String> {
    if validity.relative {
        hash.update(&validity.parsed_at.to_le_bytes());
        hash.update(&validity.tz_offset_secs.to_le_bytes());
    }
    let stamp = hash.finalize().to_hex().to_string();
    ensure!(snapshot.is_none_or(|s| s == stamp), STALE);
    Ok(stamp)
}
