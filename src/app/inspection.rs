use super::{App, Message, Panel, frame_read};
use crate::{
    browser::Model,
    engine::{Catalog, IndexedItem},
    i18n::Strings,
    unified::Unavailable,
};
use crossbeam_channel::{Receiver, Sender, TryRecvError, bounded};
use egui::Context;
use fs_index::GlobalEntryId as Key;
use fs_macos::actions::{Presence, Target};
use std::{io, thread, time::Instant};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Subject {
    key: Key,
    selection: u64,
    query: u64,
    workspace: u64,
}

impl Subject {
    fn current(model: &Model, workspace: u64) -> Option<Self> {
        Some(Self {
            key: model.selected.primary?,
            selection: model.selected.revision(),
            query: model.ticket,
            workspace,
        })
    }
}

#[derive(Clone, Copy)]
struct Intent {
    subject: Subject,
    analyze: bool,
    due: Instant,
}

struct Probe {
    target: Target,
    root: Target,
    check_directory: bool,
    finished: Sender<io::Result<Presence>>,
}

struct Pending {
    intent: Intent,
    item: IndexedItem,
    result: Receiver<io::Result<Presence>>,
    cancelled: bool,
}

struct Recovery {
    intent: Intent,
    item: IndexedItem,
    ready: Receiver<()>,
}

struct Reveal {
    subject: Subject,
    item: IndexedItem,
    minimum_revision: (u64, u64),
    origin: Option<crate::disk::Request>,
    destination: crate::disk::Request,
}

#[derive(Default)]
pub(super) struct Inspection {
    observed: Option<Subject>,
    queued: Option<Intent>,
    pending: Option<Pending>,
    worker: Option<Sender<Probe>>,
    recovery: Option<Recovery>,
    reveal: Option<Reveal>,
}

impl Inspection {
    pub(super) fn preparing(&self) -> bool {
        self.reveal.is_some()
    }

    fn schedule(&mut self, ctx: &Context, subject: Subject, analyze: bool) {
        self.observed = Some(subject);
        if self.reveal.as_ref().is_some_and(|r| r.subject == subject)
            || self
                .recovery
                .as_ref()
                .is_some_and(|r| r.intent.subject == subject)
            || self
                .queued
                .is_some_and(|r| r.subject == subject && r.analyze)
        {
            return;
        }
        if self.pending.as_ref().is_some_and(|p| {
            !p.cancelled && p.intent.subject == subject && (p.intent.analyze || !analyze)
        }) {
            return;
        }
        // Only the settled selection needs a metadata lookup during keyboard navigation.
        let delay = if analyze {
            std::time::Duration::ZERO
        } else {
            crate::engine::BACKGROUND_REPAINT
        };
        self.queued = Some(Intent {
            subject,
            analyze,
            due: Instant::now() + delay,
        });
        ctx.request_repaint_after(delay);
    }

    fn start(
        &mut self,
        ctx: &Context,
        intent: Intent,
        item: IndexedItem,
        root: Target,
    ) -> anyhow::Result<()> {
        let worker = if let Some(worker) = &self.worker {
            worker
        } else {
            // An unavailable mount must never stall either rendering or index publication.
            let (tx, rx) = bounded::<Probe>(1);
            let repaint = ctx.clone();
            thread::Builder::new()
                .name("Folira inspect".into())
                .spawn(move || {
                    for probe in rx {
                        let result = probe.target.presence(&probe.root, probe.check_directory);
                        if probe.finished.send(result).is_ok() {
                            repaint.request_repaint();
                        }
                    }
                })?;
            self.worker.insert(tx)
        };
        let (finished, result) = bounded(1);
        worker
            .try_send(Probe {
                target: item.target.clone(),
                root,
                check_directory: intent.analyze,
                finished,
            })
            .map_err(|_| anyhow::anyhow!("file inspection worker unavailable"))?;
        self.pending = Some(Pending {
            intent,
            item,
            result,
            cancelled: false,
        });
        Ok(())
    }

    fn observe(&mut self, ctx: &Context, current: Option<Subject>, visible: bool) {
        // A blocked syscall can finish after the user has left and returned to the same page.
        if let Some(work) = &mut self.pending {
            work.cancelled |= Some(work.intent.subject) != current;
        }
        if self.queued.is_some_and(|request| {
            Some(request.subject) != current || (!visible && !request.analyze)
        }) {
            self.queued = None;
        }
        if visible && let Some(subject) = current {
            if self.observed != current {
                self.schedule(ctx, subject, false);
            }
        } else {
            self.observed = None;
        }
    }
}

pub(crate) fn issue_label(issue: Unavailable, s: &Strings) -> &'static str {
    match issue {
        Unavailable::Missing => s.item_missing,
        Unavailable::Replaced => s.item_replaced,
        _ => super::search::unavailable(issue, s),
    }
}

impl App {
    pub(super) fn request_analysis(&mut self, ctx: &Context) {
        if let Some(subject) = Subject::current(&self.files.model, self.state.tiles.current_key()) {
            self.inspection.schedule(ctx, subject, true);
        }
    }

