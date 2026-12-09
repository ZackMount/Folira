use super::{Catalog, Files, Strings, VolumeId, actions, bytes, target};
use crate::browser::Op;
use anyhow::{Context as _, Result, ensure};
use fs_macos::actions::Target;
use std::path::PathBuf;
use ui_kit::{components as c, tokens::Tone};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeleteMode {
    MoveToTrash,
    DeletePermanently,
}

pub struct PendingEntry {
    pub volume: VolumeId,
    pub original_path: PathBuf,
    pub target: Target,
}

pub struct Confirmation {
    pub mode: DeleteMode,
    pub items: Vec<PendingEntry>,
    pub allocated: u64,
}

pub(super) struct RestoreJob {
    pub volume: VolumeId,
    pub original_path: PathBuf,
    pub trash_path: PathBuf,
    pub dest_path: PathBuf,
    pub target: Target,
}

impl Files {
    pub(super) fn prepare_trash_or_delete(&mut self, c: &Catalog, s: &Strings) -> Result<()> {
        let entries = self
            .model
            .selected
            .collect_top_level_trash(c, s.changed, s.protected)?;
        let mut live_items = Vec::new();
        let mut live_allocated = 0u64;
        let mut trashed_items = Vec::new();
        let mut trashed_allocated = 0u64;

        for (k, size_bytes) in entries {
            let loaded = c.volumes.get(&k.volume).context(s.changed)?;
            let original_path = crate::browser::path(loaded.index(), k.entry);
            let entry = PendingEntry {
                volume: k.volume,
                original_path,
                target: target(loaded, k.entry),
            };
            if crate::browser::is_in_trash(loaded.index(), k.entry) {
                trashed_allocated = trashed_allocated
                    .checked_add(size_bytes)
                    .context("allocation overflow")?;
                trashed_items.push(entry);
            } else {
                live_allocated = live_allocated
                    .checked_add(size_bytes)
                    .context("allocation overflow")?;
                live_items.push(entry);
            }
        }

        if !live_items.is_empty() {
            self.confirmation = Some(Confirmation {
                mode: DeleteMode::MoveToTrash,
                items: live_items,
                allocated: live_allocated,
            });
            return Ok(());
        }

        for item in &trashed_items {
            ensure!(actions::is_trash_entry_path(&item.target.path), s.protected);
        }
        self.confirmation = Some(Confirmation {
            mode: DeleteMode::DeletePermanently,
            items: trashed_items,
            allocated: trashed_allocated,
        });
        Ok(())
    }

    pub(super) fn collect_restore_jobs(
        &self,
        c: &Catalog,
        s: &Strings,
    ) -> Result<Option<Vec<RestoreJob>>> {
        let entries = self
            .model
            .selected
            .collect_top_level_trash(c, s.changed, s.protected)?;
        let mut any_trashed = false;
        let mut jobs = Vec::new();
        for (k, _) in entries {
            let loaded = c.volumes.get(&k.volume).context(s.changed)?;
            if !crate::browser::is_in_trash(loaded.index(), k.entry) {
                continue;
            }
            any_trashed = true;
            if let Some((trash_path, dest_path)) = loaded.resolve_restore_target(k.entry) {
                jobs.push(RestoreJob {
                    volume: k.volume,
                    original_path: crate::browser::path(loaded.index(), k.entry),
                    trash_path,
                    dest_path,
                    target: target(loaded, k.entry),
                });
            }
        }
        if !any_trashed {
            return Ok(None);
        }
        ensure!(!jobs.is_empty(), s.restore_origin_unknown);
        Ok(Some(jobs))
    }

