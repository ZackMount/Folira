use super::{App, Context, Lifecycle, Settings, dialogs::DialogResult, files::Files, owner};
use crate::{
    mcp::{self, Action, Host, MAX_CLIENTS},
    notifications::{Message, Notices},
    preferences::{McpEdit, McpFeedback},
    unified,
};
use anyhow::{Result, ensure};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use ui_kit::macos;

pub(super) enum KeyResult {
    Authenticate(&'static str, Box<mcp::Operation>),
    Prepared(Box<mcp::Prepared>),
}

fn save_connections(state: &mut Settings, path: &Path, next: mcp::Settings) -> Result<()> {
    let old = std::mem::replace(&mut state.mcp, next);
    if let Err(error) = state.save(path) {
        state.mcp = old;
        return Err(error);
    }
    Ok(())
}

impl App {
    pub(super) fn start_mcp(
        ctx: &Context,
        home: &Path,
        files: &Files,
        settings: &mut Settings,
        notices: &mut Notices,
    ) -> Option<Host> {
        if !settings.mcp.enabled || settings.mcp.connections.is_empty() {
            return None;
        }
        match Host::start(home, ctx, files, &settings.mcp) {
            Ok(host) => Some(host),
            Err(e) => {
                settings.mcp.enabled = false;
                notices.push(
                    ctx,
                    Message::Error {
                        summary: settings.locale.strings().mcp_failed.into(),
                        has_log: crate::logging::record_error("mcp", &e).is_some(),
                    },
                );
                None
            }
        }
    }

    pub(super) fn mcp_folder(&mut self, ticket: u64, path: Option<&Path>) {
        if !self.prefs.mcp.accepts_picker(ticket) {
            return;
        }
        let Some(path) = path else {
            self.prefs.mcp.picked(ticket, None);
            return;
        };
        let result = path
            .canonicalize()
            .map_err(anyhow::Error::from)
            .and_then(|p| self.mcp_location(&p));
        match result {
            Ok(folder) => self.prefs.mcp.picked(ticket, Some(folder)),
            Err(e) => {
                self.prefs.mcp.failed(McpFeedback::Folder);
                crate::logging::warn("mcp", &e.to_string());
            }
        }
    }

    fn mcp_location(&self, path: &Path) -> Result<unified::Location> {
        let c = self
            .files
            .engine
            .catalog
            .try_read()
            .map_err(|_| anyhow::anyhow!("Index busy"))?;
        mcp::authorize_folder(&c, self.files.model.filter.enabled.iter().copied(), path)
    }

    pub(super) fn edit_mcp(&mut self, ctx: &Context, edit: McpEdit) {
        if let Err(e) = self.apply_mcp_edit(ctx, edit) {
            self.prefs.mcp.failed(McpFeedback::Failed);
            self.error_with(ctx, "mcp", &e);
        }
        ctx.request_repaint();
    }

