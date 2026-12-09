use crate::permissions;
use fs_index::{EntryFlags as F, Metadata, Volume, VolumeId};
use std::{
    ffi::{CString, OsString},
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// Explicit permission scope applied when macOS Full Disk Access is not granted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct AccessScope {
    /// Directories explicitly approved by the user (only approvals at or below a protected
    /// TCC directory unlock that protected subtree).
    pub approved: Vec<PathBuf>,
    /// Opt-in flag permitting traversal of protected media library bundles
    /// (`.photoslibrary`, `.musiclibrary`, `.tvlibrary`) without Full Disk Access.
    pub include_media_libraries: bool,
}

#[derive(Clone)]
pub(crate) struct Policy {
    excluded_paths: Vec<PathBuf>,
    excluded_by_parent: Vec<(PathBuf, Vec<OsString>)>,
    approved_paths: Vec<PathBuf>,
    include_media_libraries: bool,
    system: u64,
    data: u64,
    root: bool,
    full_disk_access: bool,
    aliases: Vec<(PathBuf, PathBuf)>,
    firmlink_parents: Vec<PathBuf>,
}

/// Returns `true` for per-user macOS 14+ App Data / TCC-protected `~/Library/...` subtrees
/// whose traversal without Full Disk Access triggers repeated "data access blocked" alerts.
pub(crate) fn is_tcc_app_data_path(p: &Path) -> bool {
    use std::path::Component;
    let mut comps = p.components();
    if comps.next() != Some(Component::RootDir) {
        return false;
    }
    if comps.next().and_then(|c| c.as_os_str().to_str()) != Some("Users") {
        return false;
    }
    if comps.next().is_none() {
        return false;
    }
    if comps.next().and_then(|c| c.as_os_str().to_str()) != Some("Library") {
        return false;
    }
    let Some(dir) = comps.next().and_then(|c| c.as_os_str().to_str()) else {
        return false;
    };
    if matches!(
        dir,
        "Containers"
            | "Group Containers"
            | "Daemon Containers"
            | "Application Scripts"
            | "Safari"
            | "Mail"
            | "Messages"
            | "Calendars"
            | "Contacts"
            | "HomeKit"
            | "Cookies"
            | "Suggestions"
            | "Biome"
            | "PersonalizationPortrait"
            | "Weather"
            | "IdentityServices"
            | "Accounts"
            | "Reminders"
            | "Trial"
    ) {
        return true;
    }
    if dir == "Application Support"
        && let Some(sub) = comps.next().and_then(|c| c.as_os_str().to_str())
    {
        return matches!(
            sub,
            "com.apple.TCC"
                | "AddressBook"
                | "CallHistoryDB"
                | "CloudDocs"
                | "FaceTime"
                | "FileProvider"
                | "MobileSync"
        );
    }
    false
}

