use super::{
    Catalog, Files, Key, Strings, VolumeId,
    trash::{DeleteMode, PendingEntry},
};
use crate::{
    browser::Stamp,
    engine::{FileChange, FileReceipt},
    notifications::{FileActivity, FileOperation, Message, failure_reason_label},
};
use anyhow::{Context as _, Result, ensure};
use crossbeam_channel::{Receiver, unbounded};
use egui::Context;
use fs_macos::actions::{self, FailureReason};
use std::{
    collections::HashMap,
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const DISPLAY_AFTER: Duration = Duration::from_millis(150);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(40);

fn current(c: &Catalog, key: Key, stamp: Stamp) -> bool {
    c.index(key.volume).is_some_and(|v| stamp.current(v))
}

#[derive(Clone, Copy)]
enum Failure {
    System(FailureReason),
    MissingOrigin,
}

impl Failure {
    fn label(self, s: &Strings) -> &'static str {
        match self {
            Self::System(reason) => failure_reason_label(reason, s),
            Self::MissingOrigin => s.restore_origin_unknown,
        }
    }
}

enum Outcome {
    Applied(Key, Stamp),
    Failed(Failure),
}

struct Batch {
    kind: FileOperation,
    mounts: HashMap<VolumeId, PathBuf>,
    items: Vec<PendingEntry>,
}

fn execute(
    kind: FileOperation,
    entry: &PendingEntry,
    mounts: &HashMap<VolumeId, PathBuf>,
) -> std::io::Result<Option<FileChange>> {
    let target = &entry.target;
    match kind {
        FileOperation::Trash => target.trash_verified().map(FileChange::Trashed).map(Some),
        FileOperation::Delete => {
            target.delete_permanently_verified()?;
            Ok(Some(FileChange::Removed))
        }
        FileOperation::Restore => {
            // In-place Trash entries keep their original indexed path. Only
            // physically indexed Trash entries need Finder's put-back metadata.
            let destination;
            let dest = if target.path == entry.original_path {
                let Some(path) =
                    actions::ds_store_put_back_path(&target.path, &mounts[&entry.key.volume])
                else {
                    return Ok(None);
                };
                destination = path;
                &destination
            } else {
                &entry.original_path
            };
            actions::restore_from_trash_verified(&target.path, dest, Some(target))
                .map(FileChange::Restored)
                .map(Some)
        }
    }
}

#[derive(Default)]
struct Failures {
    logged: bool,
    detail: String,
}
impl Failures {
    fn add(&mut self, path: &Path, message: &str) {
        writeln!(self.detail, "{}: {message}", path.display()).expect("formatting file failure");
        if self.detail.len() >= 8192 {
            self.flush();
        }
    }
    fn flush(&mut self) {
        if self.detail.is_empty() {
            return;
        }
        if self.logged {
            crate::logging::warn("file_operations", self.detail.trim());
        } else {
            self.logged =
                crate::logging::record_error_detail("file_operations", self.detail.trim())
                    .is_some();
        }
        self.detail.clear();
    }
}

