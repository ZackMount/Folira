use super::{App, AuthTarget, PermissionGuideState, PermissionMode, PermissionTab, short_path};
use crate::{
    notifications::Message,
    preferences::permissions::{FolderDecision, PermissionSettings},
};
use crossbeam_channel::{Receiver, TryRecvError};
use egui::Context;
use fs_macos::permissions::{self, FolderAccess, ProtectedFolder};
use std::{
    path::{Path, PathBuf},
    thread,
    time::Instant,
};

impl AuthTarget {
    pub(super) fn path(&self) -> &Path {
        match self {
            Self::Protected(_, p) | Self::Selected(p) => p,
        }
    }

    fn selected(path: PathBuf, home: &Path) -> Self {
        // A grant for a child of Documents does not establish access to its
        // siblings or to Documents itself.
        if let Some(folder) = ProtectedFolder::containing(&path, home)
            && folder.path(home) == path
        {
            return Self::Protected(folder, path);
        }
        Self::Selected(path)
    }

    fn record(&self, permissions: &mut PermissionSettings, result: FolderAccess) -> bool {
        if let Self::Protected(folder, path) = self {
            let decision = match result {
                FolderAccess::Granted => FolderDecision::Granted,
                FolderAccess::Denied => FolderDecision::Denied,
                FolderAccess::NotFound | FolderAccess::Error => FolderDecision::Skipped,
            };
            permissions.set_decision(*folder, decision);
            if result != FolderAccess::Granted {
                permissions.remove_scoped_folder(path);
                return true;
            }
        }
        if result == FolderAccess::Granted {
            permissions.upsert_scoped_folder(self.path().to_owned(), true);
            return true;
        }
        false
    }
}

impl PermissionGuideState {
    pub(super) fn cancel_folder_requests(&mut self) {
        // System sheets may finish after this guide has closed and reopened.
        // Each request owns its receiver; a late answer cannot affect a new session.
        self.picker_rx = None;
        self.probe_rx = None;
        self.active_probe = None;
        self.pending_probes.clear();
    }
}

fn reply<T>(channel: &mut Option<Receiver<T>>) -> Option<T> {
    match channel.as_ref()?.try_recv() {
        Ok(value) => {
            *channel = None;
            Some(value)
        }
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => {
            *channel = None;
            crate::logging::warn("permission", "Folder request ended without a response");
            None
        }
    }
}

impl App {
    pub(in crate::app) fn poll_permission_guide(&mut self, ctx: &Context) {
        let guide = &mut self.overlays.permission_guide;
        if !guide.open
            || guide.tab != PermissionTab::Scoped
            || self.access == permissions::Access::LikelyGranted
        {
            if guide.is_busy() {
                guide.cancel_folder_requests();
            }
            return;
        }
        let mut changed = false;
        let result = reply(&mut guide.probe_rx);
        if guide.probe_rx.is_none() {
            guide.active_probe = None;
        }
        if let Some((target, access)) = result {
            if let AuthTarget::Protected(folder, _) = &target {
                guide.selected_for_batch.remove(folder.key());
            }
            changed = target.record(&mut self.state.permissions, access);
            if !changed {
                let s = self.state.locale.strings();
                let label = if access == FolderAccess::Denied {
                    s.perm_folder_denied
                } else {
                    s.perm_skipped
                };
                self.notices.push(
                    ctx,
                    Message::Error {
                        summary: format!("{} · {}", short_path(target.path(), &self.home), label),
                        has_log: false,
                    },
                );
            }
        }
        if let Some(paths) = reply(&mut guide.picker_rx) {
            let mut targets = Vec::new();
            for raw in paths {
                match raw.canonicalize() {
                    Ok(path) => targets.push(AuthTarget::selected(path, &self.home)),
                    Err(error) => self.error_with(ctx, "permission", &error.into()),
                }
            }
            self.enqueue_folder_probes(ctx, targets);
        } else if guide.active_probe.is_none()
            && let Some(next) = guide.pending_probes.pop_front()
        {
            self.start_folder_probe(ctx, next);
        }
        if changed {
            if self.state.permissions.mode == PermissionMode::Scoped
                && let Err(e) = self.sync_index_target()
            {
                self.error(ctx, &e);
            }
            self.save_at = Some(Instant::now());
            ctx.request_repaint();
        }
    }

