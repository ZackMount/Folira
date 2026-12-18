use crate::engine::IndexTarget;
use fs_macos::{
    apfs::AccessScope,
    permissions::{Access, ProtectedFolder},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const fn default_true() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionMode {
    #[default]
    Undecided,
    FullDisk,
    Scoped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FolderDecision {
    #[default]
    Unasked,
    Granted,
    Denied,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopedFolder {
    pub path: PathBuf,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupReason {
    Ready,
    FirstLaunch,
    UpdatedReauth,
    FdaRevoked,
    ScopedEmpty,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PermissionSettings {
    pub mode: PermissionMode,
    /// Allowlisted directories indexed in [`PermissionMode::Scoped`] (Scheme A).
    pub scoped_folders: Vec<ScopedFolder>,
    /// Last known authorization state for each macOS TCC-protected standard folder.
    pub protected_decisions: BTreeMap<String, FolderDecision>,
    /// Opt-in flag allowing traversal of protected media library bundles
    /// (`.photoslibrary`, `.musiclibrary`, `.tvlibrary`) when Full Disk Access is off.
    pub include_media_libraries: bool,
    /// Last launched application version, used to detect updates that reset macOS FDA.
    pub last_launched_version: Option<String>,
    /// Explicit marker written right before an in-app update relaunches Folira.
    pub pending_update_reauth: bool,
    /// A system-initiated Quit & Reopen carries no arguments. Only resume a
    /// recent in-progress setup, never after an ordinary launch days later.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setup_started_at: Option<i64>,
}

impl PermissionSettings {
    pub fn take_setup_resume(&mut self, now: i64) -> bool {
        self.setup_started_at.take().is_some_and(|start| {
            now.checked_sub(start)
                .is_some_and(|age| (0..900).contains(&age))
        })
    }
    #[must_use]
    pub fn decision(&self, folder: ProtectedFolder) -> FolderDecision {
        self.protected_decisions
            .get(folder.key())
            .copied()
            .unwrap_or_default()
    }

    pub fn set_decision(&mut self, folder: ProtectedFolder, decision: FolderDecision) {
        self.protected_decisions
            .insert(folder.key().to_owned(), decision);
    }

    #[must_use]
    pub fn is_folder_enabled(&self, path: &Path) -> bool {
        self.scoped_folders
            .iter()
            .any(|entry| entry.path == path && entry.enabled)
    }

    pub fn upsert_scoped_folder(&mut self, path: PathBuf, enabled: bool) {
        if let Some(existing) = self.scoped_folders.iter_mut().find(|e| e.path == path) {
            existing.enabled = enabled;
        } else {
            self.scoped_folders.push(ScopedFolder { path, enabled });
        }
    }

    pub fn remove_scoped_folder(&mut self, path: &Path) {
        self.scoped_folders.retain(|e| e.path != path);
    }

    #[must_use]
    pub fn active_scoped_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = self
            .scoped_folders
            .iter()
            .filter(|e| e.enabled)
            .map(|e| e.path.clone())
            .collect();
        roots.sort();
        roots.dedup();
        roots
    }

    #[must_use]
    pub fn access_scope(&self, home: &Path) -> AccessScope {
        let mut approved = self.active_scoped_roots();
        for folder in ProtectedFolder::ALL {
            if self.decision(folder) == FolderDecision::Granted {
                let path = folder.path(home);
                if !approved.contains(&path) {
                    approved.push(path);
                }
            }
        }
        approved.sort();
        approved.dedup();
        AccessScope {
            approved,
            include_media_libraries: self.include_media_libraries,
        }
    }

    /// Reconcile persisted permission mode with the live FDA probe and app version on startup.
    pub fn resolve_startup(&mut self, access: Access, current_version: &str) -> StartupReason {
        let version_changed = self
            .last_launched_version
            .as_deref()
            .is_some_and(|prev| prev != current_version);
        let update_flagged = std::mem::take(&mut self.pending_update_reauth);
        self.last_launched_version = Some(current_version.to_owned());

        if access == Access::LikelyGranted {
            self.mode = PermissionMode::FullDisk;
            return StartupReason::Ready;
        }

        if update_flagged || (version_changed && self.mode == PermissionMode::FullDisk) {
            self.mode = PermissionMode::FullDisk;
            return StartupReason::UpdatedReauth;
        }

        match self.mode {
            PermissionMode::Undecided => StartupReason::FirstLaunch,
            PermissionMode::FullDisk => StartupReason::FdaRevoked,
            PermissionMode::Scoped => {
                if self.active_scoped_roots().is_empty() {
                    StartupReason::ScopedEmpty
                } else {
                    StartupReason::Ready
                }
            }
        }
    }

    #[must_use]
    pub fn effective_target(&self, cli_roots: &[PathBuf], access: Access) -> IndexTarget {
        if !cli_roots.is_empty() {
            return IndexTarget::Scoped(cli_roots.to_vec());
        }
        if access == Access::LikelyGranted {
            return IndexTarget::FullDisk;
        }
        match self.mode {
            PermissionMode::Scoped => {
                let roots = self.active_scoped_roots();
                if roots.is_empty() {
                    IndexTarget::Paused
                } else {
                    IndexTarget::Scoped(roots)
                }
            }
            PermissionMode::Undecided | PermissionMode::FullDisk => IndexTarget::Paused,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_launch_without_fda_pauses_indexing() {
        let mut perms = PermissionSettings::default();
        assert_eq!(
            perms.resolve_startup(Access::Denied, "0.1.6"),
            StartupReason::FirstLaunch
        );
        assert_eq!(
            perms.effective_target(&[], Access::Denied),
            IndexTarget::Paused
        );
    }

    #[test]
    fn granted_fda_auto_upgrades_from_scoped_or_undecided() {
        let mut perms = PermissionSettings {
            mode: PermissionMode::Scoped,
            ..Default::default()
        };
        assert_eq!(
            perms.resolve_startup(Access::LikelyGranted, "0.1.6"),
            StartupReason::Ready
        );
        assert_eq!(perms.mode, PermissionMode::FullDisk);
        assert_eq!(
            perms.effective_target(&[], Access::LikelyGranted),
            IndexTarget::FullDisk
        );
    }

    #[test]
    fn in_app_update_with_reset_fda_triggers_reauth_and_pauses() {
        let mut perms = PermissionSettings {
            mode: PermissionMode::FullDisk,
            last_launched_version: Some("0.1.5".into()),
            pending_update_reauth: true,
            ..Default::default()
        };
        assert_eq!(
            perms.resolve_startup(Access::Denied, "0.1.6"),
            StartupReason::UpdatedReauth
        );
        assert!(!perms.pending_update_reauth);
        assert_eq!(perms.last_launched_version.as_deref(), Some("0.1.6"));
        assert_eq!(
            perms.effective_target(&[], Access::Denied),
            IndexTarget::Paused
        );
    }

    #[test]
    fn scoped_mode_scans_only_enabled_allowlisted_roots() {
        let mut perms = PermissionSettings {
            mode: PermissionMode::Scoped,
            ..Default::default()
        };
        perms.upsert_scoped_folder("/Users/alice/Documents".into(), true);
        perms.upsert_scoped_folder("/Users/alice/Downloads".into(), false);
        assert_eq!(
            perms.resolve_startup(Access::Denied, "0.1.6"),
            StartupReason::Ready
        );
        assert_eq!(
            perms.effective_target(&[], Access::Denied),
            IndexTarget::Scoped(vec![PathBuf::from("/Users/alice/Documents")])
        );
    }
}