impl Batch {
    fn run(
        &self,
        cancel: &AtomicBool,
        mut apply: impl FnMut(&PendingEntry) -> std::io::Result<Option<FileChange>>,
        mut commit: impl FnMut(FileReceipt) -> Result<()>,
        mut progress: impl FnMut(Outcome) -> Result<()>,
    ) -> Result<bool> {
        // Keep the indexed object attached through canonical parent pruning.
        // A successful receipt never has to look its identity up by path.
        let Some((kept, _)) = actions::top_level_until(
            &self.items,
            |entry| &entry.target.path,
            || cancel.load(Ordering::Acquire),
        ) else {
            return Ok(false);
        };
        let mut failures = Failures::default();
        for entry in kept {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            match apply(entry) {
                Ok(Some(change)) => {
                    commit(FileReceipt {
                        key: entry.key,
                        instance: entry.stamp.instance,
                        original_path: entry.original_path.clone(),
                        target: entry.target.clone(),
                        change,
                    })?;
                    progress(Outcome::Applied(entry.key, entry.stamp))?;
                }
                Ok(None) => {
                    failures.add(&entry.original_path, "Unknown original location");
                    progress(Outcome::Failed(Failure::MissingOrigin))?;
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::Interrupted
                        && cancel.load(Ordering::Acquire) =>
                {
                    break;
                }
                Err(error) => {
                    failures.add(&entry.original_path, &error.to_string());
                    progress(Outcome::Failed(Failure::System(FailureReason::classify(
                        &error,
                    ))))?;
                }
            }
        }
        failures.flush();
        Ok(failures.logged)
    }
}

pub(super) struct Running {
    selection: u64,
    cancel: Arc<AtomicBool>,
    updates: Receiver<Outcome>,
    handle: JoinHandle<Result<bool>>,
    started: Instant,
    activity: FileActivity,
    first_failure: Option<Failure>,
}

impl Running {
    fn start(ctx: &Context, files: &Files, selection: u64, batch: Batch) -> Result<Self> {
        let kind = batch.kind;
        let total = batch.items.len();
        let (tx, rx) = unbounded();
        let cancel = Arc::<AtomicBool>::default();
        let stop = Arc::clone(&cancel);
        let catalog = files.engine.catalog.clone();
        let sender = files.engine.file_receipts();
        let repaint = ctx.clone();
        let started = Instant::now();
        let handle = thread::Builder::new()
            .name("Folira file operations".into())
            .spawn(move || {
                let mut last = None;
                let result = batch.run(
                    &stop,
                    |entry| {
                        let valid =
                            current(&catalog.read().expect("catalog"), entry.key, entry.stamp);
                        if stop.load(Ordering::Acquire) {
                            return Err(std::io::ErrorKind::Interrupted.into());
                        }
                        if !valid {
                            return Err(std::io::Error::other(
                                "File changed: indexed object replaced",
                            ));
                        }
                        execute(kind, entry, &batch.mounts)
                    },
                    |receipt| sender.send(vec![receipt]),
                    |update| {
                        tx.send(update)
                            .map_err(|_| anyhow::anyhow!("file operation receiver closed"))?;
                        if last.is_none_or(|t: Instant| t.elapsed() >= PROGRESS_INTERVAL) {
                            last = Some(Instant::now());
                            ui_kit::motion::request_repaint_if_visible(&repaint);
                        }
                        Ok(())
                    },
                );
                repaint.request_repaint();
                result
            })?;
        ctx.request_repaint_after(DISPLAY_AFTER);
        Ok(Self {
            selection,
            cancel,
            updates: rx,
            handle,
            started,
            first_failure: None,
            activity: FileActivity {
                kind,
                total,
                done: 0,
                failed: 0,
                stopping: false,
            },
        })
    }

    fn finish(self, s: &Strings) -> Result<Message> {
        let logged = join(self.handle)?;
        Ok(summary(self.activity, self.first_failure, logged, s))
    }
}

fn summary(
    activity: FileActivity,
    first_failure: Option<Failure>,
    logged: bool,
    s: &Strings,
) -> Message {
    let FileActivity {
        kind,
        total,
        done,
        failed,
        ..
    } = activity;
    let remaining = total - done - failed;
    let success = match kind {
        FileOperation::Trash => Message::Trashed(done),
        FileOperation::Delete => Message::DeletedPermanently(done),
        FileOperation::Restore => Message::Restored(done),
    };
    let mut summary = if let Some(reason) = first_failure {
        s.batch_partial_tpl
            .replace("{done}", &crate::browser::grouped(done))
            .replace("{failed}", &crate::browser::grouped(failed))
            .replace("{reason}", reason.label(s))
    } else if remaining == 0 {
        return success;
    } else {
        success.text(s)
    };
    if remaining > 0 {
        write!(
            summary,
            " · {} {}",
            s.file_not_run,
            crate::browser::grouped(remaining)
        )
        .expect("formatting file summary");
    }
    Message::BatchPartial {
        summary,
        has_log: logged,
    }
}

fn join(handle: JoinHandle<Result<bool>>) -> Result<bool> {
    handle
        .join()
        .map_err(|_| anyhow::anyhow!("file operation worker stopped"))?
}

impl Files {
    pub(super) fn confirm_delete(&mut self, ctx: &Context, s: &Strings) -> Result<()> {
        let pending = self.confirmation.take().context(s.changed)?;
        ensure!(self.operation.is_none(), s.file_operation_busy);
        let kind = match pending.mode {
            DeleteMode::MoveToTrash => FileOperation::Trash,
            DeleteMode::DeletePermanently => FileOperation::Delete,
        };
        self.operation = Some(Running::start(
            ctx,
            self,
            pending.selection,
            Batch {
                kind,
                mounts: HashMap::new(),
                items: pending.items,
            },
        )?);
        Ok(())
    }

