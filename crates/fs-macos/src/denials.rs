use crate::{apfs, permissions};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs, io,
    os::{macos::fs::MetadataExt as MacMetadata, unix::fs::MetadataExt},
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

/// Darwin `SF_RESTRICTED` (`sys/stat.h`): marks files/directories protected by SIP.
const SF_RESTRICTED: u32 = 0x0008_0000;

/// Stage where a permission denial occurred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DenialSource {
    Scan,
    Journal,
    Repair,
}

/// Diagnosed macOS cause for an `EPERM` / `EACCES` refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DenialReason {
    TccFullDiskAccess,
    TccProtectedFolder,
    TccMediaLibrary,
    TccRemovableVolume,
    SystemIntegrityOrDataVault,
    RootOrDaemonOnly,
    OtherUserAccount,
    RestrictedPermissions,
    AccessDeniedOther,
}

/// macOS permission or privilege required to read the denied path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MissingPermission {
    FullDiskAccess,
    FilesAndFolders,
    MediaLibrary,
    RemovableVolumes,
    SystemProtected,
    AdministratorRoot,
    OtherUserAccess,
    OwnerReadPermission,
}

/// System Settings Privacy & Security pane that can resolve a missing permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsPane {
    FullDiskAccess,
    FilesAndFolders,
}

impl MissingPermission {
    pub const ALL: [Self; 8] = [
        Self::FullDiskAccess,
        Self::FilesAndFolders,
        Self::MediaLibrary,
        Self::RemovableVolumes,
        Self::OwnerReadPermission,
        Self::AdministratorRoot,
        Self::SystemProtected,
        Self::OtherUserAccess,
    ];

    /// Whether the user can unlock this permission in macOS Privacy & Security settings.
    #[must_use]
    pub const fn is_grantable(self) -> bool {
        matches!(
            self,
            Self::FullDiskAccess
                | Self::FilesAndFolders
                | Self::MediaLibrary
                | Self::RemovableVolumes
        )
    }

    #[must_use]
    pub const fn settings_pane(self) -> Option<SettingsPane> {
        match self {
            Self::FullDiskAccess | Self::MediaLibrary => Some(SettingsPane::FullDiskAccess),
            Self::FilesAndFolders | Self::RemovableVolumes => Some(SettingsPane::FilesAndFolders),
            Self::SystemProtected
            | Self::AdministratorRoot
            | Self::OtherUserAccess
            | Self::OwnerReadPermission => None,
        }
    }
}

/// One deduplicated denied path with Darwin diagnostic metadata and hit counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeniedEntry {
    #[serde(with = "native_path")]
    pub path: PathBuf,
    pub reason: DenialReason,
    pub missing: MissingPermission,
    pub source: DenialSource,
    pub errno: Option<i32>,
    pub owner_uid: Option<u32>,
    pub mode: Option<u32>,
    pub sip_restricted: bool,
    pub occurrences: u64,
    pub last_seen_us: i64,
}

// PathBuf's default JSON representation cannot round-trip non-UTF-8 names.
mod native_path {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::{
        ffi::OsString,
        path::{Path, PathBuf},
    };

    pub fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        path.as_os_str().serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
        OsString::deserialize(deserializer).map(PathBuf::from)
    }
}

impl DeniedEntry {
    #[must_use]
    pub const fn errno_code(&self) -> Option<&'static str> {
        match self.errno {
            Some(libc::EPERM) => Some("EPERM"),
            Some(libc::EACCES) => Some("EACCES"),
            _ => None,
        }
    }
}

/// Deduplicated per-volume ledger of permission-denied paths and diagnoses.
#[derive(Debug, Clone, Default)]
pub struct DenialLedger {
    entries: Vec<DeniedEntry>,
    index_by_path: HashMap<PathBuf, DenialSlot>,
    total_events: u64,
    revision: u64,
    last_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy)]
struct DenialSlot {
    index: usize,
    enumerated: bool,
}

impl DenialLedger {
    /// A readable directory can still contain a gap from an earlier refusal.
    #[must_use]
    pub fn needs_enumeration(&self, path: &Path) -> bool {
        self.index_by_path.get(path).is_some_and(|s| !s.enumerated)
    }

    // Keep the event and its diagnosis. A successful listing only tells us
    // we can skip repeating the same repair in this live index.
    pub(crate) fn enumerated(&mut self, path: &Path) {
        if let Some(slot) = self.index_by_path.get_mut(path) {
            slot.enumerated = true;
        }
    }