    pub(super) fn enqueue_folder_probes(&mut self, ctx: &Context, targets: Vec<AuthTarget>) {
        for target in targets {
            let already = self.overlays.permission_guide.active_probe.as_ref() == Some(&target)
                || self
                    .overlays
                    .permission_guide
                    .pending_probes
                    .contains(&target);
            if !already {
                self.overlays
                    .permission_guide
                    .pending_probes
                    .push_back(target);
            }
        }
        if self.overlays.permission_guide.active_probe.is_none()
            && let Some(next) = self.overlays.permission_guide.pending_probes.pop_front()
        {
            self.start_folder_probe(ctx, next);
        }
    }

    pub(super) fn pick_custom_folders(&mut self, ctx: &Context) {
        if self.overlays.permission_guide.picker_rx.is_some() {
            return;
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        let repaint = ctx.clone();
        let title = self.state.locale.strings().perm_add_folder.to_owned();
        if ui_kit::macos::panel::pick_directories(&title, move |paths| {
            if tx.send(paths).is_ok() {
                repaint.request_repaint_of(egui::ViewportId::ROOT);
            }
        }) {
            self.overlays.permission_guide.picker_rx = Some(rx);
        }
    }

    fn start_folder_probe(&mut self, ctx: &Context, target: AuthTarget) {
        if self.overlays.permission_guide.probe_rx.is_some() {
            return;
        }
        let path = target.path().to_path_buf();
        self.overlays.permission_guide.active_probe = Some(target.clone());
        let (tx, rx) = crossbeam_channel::bounded(1);
        let repaint = ctx.clone();
        self.overlays.permission_guide.probe_rx = Some(rx);
        thread::spawn(move || {
            let access = permissions::request_folder_access(&path);
            if tx.send((target, access)).is_ok() {
                repaint.request_repaint_of(egui::ViewportId::ROOT);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn choosing_a_subfolder_never_approves_its_parent() {
        let home = Path::new("/Users/demo");
        let folder = ProtectedFolder::Documents;
        let parent = folder.path(home);
        let child = parent.join("Selected");
        let mut p = PermissionSettings::default();
        let target = AuthTarget::selected(child.clone(), home);
        assert!(target.record(&mut p, FolderAccess::Granted));
        assert_eq!(p.decision(folder), FolderDecision::Unasked);
        assert_eq!(p.active_scoped_roots(), std::slice::from_ref(&child));
        assert_eq!(p.access_scope(home).approved, std::slice::from_ref(&child));
        let whole = AuthTarget::selected(parent.clone(), home);
        assert!(whole.record(&mut p, FolderAccess::Denied));
        assert_eq!(p.decision(folder), FolderDecision::Denied);
        assert_eq!(p.access_scope(home).approved, [child]);
        assert!(whole.record(&mut p, FolderAccess::Granted));
        assert_eq!(p.decision(folder), FolderDecision::Granted);
        assert!(p.is_folder_enabled(&parent));
    }

    #[test]
    fn closed_picker_and_interrupted_probe_cannot_block_a_new_session() {
        let mut guide = PermissionGuideState::default();
        let (tx, rx) = crossbeam_channel::bounded(1);
        guide.picker_rx = Some(rx);
        assert!(guide.is_busy());
        guide.cancel_folder_requests();
        assert!(!guide.is_busy());
        assert!(tx.send(vec![PathBuf::from("/old")]).is_err());
        let (sender, receiver) = crossbeam_channel::bounded::<Vec<PathBuf>>(1);
        guide.picker_rx = Some(receiver);
        assert!(reply(&mut guide.picker_rx).is_none());
        assert!(guide.is_busy());
        drop(sender);
        assert!(reply(&mut guide.picker_rx).is_none());
        assert!(!guide.is_busy());
    }
}