    pub(super) fn run_restore_jobs(
        &mut self,
        jobs: Vec<RestoreJob>,
        s: &Strings,
    ) -> Result<crate::notifications::Message> {
        let mut restored = Vec::with_capacity(jobs.len());
        let mut failures: Vec<fs_macos::actions::ItemFailure> = Vec::new();
        for job in jobs {
            match actions::restore_from_trash_verified(
                &job.trash_path,
                &job.dest_path,
                Some(&job.target),
            ) {
                Ok(actual) => restored.push((job.volume, job.original_path, actual)),
                Err(err) => failures.push(fs_macos::actions::ItemFailure {
                    path: job.original_path,
                    kind: err.kind(),
                    reason: fs_macos::actions::FailureReason::classify(&err),
                    message: err.to_string(),
                }),
            }
        }
        let count = restored.len();
        if !restored.is_empty() {
            self.engine.restore_trashed(restored)?;
        }
        if failures.is_empty() {
            return Ok(crate::notifications::Message::Restored(count));
        }
        if count > 0 {
            return Ok(crate::notifications::batch_partial_notice(
                "restore", count, &failures, s,
            ));
        }
        let first = &failures[0];
        let reason = crate::notifications::failure_reason_label(first.reason, s);
        let has_log = crate::logging::record_error_detail("restore", &first.message).is_some();
        Ok(crate::notifications::Message::Error {
            summary: reason.into(),
            has_log,
        })
    }

    #[must_use]
    pub fn confirmation_title<'a>(&self, s: &'a Strings) -> &'a str {
        match self.confirmation.as_ref().map(|c| c.mode) {
            Some(DeleteMode::DeletePermanently) => s.confirm_delete_permanently,
            Some(DeleteMode::MoveToTrash) | None => s.confirm_trash,
        }
    }

    pub fn confirm(&mut self, ui: &mut egui::Ui, s: &Strings) -> Option<Op> {
        let pending = self.confirmation.as_ref()?;
        let p = ui_kit::tokens::palette(ui.ctx());
        ui.set_width(420.);
        ui.set_max_width(420.);

        if pending.mode == DeleteMode::DeletePermanently {
            c::banner(ui, Tone::Danger, s.delete_permanently_warning, None, false);
        }

        c::label(
            ui,
            format!(
                "{} {} · {} {}",
                crate::browser::grouped(pending.items.len()),
                s.items,
                s.allocated,
                bytes(pending.allocated)
            ),
        );
        c::surface(ui, c::SurfaceKind::Inset, ui_kit::tokens::Space::MD, |ui| {
            egui::ScrollArea::vertical().max_height(180.).show_rows(
                ui,
                ui_kit::theme::row_height(ui.ctx()),
                pending.items.len(),
                |ui, range| {
                    for i in range {
                        let text = pending.items[i].original_path.display().to_string();
                        c::tooltip(c::truncate_label(ui, &text, p.text), text);
                    }
                },
            );
        });

        match pending.mode {
            DeleteMode::MoveToTrash => {
                c::wrap_caption(ui, s.trash_note, p.subtext);
                c::confirm_buttons(ui, s.cancel, s.trash, true)
                    .map(|yes| if yes { Op::Confirm } else { Op::Cancel })
            }
            DeleteMode::DeletePermanently => {
                c::confirm_buttons(ui, s.cancel, s.confirm_delete_permanently_action, true)
                    .map(|yes| if yes { Op::Confirm } else { Op::Cancel })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Confirmation, DeleteMode, PendingEntry};
    use crate::i18n::Locale;
    use fs_index::VolumeId;
    use fs_macos::actions::Target;
    use std::path::PathBuf;

    #[test]
    fn permanent_delete_confirmation_uses_distinct_danger_copy_across_locales() {
        let conf = Confirmation {
            mode: DeleteMode::DeletePermanently,
            items: vec![PendingEntry {
                volume: VolumeId(1),
                original_path: PathBuf::from("/Users/test/Desktop/movie.mp4"),
                target: Target {
                    path: PathBuf::from("/Users/test/.Trash/movie.mp4"),
                    inode: 1,
                    created: 1,
                    device: 1,
                },
            }],
            allocated: 4096,
        };
        assert_eq!(conf.mode, DeleteMode::DeletePermanently);
        assert_eq!(conf.items.len(), 1);
        for locale in Locale::ALL {
            let s = locale.strings();
            assert_ne!(s.confirm_delete_permanently, s.confirm_trash);
            assert_ne!(s.delete_permanently_warning, "");
            assert_ne!(s.confirm_delete_permanently_action, "");
        }
    }
}