impl Policy {
    pub fn new(root: &Path) -> io::Result<Self> {
        let system = fs::metadata(root)?.dev();
        let boot = root == Path::new("/");
        let data = if boot {
            fs::metadata("/System/Volumes/Data")?.dev()
        } else {
            system
        };
        let mut aliases = Vec::new();
        let mut firmlink_parents = Vec::new();
        if boot {
            firmlink_parents.push(PathBuf::from("/"));
            for line in fs::read_to_string("/usr/share/firmlinks")?
                .lines()
                .filter(|s| !s.is_empty() && !s.starts_with('#'))
            {
                let (visible, real) = line
                    .split_once('\t')
                    .ok_or_else(|| io::Error::other("malformed firmlink"))?;
                let visible_path = PathBuf::from(visible);
                if let Some(parent) = visible_path.parent()
                    && !firmlink_parents.iter().any(|p| p == parent)
                {
                    firmlink_parents.push(parent.to_owned());
                }
                aliases.push((Path::new("/System/Volumes/Data").join(real), visible_path));
            }
            aliases.sort_by_key(|x| std::cmp::Reverse(x.0.as_os_str().len()));
        }
        let full_disk_access = permissions::has_full_disk_access();
        Ok(Self {
            excluded_paths: vec![],
            excluded_by_parent: vec![],
            approved_paths: vec![],
            include_media_libraries: false,
            system,
            data,
            root: boot,
            full_disk_access,
            aliases,
            firmlink_parents,
        })
    }
    #[cfg(test)]
    pub fn with_exclusions(root: &Path, paths: &[PathBuf]) -> io::Result<Self> {
        let scope = if root == Path::new("/") {
            AccessScope::default()
        } else {
            AccessScope {
                approved: vec![root.to_path_buf()],
                include_media_libraries: false,
            }
        };
        Self::with_scope(root, paths, &scope)
    }
    pub fn with_scope(root: &Path, paths: &[PathBuf], scope: &AccessScope) -> io::Result<Self> {
        let mut policy = Self::new(root)?;
        policy.include_media_libraries = scope.include_media_libraries;
        for approved in &scope.approved {
            let normalized = approved.canonicalize().unwrap_or_else(|_| approved.clone());
            let visible = policy.visible(&normalized);
            if !policy.approved_paths.contains(&visible) {
                policy.approved_paths.push(visible);
            }
        }
        for path in paths {
            if !path.is_absolute()
                || path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "excluded paths must be absolute and contain no ..",
                ));
            }
            let is_symlink =
                std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
            let normalized = if is_symlink {
                path.parent()
                    .and_then(|parent| parent.canonicalize().ok())
                    .zip(path.file_name())
                    .map_or_else(|| path.clone(), |(parent, name)| parent.join(name))
            } else {
                match path.canonicalize() {
                    Ok(p) => p,
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::NotFound
                                | io::ErrorKind::PermissionDenied
                                | io::ErrorKind::NotADirectory
                        ) =>
                    {
                        path.clone()
                    }
                    Err(e) => return Err(e),
                }
            };
            let path = policy.visible(&normalized);
            if root == path {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "indexed root is excluded",
                ));
            }
            if root.starts_with(&path) {
                // `/Volumes` is the boot-volume mount container; excluding it skips `/Volumes`
                // on `/` without rejecting external volumes explicitly enabled by the user.
                if path == Path::new("/Volumes") {
                    continue;
                }
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "indexed root is excluded",
                ));
            }
            if path.starts_with(root) && !policy.excluded_paths.contains(&path) {
                if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                    if let Some((_, names)) = policy
                        .excluded_by_parent
                        .iter_mut()
                        .find(|(dir, _)| dir == parent)
                    {
                        names.push(name.to_os_string());
                    } else {
                        policy
                            .excluded_by_parent
                            .push((parent.to_path_buf(), vec![name.to_os_string()]));
                    }
                }
                policy.excluded_paths.push(path);
            }
        }
        Ok(policy)
    }
    #[must_use]
    pub fn excluded_paths(&self) -> &[PathBuf] {
        &self.excluded_paths
    }
    pub fn excluded_children_of(&self, parent: &Path) -> &[OsString] {
        if self.excluded_by_parent.is_empty() {
            return &[];
        }
        self.excluded_by_parent
            .iter()
            .find(|(dir, _)| dir == parent)
            .map_or(&[], |(_, names)| names.as_slice())
    }
    pub fn is_boot(&self) -> bool {
        self.root
    }
    pub fn full_disk_access(&self) -> bool {
        self.full_disk_access
    }
    pub fn firmlinks(&self) -> impl Iterator<Item = &Path> {
        self.aliases.iter().map(|(_, alias)| alias.as_path())
    }
    pub fn may_have_firmlink_children(&self, parent: &Path) -> bool {
        self.root && self.firmlink_parents.iter().any(|p| p == parent)
    }
    /// `getattrlistbulk(2)` reports the read-only System-volume firmlink stub inode
    /// for APFS firmlinks and synthetic root directories, whereas `lstat(2)` resolves
    /// to the Data-volume target directory inode. Normalizing these ~20 directories
    /// via `symlink_metadata` keeps scan, journal probe, and repair identities identical.
    pub fn needs_lstat(&self, parent: &Path, child: &Path) -> bool {
        self.root
            && (parent == Path::new("/") || self.aliases.iter().any(|(_, alias)| alias == child))
    }
    pub fn visible(&self, path: &Path) -> PathBuf {
        for (real, alias) in &self.aliases {
            if let Ok(tail) = path.strip_prefix(real) {
                return alias.join(tail);
            }
        }
        path.to_owned()
    }
    pub fn accepts(&self, dev: u64) -> bool {
        dev == self.system || dev == self.data
    }
    fn is_approved_protected(&self, p: &Path) -> bool {
        self.approved_paths.iter().any(|approved| {
            // Approving `~` or `/` must never implicitly unlock macOS TCC-protected subfolders;
            // only an explicit approval at or inside the protected subtree unlocks it.
            p.starts_with(approved)
                && (permissions::is_protected_user_path(approved)
                    || permissions::is_removable_volume_path(approved)
                    || is_tcc_app_data_path(approved))
        })
    }
    fn is_approved_media_bundle(&self, p: &Path) -> bool {
        self.approved_paths.iter().any(|approved| {
            p.starts_with(approved) && permissions::is_media_library_bundle(approved)
        })
    }
    pub fn excluded(&self, p: &Path) -> bool {
        if self.excluded_paths.iter().any(|path| p.starts_with(path)) {
            return true;
        }
        if self.root {
            let system_excluded = [
                "/dev",
                "/Volumes/.timemachine",
                "/System/Volumes/Data",
                "/System/Volumes/VM",
                "/System/Volumes/Preboot",
                "/System/Volumes/Update",
                "/System/Volumes/Recovery",
                "/System/Volumes/FieldService",
                "/System/Volumes/Hardware",
                "/System/Volumes/xarts",
                "/System/Volumes/iSCPreboot",
            ]
            .iter()
            .any(|x| p.starts_with(x));
            if system_excluded {
                return true;
            }
        }
        if !self.full_disk_access {
            if permissions::is_media_library_bundle(p)
                && !self.include_media_libraries
                && !self.is_approved_media_bundle(p)
            {
                return true;
            }
            if (is_tcc_app_data_path(p)
                || permissions::is_protected_user_path(p)
                || permissions::is_removable_volume_path(p))
                && !self.is_approved_protected(p)
            {
                return true;
            }
        }
        false
    }
    pub fn device(&self, dev: u64) -> F {
        if dev == self.system {
            F::empty()
        } else {
            F::DATA_DEVICE
        }
    }
}
pub(crate) fn flags(raw: u32, dir: bool, link: bool, multi: bool) -> F {
    let mut f = F::empty();
    f.set(F::IS_DIR, dir);
    f.set(F::IS_SYMLINK, link);
    f.set(F::MULTILINK, multi);
    f.set(F::IS_HIDDEN, raw & libc::UF_HIDDEN != 0);
    f.set(F::IS_DATALESS, raw & 0x4000_0000 != 0);
    f
}
/// Map Darwin's missing/unsupported birthtime sentinels (`<= 0`, e.g. `0` = 1970-01-01,
/// `-1`, or HFS+ 1904 epoch) to [`fs_index::CREATED_UNKNOWN`] so unknown creation times
/// are never disguised as valid 1970 timestamps.
#[inline]
#[must_use]
pub const fn normalize_birthtime(raw: i64) -> i64 {
    if raw <= 0 {
        fs_index::CREATED_UNKNOWN
    } else {
        raw
    }
}

