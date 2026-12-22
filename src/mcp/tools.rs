use super::{
    Action, Client, Pending, Reply, activity, analysis,
    content::{self, Target},
    index::Index,
    query, reference,
    schema::{Args, Tool},
    stats,
};
use crate::unified::{Depth, Scope, SearchState};
use anyhow::{Context, Result, ensure};
use fs_query::{SearchSort, executor::Generation};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

impl Client {
    pub(super) fn check_access(&self, cancel: &Arc<Generation>) -> Result<()> {
        let revision = self.backend.view.read().expect("MCP view").revision;
        self.dispatch(Action::CheckAccess, cancel, self.backend.policy(), revision)?;
        Ok(())
    }

    pub fn execute(&self, tool: Tool, args: &Args, cancel: &Arc<Generation>) -> Result<Value> {
        cancel.check(0)?;
        if tool == Tool::Help {
            return Ok(json!({"syntax":reference::SYNTAX}));
        }
        if tool == Tool::Validate {
            return Ok(query::validate(args));
        }
        let index = self.index()?;
        let policy = index.catalog.policy;
        let revision = index.view.revision;
        if tool.needs_index() {
            index.require_ready()?;
        }
        let result = match tool {
            Tool::Status => {
                let phase = self.backend.phase();
                let unavailable = index.enabled.is_empty();
                let mut status = index.status(cancel)?;
                status["index_state"] = match phase {
                    super::IndexPhase::Paused => "paused",
                    super::IndexPhase::Discovering => "discovering",
                    super::IndexPhase::Scanning => "scanning",
                    super::IndexPhase::Ready if unavailable => "unavailable",
                    super::IndexPhase::Ready => "ready",
                }
                .into();
                if phase != super::IndexPhase::Ready {
                    status["ready"] = false.into();
                    status["incomplete"] = true.into();
                }
                status
            }
            Tool::Inspect => stats::inspect(&index, args)?,
            Tool::Largest | Tool::Development => analysis::run(&index, tool, args, cancel)?,
            Tool::Events => activity::events(&index, &self.backend, args, cancel)?,
            Tool::Denials => activity::denials(&index, args, cancel)?,
            Tool::Filters | Tool::Bookmarks | Tool::History | Tool::Current => {
                library(&index, tool, args)?
            }
            Tool::Read | Tool::Hash | Tool::Compare => {
                let (first, second) = if tool == Tool::Compare {
                    (
                        Target::capture(&index, args.required("left"))?,
                        Some(Target::capture(&index, args.required("right"))?),
                    )
                } else {
                    (Target::capture(&index, args.required("path"))?, None)
                };
                // No index lock is held over potentially slow disk I/O or UI dispatch.
                drop(index);
                content::run(&first, second.as_ref(), tool, args, cancel)?
            }
            Tool::Selection => {
                drop(index);
                let Reply::Selection(selected) =
                    self.dispatch(Action::Selection, cancel, policy, revision)?
                else {
                    unreachable!("selection reply")
                };
                selected.page(&self.index()?, args, cancel)?
            }
            Tool::Show | Tool::Bookmark => {
                let state = index.request(tool, args)?;
                index.resolve(&state)?;
                query::compile(&state)?;
                let action = if tool == Tool::Show {
                    Action::Show(state)
                } else {
                    let name = args.required("name").trim();
                    ensure!(!name.is_empty(), "Bookmark name must not be empty.");
                    Action::Bookmark(name.into(), state)
                };
                drop(index);
                match self.dispatch(action, cancel, policy, revision)? {
                    Reply::Applied => json!({"applied":true}),
                    Reply::Bookmark { id, name, created } => {
                        json!({"id":id,"name":name,"created":created})
                    }
                    Reply::Selection(_) => unreachable!("action response"),
                }
            }
            Tool::Extensions | Tool::Space => {
                stats::aggregate(&index, &index.request(tool, args)?, args, tool, cancel)?
            }
            Tool::Search | Tool::List | Tool::Export => {
                let state = index.request(tool, args)?;
                let results = index.search(&self.backend, &state, args, cancel)?;
                stats::result_page(&index, &results, args, tool, cancel)?
            }
            Tool::Help | Tool::Validate => unreachable!("static tools"),
        };
        cancel.check(0)?;
        self.backend.validate(policy, revision)?;
        Ok(result)
    }