    pub(super) fn start_restore(&mut self, ctx: &Context, c: &Catalog, s: &Strings) -> Result<()> {
        let mut mounts = HashMap::new();
        let mut items = Vec::new();
        for (key, _) in self
            .model
            .selected
            .collect_top_level_trash(c, s.changed, s.protected)?
        {
            let index = c.index(key.volume).context(s.changed)?;
            if crate::browser::is_in_trash(index, key.entry) {
                mounts
                    .entry(key.volume)
                    .or_insert_with(|| index.volume.mount.clone());
                items.push(PendingEntry::capture(c, key, s)?);
            }
        }
        if !items.is_empty() {
            self.operation = Some(Running::start(
                ctx,
                self,
                self.model.selected.user_revision(),
                Batch {
                    kind: FileOperation::Restore,
                    mounts,
                    items,
                },
            )?);
        }
        Ok(())
    }

    pub(super) fn poll_files(
        &mut self,
        ctx: &Context,
        c: &Catalog,
        s: &Strings,
    ) -> Result<Option<Message>> {
        let Some(job) = &mut self.operation else {
            return Ok(None);
        };
        let finished = job.handle.is_finished();
        let mut completed = Vec::new();
        for outcome in job.updates.try_iter().take(4096) {
            match outcome {
                Outcome::Applied(key, stamp) => {
                    job.activity.done += 1;
                    if current(c, key, stamp) {
                        completed.push(key);
                    }
                }
                Outcome::Failed(reason) => {
                    job.activity.failed += 1;
                    job.first_failure.get_or_insert(reason);
                }
            }
        }
        remove_if_unchanged(&mut self.model.selected, job.selection, c, &completed);
        if finished && job.updates.is_empty() {
            return self
                .operation
                .take()
                .expect("finished job")
                .finish(s)
                .map(Some);
        }
        if job.updates.is_empty() {
            ui_kit::motion::request_repaint_after_if_visible(ctx, PROGRESS_INTERVAL);
        } else {
            ui_kit::motion::request_repaint_if_visible(ctx);
        }
        Ok(None)
    }
    pub(in crate::app) fn file_operation_active(&self) -> bool {
        self.operation.is_some()
    }
    pub(in crate::app) fn file_activity(&self) -> Option<FileActivity> {
        self.operation
            .as_ref()
            .filter(|job| job.started.elapsed() >= DISPLAY_AFTER)
            .map(|job| job.activity)
    }
    pub(in crate::app) fn cancel_files(&mut self) {
        if let Some(job) = self.operation.as_mut() {
            job.activity.stopping = true;
            job.cancel.store(true, Ordering::Release);
        }
    }
    pub(in crate::app) fn stop_file_operations(&mut self) {
        self.cancel_files();
        if let Some(job) = self.operation.take()
            && let Err(e) = join(job.handle)
        {
            crate::logging::record_error("file_operations", &e);
        }
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        self.stop_file_operations();
    }
}

fn remove_if_unchanged(
    selected: &mut crate::browser::Selection,
    revision: u64,
    catalog: &Catalog,
    completed: &[Key],
) {
    if !completed.is_empty() && revision == selected.user_revision() {
        selected.remove_completed(catalog, completed);
    }
}

#[cfg(test)]
mod tests;
