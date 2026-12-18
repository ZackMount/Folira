//! Native checks for local, unprivileged index consumers.
mod changes;
pub use changes::DirectoryChanges;
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io,
    os::{
        macos::fs::MetadataExt as DarwinMetadata,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
            net::UnixStream,
        },
    },
    path::Path,
};

/// Check both ends of local IPC before a launcher sends its pairing token.
/// # Errors
/// Fails if the kernel cannot identify the peer or the executable does not match.
pub fn verify_peer(socket: &UnixStream) -> io::Result<()> {
    let (uid, pid) = crate::deep_io::darwin::peer(socket)?;
    // SAFETY: geteuid has no parameters or borrowed resources.
    if uid != unsafe { libc::geteuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: proc_pidpath writes at most the supplied length to this live stack buffer.
    let n = unsafe {
        libc::proc_pidpath(
            pid.cast_signed(),
            path.as_mut_ptr().cast(),
            path.len() as u32,
        )
    };
    if n <= 0 {
        return Err(io::Error::last_os_error());
    }
    let peer = fs::metadata(OsStr::from_bytes(&path[..n as usize]))?;
    let this = fs::metadata(std::env::current_exe()?)?;
    if !same_file(&peer, &this) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

/// Open an exact indexed file without following any intermediate or leaf symlink.
/// # Errors
/// Reports replacements, cloud placeholders, special files and open failures.
pub fn open_indexed(path: &Path, device: u64, expected: fs_index::Metadata) -> io::Result<File> {
    let before = fs::symlink_metadata(path)?;
    let valid = |m: &fs::Metadata| {
        m.is_file()
            && m.dev() == device
            && m.ino() == expected.inode
            && m.st_flags() & 0x4000_0000 == 0
            && m.len() == expected.logical
            && m.mtime() == expected.modified
            && crate::apfs::normalize_birthtime(m.st_birthtime()) == expected.created
    };
    if !valid(&before) {
        return Err(io::Error::other(
            "Expected a current, local, indexed regular file",
        ));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    if !valid(&file.metadata()?) {
        return Err(io::Error::other("File changed before opening"));
    }
    Ok(file)
}