    fn dispatch(
        &self,
        action: Action,
        cancel: &Arc<Generation>,
        policy: u64,
        revision: u64,
    ) -> Result<Reply> {
        let desktop = &self.backend.desktop;
        cancel.check(0)?;
        let (reply, receiver) = crossbeam_channel::bounded(1);
        desktop
            .queue
            .try_send(Pending {
                grant: self.grant,
                action,
                cancel: cancel.clone(),
                reply,
                policy,
                revision,
            })
            .map_err(|_| anyhow::anyhow!("Desktop unavailable or busy."))?;
        desktop.ctx.request_repaint();
        match receiver.recv_timeout(Duration::from_secs(5)) {
            Ok(result) => result,
            Err(error) => {
                cancel.next();
                Err(error).context("Desktop did not respond in time")
            }
        }
    }
}

fn describe(state: &SearchState) -> Value {
    let opts = state.effective_options();
    let scope = match &state.scope {
        Scope::Global => json!({"all":true}),
        Scope::Volumes(roots) => {
            json!({"roots":roots.iter().map(|r|String::from_utf8_lossy(&r.mount)).collect::<Vec<_>>()})
        }
        Scope::Folder(loc, depth) => {
            json!({"folder":loc.display_path().to_string_lossy(),"recursive":*depth==Depth::Recursive})
        }
        Scope::Exact(loc) => json!({"exact":loc.display_path().to_string_lossy()}),
    };
    let sort = match state.sort {
        SearchSort::Relevance => json!({"by":"relevance"}),
        SearchSort::Column(col, order) => json!({"by":col,"order":order}),
    };
    json!({"query":state.text,"advanced":state.advanced,"scope":scope,"sort":sort,
        "filter":state.filter.as_ref().map(|f| &f.name),
        "extension":state.extension.as_ref().map(|e|String::from_utf8_lossy(&e.value)),
        "case_sensitive":opts.case,"regex":opts.regex,"typo":opts.typo.is_enabled(),
        "fuzzy":opts.fuzzy,"kind":match opts.directories {Some(true)=>"folder",Some(false)=>"file",None=>"any"}})
}

fn library(index: &Index<'_>, tool: Tool, args: &Args) -> Result<Value> {
    let data = &index.view.library;
    let (mut page, items) = match tool {
        Tool::Current => {
            return Ok(describe(
                index.view.current.as_ref().context("No current search.")?,
            ));
        }
        Tool::Filters => {
            let filters = index.filters();
            let (page, range) = stats::page(args, filters.len());
            (
                page,
                range
                    .map(|i| json!({"name":filters[i].name,"expression":filters[i].expression}))
                    .collect(),
            )
        }
        Tool::Bookmarks => {
            let bookmarks = data.bookmarks();
            let (page, range) = stats::page(args, bookmarks.len());
            (page,range.map(|i|{
                let bookmark=&bookmarks[i];
                json!({"id":bookmark.id,"name":bookmark.name,"search":describe(&bookmark.state)})
            }).collect())
        }
        Tool::History => {
            let history = data.history();
            let (page, range) = stats::page(args, history.len());
            let prefix = index.history_prefix();
            (
                page,
                range
                    .map(|i| {
                        let mut row = describe(&history[i]);
                        row["history_id"] = format!("{prefix}{i}").into();
                        row
                    })
                    .collect(),
            )
        }
        _ => unreachable!("library tool"),
    };
    page["items"] = Value::Array(items);
    Ok(page)
}