pub(crate) fn metadata(m: &fs::Metadata, policy: &Policy) -> Metadata {
    use std::os::macos::fs::MetadataExt as Mac;
    Metadata {
        inode: m.ino(),
        logical: m.len(),
        allocated: m.blocks() * 512,
        modified: m.mtime(),
        created: normalize_birthtime(m.st_birthtime()),
        flags: flags(
            m.st_flags(),
            m.is_dir(),
            m.is_symlink(),
            m.is_file() && m.nlink() > 1,
        ) | policy.device(m.dev()),
    }
}
fn format_uuid(bytes: [u8; 16]) -> io::Result<String> {
    use std::fmt::Write;
    let mut uuid = String::with_capacity(36);
    for (i, b) in bytes.iter().enumerate() {
        if [4, 6, 8, 10].contains(&i) {
            uuid.push('-');
        }
        write!(uuid, "{b:02x}").map_err(io::Error::other)?;
    }
    Ok(uuid)
}

fn fallback_volume_uuid(path: &CString, mount: &Path) -> io::Result<String> {
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `path` is NUL-terminated and `statfs` initializes `info` on success.
    if unsafe { libc::statfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `statfs` succeeded and initialized the entire struct.
    let info = unsafe { info.assume_init() };
    let mut hash: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    let mix = |h: &mut u128, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u128::from(b);
            *h = h.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
        }
    };
    let fs_raw = info.f_fstypename.map(i8::cast_unsigned);
    let fs_end = fs_raw.iter().position(|&b| b == 0).unwrap_or(fs_raw.len());
    mix(&mut hash, &fs_raw[..fs_end]);
    mix(&mut hash, &fs::metadata(mount)?.dev().to_le_bytes());
    mix(&mut hash, &info.f_blocks.to_le_bytes());
    mix(&mut hash, &info.f_bsize.to_le_bytes());
    mix(&mut hash, mount.as_os_str().as_encoded_bytes());
    format_uuid(hash.to_be_bytes())
}

