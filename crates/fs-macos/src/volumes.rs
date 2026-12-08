use std::os::unix::fs::MetadataExt;
use std::{
    ffi::{CString, OsStr},
    io,
    mem::MaybeUninit,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeErrorKind {
    UnsupportedFilesystem,
    PermissionDenied,
    Unavailable,
    IoError,
    ExcludedRoot,
    ScanFailed,
}

#[must_use]
pub fn classify_error(err: &io::Error) -> VolumeErrorKind {
    if err.kind() == io::ErrorKind::InvalidInput
        && err.to_string().contains("indexed root is excluded")
    {
        return VolumeErrorKind::ExcludedRoot;
    }
    if let Some(code) = err.raw_os_error() {
        match code {
            libc::EACCES | libc::EPERM => return VolumeErrorKind::PermissionDenied,
            libc::EINVAL | libc::ENOTSUP | libc::EOPNOTSUPP | libc::ENOSYS => {
                return VolumeErrorKind::UnsupportedFilesystem;
            }
            libc::ENOENT | libc::ENXIO | libc::ENODEV | libc::ESTALE | libc::ENOTDIR => {
                return VolumeErrorKind::Unavailable;
            }
            libc::EIO | libc::EBUSY | libc::ETIMEDOUT => return VolumeErrorKind::IoError,
            _ => {}
        }
    }
    match err.kind() {
        io::ErrorKind::PermissionDenied => VolumeErrorKind::PermissionDenied,
        io::ErrorKind::Unsupported | io::ErrorKind::InvalidData => {
            VolumeErrorKind::UnsupportedFilesystem
        }
        io::ErrorKind::NotFound => VolumeErrorKind::Unavailable,
        _ => VolumeErrorKind::ScanFailed,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub path: PathBuf,
    pub total: u64,
    pub available: u64,
    pub device: u64,
    pub fs_type: String,
    pub read_only: bool,
}
fn c_field<const N: usize>(raw: &[i8; N], what: &str) -> io::Result<Vec<u8>> {
    let bytes = raw.map(i8::cast_unsigned);
    let end = bytes
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| io::Error::other(what))?;
    Ok(bytes[..end].to_vec())
}
pub(crate) fn is_visible_volume_mount(path: &Path, fs_type: &str, flags: u32) -> bool {
    if path == Path::new("/") {
        return true;
    }
    if path.parent() != Some(Path::new("/Volumes")) || path.ends_with(".timemachine") {
        return false;
    }
    if matches!(fs_type, "autofs" | "devfs" | "nullfs") {
        return false;
    }
    if path == Path::new("/Volumes/Recovery") {
        return true;
    }
    flags & (libc::MNT_DONTBROWSE as u32) == 0
}
fn mount(path: PathBuf, info: &libc::statfs) -> io::Result<Mount> {
    let bytes = |n: u64| {
        n.checked_mul(u64::from(info.f_bsize))
            .ok_or_else(|| io::Error::other("volume capacity overflow"))
    };
    let fs_type =
        String::from_utf8_lossy(&c_field(&info.f_fstypename, "unterminated fs type")?).into_owned();
    let device = std::fs::metadata(&path)?.dev();
    Ok(Mount {
        path,
        total: bytes(info.f_blocks)?,
        available: bytes(info.f_bavail)?,
        device,
        fs_type,
        read_only: info.f_flags & (libc::MNT_RDONLY as u32) != 0,
    })
}
/// # Errors
/// Returns Darwin capacity and path errors.
pub fn inspect(path: &Path) -> io::Result<Mount> {
    let path = path.canonicalize()?;
    let name = CString::new(path.as_os_str().as_bytes())?;
    let mut info = MaybeUninit::uninit();
    // SAFETY: statfs initializes the entire output on success. The C path lives through the call.
    unsafe {
        if libc::statfs(name.as_ptr(), info.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        mount(path, &info.assume_init())
    }
}
/// Enumerate visible mounted external `/Volumes/*` paths strictly from the kernel mount table
/// (`getfsstat`) without calling `stat(2)` on any volume root, preventing premature macOS
/// Removable Volumes TCC prompts before the user explicitly authorizes a volume.
///
/// # Errors
/// Reports kernel mount table query failures.
pub fn mounted_external_paths_silent() -> io::Result<Vec<PathBuf>> {
    // SAFETY: A null buffer requests the current record count without writing.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if count < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut capacity = count as usize + 1;
    loop {
        let mut rows = Vec::<libc::statfs>::with_capacity(capacity);
        let bytes =
            i32::try_from(capacity * size_of::<libc::statfs>()).map_err(io::Error::other)?;
        // SAFETY: The allocated storage is aligned for statfs and has room for exactly bytes.
        let written = unsafe { libc::getfsstat(rows.as_mut_ptr().cast(), bytes, libc::MNT_NOWAIT) };
        if written < 0 {
            return Err(io::Error::last_os_error());
        }
        if written as usize == capacity {
            capacity *= 2;
            continue;
        }
        let mut out = vec![];
        for row in &rows.spare_capacity_mut()[..written as usize] {
            // SAFETY: Only the initialized prefix reported by getfsstat is visited.
            let info = unsafe { row.assume_init_ref() };
            let path_bytes = c_field(&info.f_mntonname, "unterminated mount path")?;
            let path = PathBuf::from(OsStr::from_bytes(&path_bytes));
            let fs_bytes = c_field(&info.f_fstypename, "unterminated fs type")?;
            let fs_type = String::from_utf8_lossy(&fs_bytes);
            if path != Path::new("/")
                && path != Path::new("/Volumes/Recovery")
                && is_visible_volume_mount(&path, &fs_type, info.f_flags)
            {
                out.push(path);
            }
        }
        out.sort();
        out.dedup();
        return Ok(out);
    }
}

/// # Errors
/// Reports mount enumeration failures, including malformed Darwin mount records.
pub fn mounted() -> io::Result<Vec<Mount>> {
    // SAFETY: A null buffer requests the current record count without writing.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if count < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut capacity = count as usize + 1;
    loop {
        let mut rows = Vec::<libc::statfs>::with_capacity(capacity);
        let bytes =
            i32::try_from(capacity * size_of::<libc::statfs>()).map_err(io::Error::other)?;
        // SAFETY: The allocated storage is aligned for statfs and has room for exactly bytes.
        let written = unsafe { libc::getfsstat(rows.as_mut_ptr().cast(), bytes, libc::MNT_NOWAIT) };
        if written < 0 {
            return Err(io::Error::last_os_error());
        }
        if written as usize == capacity {
            capacity *= 2;
            continue;
        }
        let mut out = vec![];
        for row in &rows.spare_capacity_mut()[..written as usize] {
            // SAFETY: Only the initialized prefix reported by getfsstat is visited.
            let info = unsafe { row.assume_init_ref() };
            let path_bytes = c_field(&info.f_mntonname, "unterminated mount path")?;
            let path = PathBuf::from(OsStr::from_bytes(&path_bytes));
            let fs_bytes = c_field(&info.f_fstypename, "unterminated fs type")?;
            let fs_type = String::from_utf8_lossy(&fs_bytes);
            if path == Path::new("/") {
                out.push(mount(path, info)?);
            } else if is_visible_volume_mount(&path, &fs_type, info.f_flags) {
                match mount(path, info) {
                    Ok(m) => out.push(m),
                    // Skip external volumes racing with unmount or TCC denial so `/` still resolves.
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                        ) => {}
                    Err(e) => return Err(e),
                }
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        return Ok(out);
    }
}

#[cfg(test)]
mod tests {
    use super::{VolumeErrorKind, classify_error, is_visible_volume_mount};
    use std::{io, path::Path};

    #[test]
    fn visibility_filters_dontbrowse_and_pseudo_mounts_while_keeping_recovery() {
        let nobrowse = libc::MNT_DONTBROWSE as u32;
        assert!(is_visible_volume_mount(Path::new("/"), "apfs", 0));
        assert!(is_visible_volume_mount(
            Path::new("/Volumes/External"),
            "apfs",
            0
        ));
        assert!(is_visible_volume_mount(
            Path::new("/Volumes/Recovery"),
            "apfs",
            nobrowse
        ));
        assert!(!is_visible_volume_mount(
            Path::new("/Volumes/HiddenHelper"),
            "apfs",
            nobrowse
        ));
        assert!(!is_visible_volume_mount(
            Path::new("/Volumes/.timemachine"),
            "apfs",
            0
        ));
        assert!(!is_visible_volume_mount(
            Path::new("/Volumes/Auto"),
            "autofs",
            0
        ));
        assert!(!is_visible_volume_mount(
            Path::new("/System/Volumes/Data"),
            "apfs",
            nobrowse
        ));
    }

    #[test]
    fn classify_error_maps_darwin_errnos_to_typed_volume_errors() {
        assert_eq!(
            classify_error(&io::Error::from_raw_os_error(libc::EINVAL)),
            VolumeErrorKind::UnsupportedFilesystem
        );
        assert_eq!(
            classify_error(&io::Error::from_raw_os_error(libc::ENOTSUP)),
            VolumeErrorKind::UnsupportedFilesystem
        );
        assert_eq!(
            classify_error(&io::Error::from_raw_os_error(libc::EACCES)),
            VolumeErrorKind::PermissionDenied
        );
        assert_eq!(
            classify_error(&io::Error::from_raw_os_error(libc::ENOENT)),
            VolumeErrorKind::Unavailable
        );
        assert_eq!(
            classify_error(&io::Error::from_raw_os_error(libc::ENXIO)),
            VolumeErrorKind::Unavailable
        );
        assert_eq!(
            classify_error(&io::Error::from_raw_os_error(libc::EIO)),
            VolumeErrorKind::IoError
        );
        assert_eq!(
            classify_error(&io::Error::new(
                io::ErrorKind::InvalidInput,
                "indexed root is excluded"
            )),
            VolumeErrorKind::ExcludedRoot
        );
        assert_eq!(
            classify_error(&io::Error::other("unexpected")),
            VolumeErrorKind::ScanFailed
        );
    }
}