    pub(super) fn poll_inspection(&mut self, ctx: &Context, visible: bool, hidden: bool) {
        let current = (!hidden)
            .then(|| Subject::current(&self.files.model, self.state.tiles.current_key()))
            .flatten();
        self.inspection.observe(ctx, current, visible);
        if self.inspection.queued.is_none()
            && self.inspection.pending.is_none()
            && self.inspection.recovery.is_none()
            && !self.inspection.preparing()
        {
            return;
        }
        let catalog = self.files.engine.catalog.clone();
        let Some(c) = frame_read(ctx, &catalog) else {
            return;
        };
        if let Some(recovery) = &self.inspection.recovery {
            let current_request =
                current == Some(recovery.intent.subject) && recovery.item.current(&c);
            let result = recovery.ready.try_recv();
            if current_request && result == Err(TryRecvError::Empty) {
                return;
            }
            let recovery = self.inspection.recovery.take().expect("directory recovery");
            self.files.model.refreshing_item = None;
            if current_request {
                if result.is_err() || recovery.item.needs_listing(&c) {
                    self.report_issue(ctx, &c, recovery.intent, Unavailable::NeedsRescan);
                } else {
                    // A long enumeration may outlive both the selection and the permission.
                    self.inspection.schedule(ctx, recovery.intent.subject, true);
                }
            }
        }
        if let Some(jump) = &self.inspection.reveal {
            if Some(jump.subject) != current
                || jump.origin != self.files.model.disk
                || !jump.item.current(&c)
            {
                self.inspection.reveal = None;
                if let Err(e) = self.files.engine.disk(self.files.model.disk.clone()) {
                    self.error_with(ctx, "engine", &e);
                }
            } else if c.disk.request.as_ref() == Some(&jump.destination)
                && c.disk.revision >= Some(jump.minimum_revision)
            {
                let jump = self.inspection.reveal.take().expect("ready analysis");
                self.files.show_analysis(jump.destination);
                self.focus_panel(Panel::Tree);
                self.inspection.observed =
                    Subject::current(&self.files.model, self.state.tiles.current_key());
                ctx.request_repaint();
            }
        }
        if let Some(pending) = &self.inspection.pending {
            let result = match pending.result.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    Err(io::Error::other("file inspection worker stopped"))
                }
                Ok(result) => result,
            };
            let done = self.inspection.pending.take().expect("completed check");
            if !done.cancelled
                && self.inspection.queued.is_none()
                && let Err(e) = self.finish_inspection(ctx, &c, done, result)
            {
                self.error_with(ctx, "inspection", &e);
            }
        }
        let Some(intent) = self.inspection.queued else {
            return;
        };
        let now = Instant::now();
        if intent.due > now {
            ctx.request_repaint_after(intent.due - now);
            return;
        }
        self.inspection.queued = None;
        if self.files.model.selected.primary_current(&c) != Some(intent.subject.key) {
            return;
        }
        match IndexedItem::capture(&c, intent.subject.key) {
            Ok(item) => {
                let root = item.root(&c);
                if let Err(e) = self.inspection.start(ctx, intent, item, root) {
                    self.error_with(ctx, "inspection", &e);
                }
            }
            Err(reason) => self.report_issue(ctx, &c, intent, reason),
        }
    }

    fn report_issue(&mut self, ctx: &Context, c: &Catalog, intent: Intent, reason: Unavailable) {
        let subject = intent.subject;
        self.files.model.item_issue = Some((subject.selection, subject.key, reason));
        if intent.analyze || matches!(reason, Unavailable::Missing | Unavailable::Replaced) {
            let s = self.state.locale.strings();
            let label = if reason == Unavailable::Denied {
                s.err_permission_denied
            } else {
                issue_label(reason, s)
            };
            let name =
                crate::browser::name(c.volumes[&subject.key.volume].index(), subject.key.entry);
            self.notices
                .push(ctx, Message::ItemStatus(format!("{name} · {label}")));
        }
        ctx.request_repaint();
    }

    fn finish_inspection(
        &mut self,
        ctx: &Context,
        c: &Catalog,
        done: Pending,
        result: io::Result<Presence>,
    ) -> anyhow::Result<()> {
        let Pending { intent, item, .. } = done;
        if self.files.model.selected.primary_current(c) != Some(item.key) || !item.current(c) {
            self.inspection.observed = None;
            return Ok(());
        }
        let issue = match result? {
            Presence::Present => {
                if self.files.model.issue_for(item.key).is_some() {
                    ui_kit::components::invalidate_file_icon(ctx, &item.target.path);
                }
                self.files.model.item_issue = None;
                if intent.analyze {
                    // Permission changes do not replay the creation of previously hidden children.
                    if item.needs_listing(c) {
                        let ready = self.files.engine.recover_directory(item.clone())?;
                        self.files.model.refreshing_item = Some(item.key);
                        self.inspection.recovery = Some(Recovery {
                            intent,
                            item,
                            ready,
                        });
                        ctx.request_repaint();
                        return Ok(());
                    }
                    // The denial ledger is historical. A verified live entry can be located
                    // without treating a previous scan failure as a current authorization.
                    let size = crate::shell::analysis_map_size(ctx, &mut self.state.tiles);
                    let destination = self.files.plan_analysis(c, item.key, size);
                    // Keep the current page visible while the worker lays out the target.
                    // History and camera state change only when that exact request is ready.
                    self.files.engine.disk(Some(destination.clone()))?;
                    self.inspection.reveal = Some(Reveal {
                        subject: intent.subject,
                        minimum_revision: c.volumes[&item.key.volume].index().revision(),
                        item,
                        origin: self.files.model.disk.clone(),
                        destination,
                    });
                }
                ctx.request_repaint();
                return Ok(());
            }
            Presence::Missing => Unavailable::Missing,
            Presence::Replaced => Unavailable::Replaced,
            Presence::Denied => Unavailable::Denied,
            Presence::Offline => Unavailable::Offline,
        };
        self.report_issue(ctx, c, intent, issue);
        ui_kit::components::invalidate_file_icon(ctx, &item.target.path);
        if matches!(issue, Unavailable::Missing | Unavailable::Replaced) {
            self.files.engine.reconcile_item(item)?;
        }
        Ok(())
    }
}