    /// Record a `PermissionDenied` error at its boundary, classifying once on first sight.
    pub fn record(
        &mut self,
        path: PathBuf,
        error: &io::Error,
        source: DenialSource,
        full_disk_access: bool,
    ) {
        let now = now_us();
        self.total_events += 1;
        self.revision += 1;
        self.last_path = Some(path.clone());

        if let Some(slot) = self.index_by_path.get_mut(&path) {
            slot.enumerated = false;
            let entry = &mut self.entries[slot.index];
            entry.occurrences += 1;
            entry.last_seen_us = now;
            entry.source = source;
            if entry.errno.is_none() {
                entry.errno = error.raw_os_error();
            }
            return;
        }

        let entry = diagnose_path(path, error.raw_os_error(), source, full_disk_access, now);
        self.insert_entry(entry);
    }

    /// Insert a pre-built entry (also used by tests to verify rendering and filtering).
    pub fn record_entry(&mut self, entry: DeniedEntry) {
        self.total_events += entry.occurrences.max(1);
        self.revision += 1;
        self.last_path = Some(entry.path.clone());
        if let Some(slot) = self.index_by_path.get_mut(&entry.path) {
            slot.enumerated = false;
            let existing = &mut self.entries[slot.index];
            existing.occurrences += entry.occurrences.max(1);
            existing.last_seen_us = existing.last_seen_us.max(entry.last_seen_us);
            existing.source = entry.source;
            return;
        }
        self.insert_entry(entry);
    }

    fn insert_entry(&mut self, entry: DeniedEntry) {
        self.index_by_path.insert(
            entry.path.clone(),
            DenialSlot {
                index: self.entries.len(),
                enumerated: false,
            },
        );
        self.entries.push(entry);
    }

    #[must_use]
    pub fn total_events(&self) -> u64 {
        self.total_events
    }

    #[must_use]
    pub fn unique_count(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.total_events == 0
    }

    #[must_use]
    pub fn entries(&self) -> &[DeniedEntry] {
        &self.entries
    }

    #[must_use]
    pub fn last_path(&self) -> Option<&Path> {
        self.last_path.as_deref()
    }

    /// Return entries sorted by most recent hit, then highest occurrence count, then path.
    #[must_use]
    pub fn sorted_recent(&self) -> Vec<&DeniedEntry> {
        let mut list: Vec<&DeniedEntry> = self.entries.iter().collect();
        list.sort_by(|a, b| {
            b.last_seen_us
                .cmp(&a.last_seen_us)
                .then_with(|| b.occurrences.cmp(&a.occurrences))
                .then_with(|| a.path.cmp(&b.path))
        });
        list
    }

    /// Return up to `limit` most recent denied entries plus the remaining unique count.
    #[must_use]
    pub fn preview(&self, limit: usize) -> (Vec<&DeniedEntry>, usize) {
        let mut sorted = self.sorted_recent();
        let total = self.entries.len();
        sorted.truncate(limit);
        let remaining = total.saturating_sub(sorted.len());
        (sorted, remaining)
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct StatProbe {
    uid: Option<u32>,
    mode: Option<u32>,
    sip_restricted: bool,
}

fn current_euid() -> u32 {
    // SAFETY: `geteuid` takes no arguments and cannot fail on POSIX/Darwin.
    unsafe { libc::geteuid() }
}

fn now_us() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_micros()).ok())
        .unwrap_or(0)
}

fn probe_stat(path: &Path) -> StatProbe {
    let from_meta = |m: fs::Metadata| StatProbe {
        uid: Some(m.uid()),
        mode: Some(m.mode() & 0o7777),
        sip_restricted: m.st_flags() & SF_RESTRICTED != 0,
    };
    if let Ok(m) = fs::symlink_metadata(path) {
        return from_meta(m);
    }
    // When `lstat(path)` itself is blocked by an unreadable parent, walk up at most
    // 3 ancestors to recover the blocking directory's owner/mode/SIP flags.
    let mut cursor = path.parent();
    for _ in 0..3 {
        let Some(parent) = cursor else {
            break;
        };
        if let Ok(m) = fs::symlink_metadata(parent) {
            return from_meta(m);
        }
        cursor = parent.parent();
    }
    StatProbe::default()
}

fn diagnose_path(
    path: PathBuf,
    errno: Option<i32>,
    source: DenialSource,
    full_disk_access: bool,
    now: i64,
) -> DeniedEntry {
    let probe = probe_stat(&path);
    let (reason, missing) = classify(&path, errno, full_disk_access, current_euid(), probe);
    DeniedEntry {
        path,
        reason,
        missing,
        source,
        errno,
        owner_uid: probe.uid,
        mode: probe.mode,
        sip_restricted: probe.sip_restricted,
        occurrences: 1,
        last_seen_us: now,
    }
}

fn has_media_bundle_ancestor(path: &Path) -> bool {
    path.ancestors().any(permissions::is_media_library_bundle)
}

