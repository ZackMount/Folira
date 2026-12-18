//! Only interactive configuration changes enter this path. Each native reply
//! belongs to one pending action, never to an unlocked window or a time period.
#[cfg(test)]
mod tests;

use super::{App, Lifecycle, Panel};
use crate::{
    i18n::Strings, mcp, notifications::Message, preferences::McpFeedback, unified::Location,
};
use egui::Context;
use ui_kit::macos::{
    self,
    authentication::{Outcome, Prompt},
};

pub(super) fn mcp_reason(
    s: &Strings,
    operation: &mcp::Operation,
    current: impl FnOnce(&Location) -> bool,
) -> Option<&'static str> {
    match operation {
        mcp::Operation::Create(_) => Some(s.auth_mcp_create),
        mcp::Operation::Copy(_) => Some(s.auth_mcp_copy),
        mcp::Operation::Replace(..) => Some(s.auth_mcp_replace),
        mcp::Operation::Update(old, change) => {
            expands(&old.access, &change.access, current).then_some(s.auth_mcp_expand)
        }
    }
}

fn expands(
    old: &mcp::Permissions,
    new: &mcp::Permissions,
    current: impl FnOnce(&Location) -> bool,
) -> bool {
    let mcp::Permissions {
        folder,
        content,
        events,
        desktop,
    } = new;
    let mcp::DesktopAccess {
        library,
        show,
        save,
    } = *desktop;
    if (*content && !old.content)
        || (*events && !old.events)
        || (library && !old.desktop.library)
        || (show && !old.desktop.show)
        || (save && !old.desktop.save)
    {
        return true;
    }
    match (&old.folder, folder) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(from), Some(to)) if from == to => false,
        // A name alone doesn't prove containment after a mount or folder replacement.
        (Some(from), Some(to)) => {
            from.root != to.root
                || to.display_path() == from.display_path()
                || !to.display_path().starts_with(from.display_path())
                || !current(from)
        }
    }
}

pub(super) enum Action {
    Share {
        config: fs_http::Config,
        minutes: Option<u32>,
    },
    Resume {
        ticket: u64,
        paused: mcp::Settings,
    },
    Credentials {
        ticket: u64,
        operation: Box<mcp::Operation>,
    },
}

pub(super) struct Pending {
    prompt: Prompt,
    action: Action,
}

impl Action {
    fn current(&self, app: &App) -> bool {
        if app.lifecycle != Lifecycle::Running || macos::is_hidden() {
            return false;
        }
        let editor = |ticket| app.prefs.open && app.prefs.mcp.working_on(ticket);
        match self {
            Self::Share { .. } => {
                app.sharing.starting && app.state.tiles.is_presented(Panel::Server)
            }
            Self::Resume { ticket, paused } => editor(*ticket) && app.state.mcp == *paused,
            Self::Credentials { ticket, operation } => {
                editor(*ticket)
                    && operation
                        .original()
                        .is_none_or(|old| app.state.mcp.connections.contains(old))
            }
        }
    }
}

impl App {
    pub(super) fn request_owner(&mut self, ctx: &Context, reason: &str, action: Action) {
        if self.owner.is_some() || !action.current(self) {
            self.finish_owner(ctx, action, Outcome::Cancelled);
            return;
        }
        if !matches!(action, Action::Share { .. }) {
            self.prefs.mcp.authenticating(true);
        }
        let wake = ctx.clone();
        match Prompt::begin(reason, move || {
            wake.request_repaint_of(egui::ViewportId::ROOT);
        }) {
            Ok(prompt) => self.owner = Some(Pending { prompt, action }),
            Err(outcome) => self.finish_owner(ctx, action, outcome),
        }
    }

    pub(super) fn poll_owner(&mut self, ctx: &Context) {
        let Some(request) = &self.owner else { return };
        let outcome = if request.action.current(self) {
            let Some(result) = request.prompt.poll() else {
                return;
            };
            result
        } else {
            Outcome::Cancelled
        };
        let action = self.owner.take().expect("pending owner challenge").action;
        self.finish_owner(ctx, action, outcome);
        ctx.request_repaint();
    }

    fn finish_owner(&mut self, ctx: &Context, action: Action, outcome: Outcome) {
        if matches!(action, Action::Share { .. }) {
            self.sharing.starting = false;
        }
        if outcome != Outcome::Approved {
            match action {
                Action::Share { .. } => {
                    let s = self.state.locale.strings();
                    let summary = match outcome {
                        Outcome::Failed => s.auth_failed,
                        Outcome::Unavailable => s.auth_unavailable,
                        _ => return,
                    };
                    self.notices.push(
                        ctx,
                        Message::Error {
                            summary: summary.into(),
                            has_log: false,
                        },
                    );
                }
                Action::Resume { ticket, .. } | Action::Credentials { ticket, .. } => {
                    if self.prefs.mcp.complete_work(ticket) {
                        match outcome {
                            Outcome::Unavailable => self.prefs.mcp.failed(McpFeedback::Unavailable),
                            Outcome::Failed => self.prefs.mcp.failed(McpFeedback::Denied),
                            _ => (),
                        }
                    }
                }
            }
            return;
        }
        let result = match action {
            Action::Share { config, minutes } => {
                if let Err(error) = self.start_share(config, minutes) {
                    self.error_with(ctx, "share", &error);
                }
                return;
            }
            Action::Resume { mut paused, .. } => {
                paused.enabled = true;
                self.set_mcp_service(ctx, paused)
            }
            Action::Credentials { ticket, operation } => self.mcp_keychain(ctx, ticket, *operation),
        };
        if let Err(error) = result {
            self.prefs.mcp.failed(McpFeedback::Failed);
            self.error_with(ctx, "mcp", &error);
        }
    }
}
