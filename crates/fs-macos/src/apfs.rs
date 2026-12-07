use fs_index::{EntryFlags as F, Metadata, Volume, VolumeId};
use std::{
    ffi::{CString, OsString},
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
#[derive(Clone)]
pub(crate) struct Policy {
    excluded_paths: Vec<PathBuf>,
    excluded_by_parent: Vec<(PathBuf, Vec<OsString>)>,
    system: u64,
    data: u64,
    root: bool,
    full_disk_access: bool,
    aliases: Vec<(PathBuf, PathBuf)>,
    firmlink_parents: Vec<PathBuf>,
}

/// Returns `true` for per-user macOS 14+ App Data / TCC-protected `~/Library/...` subtrees
/// whose traversal without Full Disk Access triggers repeated "data access blocked" alerts.
fn is_tcc_app_data_path(p: &Path) -> bool {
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
        let full_disk_access = !boot || crate::permissions::has_full_disk_access();
        Ok(Self {
            excluded_paths: vec![],
            excluded_by_parent: vec![],
            system,
            data,
            root: boot,
            full_disk_access,
            aliases,
            firmlink_parents,
        })
    }
    pub fn with_exclusions(root: &Path, paths: &[PathBuf]) -> io::Result<Self> {
        let mut policy = Self::new(root)?;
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
            let normalized = match path.canonicalize() {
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
    pub fn excluded(&self, p: &Path) -> bool {
        if self.excluded_paths.iter().any(|path| p.starts_with(path)) {
            return true;
        }
        if !self.root {
            return false;
        }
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
        system_excluded || (!self.full_disk_access && is_tcc_app_data_path(p))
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
pub(crate) fn metadata(m: &fs::Metadata, policy: &Policy) -> Metadata {
    use std::os::macos::fs::MetadataExt as Mac;
    Metadata {
        inode: m.ino(),
        logical: m.len(),
        allocated: m.blocks() * 512,
        modified: m.mtime(),
        created: m.st_birthtime(),
        flags: flags(
            m.st_flags(),
            m.is_dir(),
            m.is_symlink(),
            m.is_file() && m.nlink() > 1,
        ) | policy.device(m.dev()),
    }
}
/// # Errors
/// Propagates canonicalization and Darwin volume UUID lookup errors.
pub fn volume(id: VolumeId, root: &Path) -> io::Result<Volume> {
    use std::fmt::Write;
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
    if unsafe {
        libc::getattrlist(
            path.as_ptr(),
            std::ptr::from_mut(&mut attrs).cast(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            0,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    if bytes[..4] != 20u32.to_ne_bytes() {
        return Err(io::Error::other("missing volume UUID"));
    }
    let mut uuid = String::new();
    for (i, b) in bytes[4..].iter().enumerate() {
        if [4, 6, 8, 10].contains(&i) {
            uuid.push('-');
        }
        write!(uuid, "{b:02x}").map_err(io::Error::other)?;
    }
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
