use super::{
    Connection, Draft, Edit, Feedback, Focus, Form, McpEdit, Settings,
    grants::{Action, Panel},
};
use crate::mcp::{Assignment, Operation};

impl Form {
    pub(super) fn needs_replacement(&self) -> bool {
        self.initial.as_ref().is_some_and(|old| {
            (!old.stored() || self.key_missing)
                && self
                    .permissions()
                    .is_some_and(|access| access != old.access)
        })
    }
}

impl Draft {
    pub(super) fn cancel_form(&mut self) {
        self.focus = self
            .form
            .initial
            .as_ref()
            .map_or(Focus::Add, |c| Focus::Row(c.id().to_owned()));
        self.feedback = None;
        self.finish_form();
    }

    fn edit(&mut self, grant: &Connection) {
        self.start();
        self.form.name.clone_from(&grant.name);
        self.form.format = grant.format();
        self.form.all = grant.access.folder.is_none();
        self.form.rights.clone_from(&grant.access);
        self.form.initial = Some(grant.clone());
        self.form.expanded = true;
    }

    pub(super) fn row_action(
        &mut self,
        ctx: &egui::Context,
        state: &Settings,
        action: Action,
        edits: &mut Vec<Edit>,
    ) {
        if self.composing || self.working.is_some() {
            return;
        }
        self.feedback = None;
        let find = |id: &str| state.mcp.connections.iter().find(|c| c.id() == id);
        match action {
            Action::Details(id) => self.rows.open(&id, Panel::Details),
            Action::Ask(id) => self.rows.open(&id, Panel::Confirm),
            Action::Cancel(id) => self.rows.open(&id, Panel::Closed),
            Action::Revoke(id) => edits.push(Edit::Mcp(McpEdit::Revoke(id))),
            Action::Replace(id) => edits.push(Edit::Mcp(McpEdit::Replace(id))),
            Action::Copy(id) => {
                if let Some(grant) = find(&id) {
                    if grant.stored() {
                        self.rows.collapse();
                        edits.push(Edit::Mcp(McpEdit::Copy(id)));
                    } else {
                        self.rows.open(&id, Panel::Replace);
                    }
                }
            }
            Action::Edit(id) => {
                if let Some(grant) = find(&id) {
                    self.edit(grant);
                }
            }
        }
        ctx.request_repaint();
    }

    pub fn replacing(&self, id: &str) -> bool {
        self.rows.showing(id, Panel::Replace)
    }

    pub fn operation(&self) -> Option<Operation> {
        let (access, format, name) = self.creation()?;
        let assignment = Assignment {
            access,
            format,
            name: name.to_owned(),
        };
        Some(match &self.form.initial {
            None => Operation::Create(assignment),
            Some(old) if self.form.needs_replacement() => {
                Operation::Replace(old.clone(), assignment)
            }
            Some(old) => Operation::Update(old.clone(), assignment),
        })
    }

    pub fn begin_work(&mut self) -> Option<u64> {
        if self.working.is_some() {
            return None;
        }
        self.serial += 1;
        self.working = Some(self.serial);
        self.feedback = Some(Feedback::Waiting);
        Some(self.serial)
    }

    pub fn working_on(&self, ticket: u64) -> bool {
        self.working == Some(ticket)
    }

    pub fn authenticating(&mut self, active: bool) {
        self.feedback = Some(if active {
            Feedback::Authenticating
        } else {
            Feedback::Waiting
        });
    }

    pub fn complete_work(&mut self, ticket: u64) -> bool {
        if !self.working_on(ticket) {
            return false;
        }
        if self.submitting {
            self.focus = Focus::Submit;
        }
        self.working = None;
        self.submitting = false;
        self.feedback = None;
        true
    }

    pub fn missing_key(&mut self, id: &str) {
        if self.composing {
            self.form.key_missing = true;
        } else {
            self.rows.open(id, Panel::Replace);
        }
    }
}