fn is_tcc_system_fda_path(path: &Path) -> bool {
    const PREFIXES: &[&str] = &[
        "/Library/Application Support/com.apple.TCC",
        "/Library/Preferences/com.apple.TimeMachine.plist",
        "/private/var/db/Spotlight-V100",
        "/var/db/Spotlight-V100",
    ];
    if PREFIXES.iter().any(|p| path.starts_with(p)) {
        return true;
    }
    let mut comps = path.components();
    if comps.next() != Some(Component::RootDir)
        || comps.next().and_then(|c| c.as_os_str().to_str()) != Some("Users")
    {
        return false;
    }
    let _user = comps.next();
    matches!(
        comps.next().and_then(|c| c.as_os_str().to_str()),
        Some(".Trash")
    )
}

fn is_system_data_vault_path(path: &Path) -> bool {
    const VAULT_PREFIXES: &[&str] = &[
        "/private/var/db/ConfigurationProfiles/Store",
        "/var/db/ConfigurationProfiles/Store",
        "/private/var/protected",
        "/var/protected",
        "/Library/Application Support/Apple/ParentalControls",
    ];
    VAULT_PREFIXES.iter().any(|p| path.starts_with(p))
}

fn is_system_root_prefix(path: &Path) -> bool {
    const SYSTEM_PREFIXES: &[&str] = &[
        "/private/var/",
        "/var/",
        "/System/",
        "/Library/",
        "/private/etc/",
        "/etc/",
        "/usr/",
        "/sbin/",
        "/bin/",
    ];
    let s = path.to_string_lossy();
    SYSTEM_PREFIXES.iter().any(|p| s.starts_with(p))
}