    fn apply_mcp_edit(&mut self, ctx: &Context, edit: McpEdit) -> Result<()> {
        match edit {
            McpEdit::Setup => {
                if !self.state.mcp.connections.is_empty() || self.state.mcp.enabled {
                    return Ok(());
                }
                // Commit the first activation and grant together, after approval.
                self.prefs.mcp.start();
            }
            McpEdit::Choose(ticket) => {
                if !self.prefs.mcp.accepts_picker(ticket) {
                    return Ok(());
                }
                let tx = self.dialogs.tx.clone();
                let ctx = ctx.clone();
                ensure!(
                    macos::panel::pick_directory(
                        self.state.locale.strings().mcp_scope,
                        move |path| {
                            if tx.send(DialogResult::McpFolder(ticket, path)).is_ok() {
                                ctx.request_repaint();
                            }
                        }
                    ),
                    "Could not show the folder picker."
                );
            }
            McpEdit::Enabled(on) => {
                if self.state.mcp.enabled == on {
                    return Ok(());
                }
                let mut next = self.state.mcp.clone();
                if on && !next.connections.is_empty() {
                    if let Some(ticket) = self.prefs.mcp.begin_work() {
                        self.request_owner(
                            ctx,
                            self.state.locale.strings().auth_mcp_resume,
                            owner::Action::Resume {
                                ticket,
                                paused: next,
                            },
                        );
                    }
                } else {
                    next.enabled = on;
                    self.set_mcp_service(ctx, next)?;
                }
            }
            McpEdit::Revoke(id) => {
                if !self.prefs.mcp.confirming(&id) {
                    return Ok(());
                }
                let mut next = self.state.mcp.clone();
                let Some(i) = next.connections.iter().position(|grant| grant.id() == id) else {
                    return Ok(());
                };
                let old = next.connections.remove(i);
                self.commit_mcp(ctx, next)?;
                old.forget_key();
                // Newest first. Move focus to the next older connection, or its neighbor.
                self.prefs
                    .mcp
                    .revoked(self.state.mcp.connections.get(i.saturating_sub(1)));
            }
            McpEdit::Submit => {
                if let Some(operation) = self.prefs.mcp.operation() {
                    self.prepare_mcp(ctx, operation)?;
                }
            }
            McpEdit::Copy(id) => {
                if let Some(old) = self.state.mcp.connections.iter().find(|c| c.id() == id) {
                    self.prepare_mcp(ctx, mcp::Operation::Copy(old.clone()))?;
                }
            }
            McpEdit::Replace(id) => {
                if self.prefs.mcp.replacing(&id)
                    && let Some(old) = self.state.mcp.connections.iter().find(|c| c.id() == id)
                {
                    self.prepare_mcp(
                        ctx,
                        mcp::Operation::Replace(old.clone(), mcp::Assignment::from_connection(old)),
                    )?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn set_mcp_service(&mut self, ctx: &Context, next: mcp::Settings) -> Result<()> {
        self.commit_mcp(ctx, next)?;
        self.prefs.mcp.service_changed();
        Ok(())
    }

    fn prepare_mcp(&mut self, ctx: &Context, operation: mcp::Operation) -> Result<()> {
        let Some(ticket) = self.prefs.mcp.begin_work() else {
            return Ok(());
        };
        if let mcp::Operation::Create(change)
        | mcp::Operation::Update(_, change)
        | mcp::Operation::Replace(_, change) = &operation
            && !self.check_mcp_folder(operation.original(), &change.access)
        {
            return Ok(());
        }
        let reason = owner::mcp_reason(self.state.locale.strings(), &operation, |folder| {
            self.mcp_location(folder.display_path())
                .is_ok_and(|live| live == *folder)
        });
        let Some(reason) = reason else {
            return self.mcp_keychain(ctx, ticket, operation);
        };
        if let mcp::Operation::Copy(old) | mcp::Operation::Update(old, _) = &operation {
            let original = Some(old.id().to_owned());
            return self.keychain_task(ctx, ticket, original, move || {
                let found = operation
                    .original()
                    .expect("existing grant")
                    .key_present()?;
                Ok(found.then(|| KeyResult::Authenticate(reason, Box::new(operation))))
            });
        }
        self.request_owner(
            ctx,
            reason,
            owner::Action::Credentials {
                ticket,
                operation: Box::new(operation),
            },
        );
        Ok(())
    }

    pub(super) fn mcp_keychain(
        &mut self,
        ctx: &Context,
        ticket: u64,
        operation: mcp::Operation,
    ) -> Result<()> {
        let original = operation.original().map(|c| c.id().to_owned());
        self.keychain_task(ctx, ticket, original, move || {
            operation
                .prepare()
                .map(|p| p.map(|change| KeyResult::Prepared(Box::new(change))))
        })
    }

    fn keychain_task(
        &mut self,
        ctx: &Context,
        ticket: u64,
        original: Option<String>,
        task: impl FnOnce() -> Result<Option<KeyResult>> + Send + 'static,
    ) -> Result<()> {
        self.prefs.mcp.authenticating(false);
        let tx = self.dialogs.tx.clone();
        let wake = ctx.clone();
        std::thread::Builder::new()
            .name("MCP Keychain".into())
            .spawn(move || {
                let result = task();
                if tx
                    .send(DialogResult::McpKey {
                        ticket,
                        original,
                        result,
                    })
                    .is_ok()
                {
                    wake.request_repaint_of(egui::ViewportId::ROOT);
                }
            })?;
        Ok(())
    }

    pub(super) fn finish_mcp(
        &mut self,
        ctx: &Context,
        ticket: u64,
        original: Option<&str>,
        result: Result<Option<KeyResult>>,
    ) {
        if !self.prefs.mcp.working_on(ticket) {
            return;
        }
        if !self.prefs.open || self.lifecycle != Lifecycle::Running || macos::is_hidden() {
            self.prefs.mcp.complete_work(ticket);
            return;
        }
        match result {
            Ok(Some(KeyResult::Prepared(change))) => {
                if let Err(e) = self.commit_prepared_mcp(ctx, *change) {
                    self.prefs.mcp.failed(McpFeedback::Failed);
                    self.error_with(ctx, "mcp", &e);
                }
            }
            Ok(Some(KeyResult::Authenticate(reason, operation))) => {
                self.request_owner(
                    ctx,
                    reason,
                    owner::Action::Credentials { ticket, operation },
                );
            }
            Ok(None) => {
                self.prefs.mcp.complete_work(ticket);
                self.prefs
                    .mcp
                    .missing_key(original.expect("existing connection"));
            }
            Err(e) => {
                self.prefs.mcp.failed(McpFeedback::Keychain);
                crate::logging::warn("mcp", &e.to_string());
            }
        }
    }

    fn check_mcp_folder(
        &mut self,
        before: Option<&mcp::Connection>,
        access: &mcp::Permissions,
    ) -> bool {
        if before.is_none_or(|old| old.access != *access)
            && let Some(folder) = &access.folder
        {
            match self.mcp_location(folder.display_path()) {
                Ok(current) if &current == folder => (),
                invalid => {
                    if let Err(e) = invalid {
                        crate::logging::warn("mcp", &e.to_string());
                    }
                    self.prefs.mcp.failed(McpFeedback::Folder);
                    return false;
                }
            }
        }
        true
    }

    fn commit_prepared_mcp(&mut self, ctx: &Context, change: mcp::Prepared) -> Result<()> {
        let draft = &change.grant;
        let before = change.before.as_ref();
        let mut next = self.state.mcp.clone();
        let copy = change.copy_only();
        // A mount, selected directory or policy can change during authentication.
        if !copy && !self.check_mcp_folder(before, &draft.access) {
            return Ok(());
        }
        let success = if let Some(old) = before {
            let Some(slot) = next.connections.iter_mut().find(|c| **c == *old) else {
                anyhow::bail!("MCP connection changed or revoked.");
            };
            if copy {
                McpFeedback::Copied
            } else {
                slot.clone_from(draft);
                if old.row_id() == draft.row_id() {
                    McpFeedback::Updated
                } else {
                    McpFeedback::Copied
                }
            }
        } else {
            ensure!(
                (next.enabled || next.connections.is_empty())
                    && next.connections.len() < MAX_CLIENTS,
                "MCP connection unavailable."
            );
            next.enabled = true;
            next.connections.push(draft.clone());
            McpFeedback::Created
        };
        if !copy {
            self.commit_mcp(ctx, next)?;
        }
        self.prefs.mcp.finished(draft, success);
        if let Some(config) = change.committed()
            && let Err(error) = macos::pasteboard::write_sensitive_text(&config)
        {
            self.prefs.mcp.failed(McpFeedback::CopyFailed);
            crate::logging::warn("mcp", &error.to_string());
        }
        Ok(())
    }

    fn commit_mcp(&mut self, ctx: &Context, next: mcp::Settings) -> Result<()> {
        let listening = next.enabled && !next.connections.is_empty();
        let started = if listening && self.mcp.is_none() {
            Some(Host::start(&self.home, ctx, &self.files, &next)?)
        } else {
            None
        };
        // Existing clients must not be disconnected by a change that did not save.
        save_connections(&mut self.state, &self.path, next)?;
        if !listening {
            self.mcp = None;
        } else if let Some(host) = started {
            self.mcp = Some(host);
        } else if let Some(host) = &self.mcp {
            host.connections(&self.state.mcp);
            host.publish(&self.files, &self.state.mcp);
        }
        Ok(())
    }

    pub(super) fn poll_mcp(&mut self, ctx: &Context) {
        let Some(host) = &self.mcp else { return };
        if host.finished() {
            self.mcp = None;
            self.state.mcp.enabled = false;
            self.prefs.mcp.failed(McpFeedback::Host);
            self.notices.push(
                ctx,
                Message::Error {
                    summary: self.state.locale.strings().mcp_failed.into(),
                    has_log: false,
                },
            );
            return;
        }
        while let Some(host) = &self.mcp
            && let Some(pending) = host.pending()
        {
            host.publish(&self.files, &self.state.mcp);
            let result = host.validate(&pending).and_then(|()| match pending.action {
                Action::CheckAccess => {
                    if matches!(
                        self.files.engine.target(),
                        crate::engine::IndexTarget::Paused
                    ) && self.last_probe.elapsed() >= Duration::from_secs(2)
                    {
                        self.last_probe = Instant::now();
                        self.refresh_access(ctx, false)?;
                    }
                    Ok(mcp::Reply::Applied)
                }
                Action::Selection => {
                    let c = self
                        .files
                        .engine
                        .catalog
                        .try_read()
                        .map_err(|_| anyhow::anyhow!("Index busy"))?;
                    let selected = mcp::Selected::capture(&self.files.model.selected, &c)?;
                    Ok(mcp::Reply::Selection(Box::new(selected)))
                }
                Action::Show(state) => {
                    self.present_search(ctx, state)?;
                    macos::summon_open(crate::NAME);
                    Ok(mcp::Reply::Applied)
                }
                Action::Bookmark(name, state) => {
                    let existing = self.files.searches.data().saved_search(&state);
                    self.files
                        .searches
                        .apply(unified::Edit::CreateBookmark { name, state })
                        .map_err(|e| anyhow::anyhow!("Cannot save bookmark ({e:?})"))?;
                    let bookmarks = self.files.searches.data().bookmarks();
                    let item = if let Some(i) = existing {
                        &bookmarks[i]
                    } else {
                        self.notices.push(ctx, Message::Saved);
                        bookmarks.last().expect("created bookmark")
                    };
                    Ok(mcp::Reply::Bookmark {
                        id: item.id,
                        name: item.name.clone(),
                        created: existing.is_none(),
                    })
                }
            });
            if let Some(host) = &self.mcp {
                host.publish(&self.files, &self.state.mcp);
            }
            if pending.reply.send(result).is_err() {
                crate::logging::warn("mcp", "Desktop request disconnected");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Settings, mcp, save_connections};
    use crate::mcp::Connection;

    #[test]
    fn failed_save_preserves_the_settings_and_the_previous_grants() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("preferences.json");
        let mut state = Settings::default();
        let (grant, _) = Connection::issue(mcp::Permissions::default(), mcp::Configuration::Codex)?;
        state.mcp.enabled = true;
        state.mcp.connections.push(grant);
        state.save(&path)?;
        let original = state.mcp.clone();
        let mut added = original.clone();
        added
            .connections
            .push(Connection::issue(mcp::Permissions::default(), mcp::Configuration::Json)?.0);
        let disabled = mcp::Settings {
            enabled: false,
            ..original.clone()
        };
        let empty = mcp::Settings {
            enabled: true,
            connections: vec![],
        };
        for change in [added, disabled, empty.clone()] {
            assert!(save_connections(&mut state, &path.join("not-a-directory"), change).is_err());
            assert_eq!(state.mcp, original);
            assert_eq!(Settings::load(&path)?.mcp, original);
        }
        save_connections(&mut state, &path, empty.clone())?;
        assert_eq!(state.mcp, empty);
        assert_eq!(Settings::load(&path)?.mcp, empty);
        Ok(())
    }
}
