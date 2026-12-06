use std::os::unix::fs::MetadataExt;
use std::{
    ffi::{CString, OsStr},
    io,
    mem::MaybeUninit,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub path: PathBuf,
    pub total: u64,
    pub available: u64,
    pub device: u64,
}
fn mount(path: PathBuf, info: &libc::statfs) -> io::Result<Mount> {
    let bytes = |n: u64| {
        n.checked_mul(u64::from(info.f_bsize))
            .ok_or_else(|| io::Error::other("volume capacity overflow"))
    };

    let device = std::fs::metadata(&path)?.dev();
    Ok(Mount {
        path,
        total: bytes(info.f_blocks)?,
        available: bytes(info.f_bavail)?,
        device,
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
            let bytes = info.f_mntonname.map(i8::cast_unsigned);
            let end = bytes
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| io::Error::other("unterminated mount path"))?;
            let path = PathBuf::from(OsStr::from_bytes(&bytes[..end]));
            if path == Path::new("/") {
                out.push(mount(path, info)?);
            } else if path.parent() == Some(Path::new("/Volumes"))
                && !path.ends_with(".timemachine")
            {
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