fn classify(
    path: &Path,
    errno: Option<i32>,
    full_disk_access: bool,
    current_uid: u32,
    probe: StatProbe,
) -> (DenialReason, MissingPermission) {
    let is_eperm = errno == Some(libc::EPERM);
    let is_eacces = errno == Some(libc::EACCES);

    if is_eperm {
        // Known macOS TCC user folders, app data containers, media libraries, and removable
        // volumes returning EPERM are always TCC denials — even if an earlier FDA probe
        // succeeded (e.g. stale ad-hoc signature after rebuild or per-app data isolation).
        if has_media_bundle_ancestor(path) {
            return (
                DenialReason::TccMediaLibrary,
                MissingPermission::MediaLibrary,
            );
        }
        if permissions::is_protected_user_path(path) {
            return (
                DenialReason::TccProtectedFolder,
                MissingPermission::FilesAndFolders,
            );
        }
        if permissions::is_removable_volume_path(path) {
            return (
                DenialReason::TccRemovableVolume,
                MissingPermission::RemovableVolumes,
            );
        }
        if apfs::is_tcc_app_data_path(path) || is_tcc_system_fda_path(path) {
            return (
                DenialReason::TccFullDiskAccess,
                MissingPermission::FullDiskAccess,
            );
        }
        if probe.sip_restricted || is_system_data_vault_path(path) || full_disk_access {
            return (
                DenialReason::SystemIntegrityOrDataVault,
                MissingPermission::SystemProtected,
            );
        }
        return (
            DenialReason::TccFullDiskAccess,
            MissingPermission::FullDiskAccess,
        );
    }

    if probe.sip_restricted {
        return (
            DenialReason::SystemIntegrityOrDataVault,
            MissingPermission::SystemProtected,
        );
    }

    if is_eacces {
        return match probe.uid {
            Some(uid) if uid < 500 => (
                DenialReason::RootOrDaemonOnly,
                MissingPermission::AdministratorRoot,
            ),
            Some(uid) if uid == current_uid => (
                DenialReason::RestrictedPermissions,
                MissingPermission::OwnerReadPermission,
            ),
            Some(_) => (
                DenialReason::OtherUserAccount,
                MissingPermission::OtherUserAccess,
            ),
            None if is_system_root_prefix(path) => (
                DenialReason::RootOrDaemonOnly,
                MissingPermission::AdministratorRoot,
            ),
            None => (
                DenialReason::AccessDeniedOther,
                MissingPermission::OwnerReadPermission,
            ),
        };
    }

    if !full_disk_access
        && (apfs::is_tcc_app_data_path(path)
            || permissions::is_protected_user_path(path)
            || is_tcc_system_fda_path(path))
    {
        return (
            DenialReason::TccFullDiskAccess,
            MissingPermission::FullDiskAccess,
        );
    }

    (
        DenialReason::AccessDeniedOther,
        MissingPermission::OwnerReadPermission,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_tcc_eperm_denials_accurately() {
        let eperm = Some(libc::EPERM);
        let me = 501;
        let owned = StatProbe {
            uid: Some(me),
            mode: Some(0o700),
            ..Default::default()
        };

        assert_eq!(
            classify(
                Path::new("/Users/alice/Library/Safari"),
                eperm,
                false,
                me,
                owned
            ),
            (
                DenialReason::TccFullDiskAccess,
                MissingPermission::FullDiskAccess
            )
        );
        assert_eq!(
            classify(
                Path::new("/Users/alice/Documents/secret"),
                eperm,
                false,
                me,
                owned
            ),
            (
                DenialReason::TccProtectedFolder,
                MissingPermission::FilesAndFolders
            )
        );
        assert_eq!(
            classify(
                Path::new("/Users/alice/Pictures/Photos Library.photoslibrary/originals"),
                eperm,
                false,
                me,
                StatProbe::default()
            ),
            (
                DenialReason::TccMediaLibrary,
                MissingPermission::MediaLibrary
            )
        );
        assert_eq!(
            classify(
                Path::new("/Volumes/BackupSSD/Archive"),
                eperm,
                false,
                me,
                StatProbe::default()
            ),
            (
                DenialReason::TccRemovableVolume,
                MissingPermission::RemovableVolumes
            )
        );
        // User Desktop & App Containers returning EPERM must NEVER be misclassified as SIP
        // even when `full_disk_access` was probed true (e.g. stale ad-hoc TCC signature).
        assert_eq!(
            classify(
                Path::new("/Users/alice/Desktop/project"),
                eperm,
                true,
                me,
                owned
            ),
            (
                DenialReason::TccProtectedFolder,
                MissingPermission::FilesAndFolders
            )
        );
        assert_eq!(
            classify(
                Path::new("/Users/alice/Library/Containers/com.apple.mobilephone/Data"),
                eperm,
                true,
                me,
                owned
            ),
            (
                DenialReason::TccFullDiskAccess,
                MissingPermission::FullDiskAccess
            )
        );
        // System Data Vault returning EPERM with FDA granted -> SIP / Data Vault
        assert_eq!(
            classify(
                Path::new("/private/var/db/ConfigurationProfiles/Store"),
                eperm,
                true,
                me,
                StatProbe::default()
            ),
            (
                DenialReason::SystemIntegrityOrDataVault,
                MissingPermission::SystemProtected
            )
        );
    }

    #[test]
    fn classifies_posix_eacces_root_other_user_and_owner_denials() {
        let eacces = Some(libc::EACCES);
        let me = 501;

        assert_eq!(
            classify(
                Path::new("/private/var/root"),
                eacces,
                true,
                me,
                StatProbe {
                    uid: Some(0),
                    mode: Some(0o750),
                    ..Default::default()
                }
            ),
            (
                DenialReason::RootOrDaemonOnly,
                MissingPermission::AdministratorRoot
            )
        );
        assert_eq!(
            classify(
                Path::new("/Users/bob/Desktop"),
                eacces,
                true,
                me,
                StatProbe {
                    uid: Some(502),
                    mode: Some(0o700),
                    ..Default::default()
                }
            ),
            (
                DenialReason::OtherUserAccount,
                MissingPermission::OtherUserAccess
            )
        );
        assert_eq!(
            classify(
                Path::new("/Users/alice/Projects/locked"),
                eacces,
                true,
                me,
                StatProbe {
                    uid: Some(me),
                    mode: Some(0o000),
                    ..Default::default()
                }
            ),
            (
                DenialReason::RestrictedPermissions,
                MissingPermission::OwnerReadPermission
            )
        );
    }

    #[test]
    fn ledger_deduplicates_paths_orders_recent_and_tracks_overflow() {
        let mut ledger = DenialLedger::default();
        let err = io::Error::from_raw_os_error(libc::EACCES);
        for i in 0..3 {
            ledger.record(
                PathBuf::from(format!("/private/var/root/dir_{i}")),
                &err,
                DenialSource::Journal,
                true,
            );
        }
        // Repeat dir_0 twice more; unique stays 3, total events becomes 5.
        ledger.record(
            PathBuf::from("/private/var/root/dir_0"),
            &err,
            DenialSource::Repair,
            true,
        );
        ledger.record(
            PathBuf::from("/private/var/root/dir_0"),
            &err,
            DenialSource::Repair,
            true,
        );
        assert_eq!(ledger.unique_count(), 3);
        assert_eq!(ledger.total_events(), 5);
        let (preview, remaining) = ledger.preview(2);
        assert_eq!(preview.len(), 2);
        assert_eq!(remaining, 1);
        assert_eq!(preview[0].path, Path::new("/private/var/root/dir_0"));
        assert_eq!(preview[0].occurrences, 3);
    }
}