/// # Errors
/// Propagates canonicalization and Darwin volume lookup errors.
pub fn volume(id: VolumeId, root: &Path) -> io::Result<Volume> {
    let mount = root.canonicalize()?;
    let path = CString::new(mount.as_os_str().as_encoded_bytes())?;
    let mut attrs = libc::attrlist {
        bitmapcount: 5,
        reserved: 0,
        commonattr: 0,
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut bytes = [0u8; 20];
    // SAFETY: The terminated path and Darwin attrlist live through the call. The
    // output holds the length word and the requested 16-byte UUID.
    let res = unsafe {
        libc::getattrlist(
            path.as_ptr(),
            std::ptr::from_mut(&mut attrs).cast(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            0,
        )
    };
    let uuid = if res == 0 && bytes[..4] == 20u32.to_ne_bytes() {
        let mut raw = [0u8; 16];
        raw.copy_from_slice(&bytes[4..20]);
        format_uuid(raw)?
    } else if res < 0 {
        let err = io::Error::last_os_error();
        // Filesystems without a Darwin volume UUID (e.g. UDF, ISO-9660, FAT/exFAT, SMB)
        // return EINVAL or ENOTSUP for ATTR_VOL_UUID. Derive a stable mount identity instead.
        if matches!(err.raw_os_error(), Some(libc::EINVAL | libc::ENOTSUP)) {
            fallback_volume_uuid(&path, &mount)?
        } else {
            return Err(err);
        }
    } else {
        fallback_volume_uuid(&path, &mount)?
    };
    let name = mount
        .file_name()
        .map_or_else(|| "/".into(), |x| x.to_string_lossy().into_owned());
    Ok(Volume {
        id,
        mount,
        uuid,
        name,
    })
}

#[cfg(test)]
mod tests {
    use super::{F, Path, Policy, flags, is_tcc_app_data_path};
    #[test]
    fn boot_policy_uses_both_devices_and_visible_aliases() -> std::io::Result<()> {
        let policy = Policy::new(Path::new("/"))?;
        assert!(policy.accepts(policy.system) && policy.accepts(policy.data));
        assert!(policy.excluded(Path::new("/System/Volumes/Data/Users")));
        assert_eq!(
            policy.visible(Path::new("/System/Volumes/Data/Users/test")),
            Path::new("/Users/test")
        );
        assert!(!policy.excluded(Path::new("/Users/test")));
        assert!(policy.needs_lstat(Path::new("/"), Path::new("/Users")));
        assert!(policy.needs_lstat(
            Path::new("/System/Library"),
            Path::new("/System/Library/AssetsV2")
        ));
        assert!(!policy.needs_lstat(Path::new("/Users/test"), Path::new("/Users/test/Desktop")));
        assert!(flags(0x4000_0000, false, false, false).contains(F::IS_DATALESS));
        Ok(())
    }

    #[test]
    fn tcc_app_data_filter_protects_app_containers_without_blocking_normal_folders() {
        assert!(is_tcc_app_data_path(Path::new(
            "/Users/alice/Library/Containers/com.apple.Safari/Data"
        )));
        assert!(is_tcc_app_data_path(Path::new(
            "/Users/alice/Library/Group Containers/group.com.apple.notes"
        )));
        assert!(is_tcc_app_data_path(Path::new(
            "/Users/alice/Library/Safari"
        )));
        assert!(is_tcc_app_data_path(Path::new(
            "/Users/alice/Library/Application Support/MobileSync/Backup"
        )));
        assert!(!is_tcc_app_data_path(Path::new("/Users/alice/Desktop")));
        assert!(!is_tcc_app_data_path(Path::new(
            "/Users/alice/Library/Caches/Folira"
        )));
        assert!(!is_tcc_app_data_path(Path::new(
            "/Users/alice/Library/Application Support/Folira"
        )));
        assert!(!is_tcc_app_data_path(Path::new("/Applications/Safari.app")));
    }

    #[test]
    fn exclusions_tolerate_unreadable_and_non_directory_paths() -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let locked = root.join("locked");
        std::fs::create_dir(&locked)?;
        let secret = locked.join("nested");
        std::fs::create_dir(&secret)?;
        let file = root.join("plain.txt");
        std::fs::write(&file, b"ok")?;
        let impossible = file.join("child");

        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))?;
        let policy = Policy::with_exclusions(&root, &[secret.clone(), impossible.clone()]);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700))?;

        let policy = policy?;
        assert!(policy.excluded(&secret));
        assert!(policy.excluded(&impossible));
        assert!(!policy.excluded(&file));
        assert_eq!(
            policy.excluded_children_of(&locked),
            vec![std::ffi::OsString::from("nested")]
        );
        assert_eq!(
            policy.excluded_children_of(&root),
            Vec::<std::ffi::OsString>::new()
        );
        Ok(())
    }

    #[test]
    fn tcc_firewall_blocks_unapproved_user_and_media_paths_without_fda() -> std::io::Result<()> {
        let mut policy = Policy::with_scope(
            Path::new("/"),
            &[],
            &super::AccessScope {
                approved: vec![
                    Path::new("/Users/alice").into(),
                    Path::new("/Users/alice/Documents").into(),
                    Path::new("/Users/alice/Pictures").into(),
                ],
                include_media_libraries: false,
            },
        )?;
        policy.full_disk_access = false;
        // Approving `~` must not implicitly unlock unapproved protected subfolders.
        assert!(policy.excluded(Path::new("/Users/alice/Music")));
        assert!(policy.excluded(Path::new("/Users/alice/Movies")));
        assert!(policy.excluded(Path::new("/Users/alice/Desktop")));
        assert!(policy.excluded(Path::new("/Users/alice/Downloads")));
        assert!(policy.excluded(Path::new("/Users/alice/Library/Mobile Documents")));
        assert!(policy.excluded(Path::new("/Volumes/MyUSB")));
        // Explicitly approved protected folders are allowed.
        assert!(!policy.excluded(Path::new("/Users/alice/Documents")));
        assert!(!policy.excluded(Path::new("/Users/alice/Documents/notes.md")));
        assert!(!policy.excluded(Path::new("/Users/alice/Pictures/trip.jpg")));
        // Media library bundles remain skipped unless opted in or FDA is granted.
        assert!(policy.excluded(Path::new(
            "/Users/alice/Pictures/Photos Library.photoslibrary"
        )));
        policy.include_media_libraries = true;
        assert!(!policy.excluded(Path::new(
            "/Users/alice/Pictures/Photos Library.photoslibrary"
        )));
        // Full Disk Access unlocks everything cleanly.
        policy.include_media_libraries = false;
        policy.full_disk_access = true;
        assert!(!policy.excluded(Path::new("/Users/alice/Music")));
        assert!(!policy.excluded(Path::new(
            "/Users/alice/Pictures/Photos Library.photoslibrary"
        )));
        Ok(())
    }

    #[test]
    fn boot_volumes_exclusion_matches_root_child() -> std::io::Result<()> {
        let policy = Policy::with_exclusions(Path::new("/"), &[Path::new("/Volumes").into()])?;
        assert!(policy.excluded(Path::new("/Volumes")));
        assert_eq!(
            policy.excluded_children_of(Path::new("/")),
            vec![std::ffi::OsString::from("Volumes")]
        );
        Ok(())
    }
}
