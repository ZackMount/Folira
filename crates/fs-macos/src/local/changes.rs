use std::{
    fs::{File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::fs::OpenOptionsExt,
    },
    path::Path,
    ptr,
    time::Instant,
};

/// Wait for atomic publication of a local socket address without polling a PID.
pub struct DirectoryChanges {
    queue: OwnedFd,
    _directory: File,
}

impl DirectoryChanges {
    /// # Errors
    /// Reports an inaccessible directory or a Darwin event registration failure.
    pub fn watch(path: &Path) -> io::Result<Self> {
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_EVTONLY | libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(path)?;
        // SAFETY: kqueue takes no pointers and returns a new descriptor on success.
        let raw = unsafe { libc::kqueue() };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: raw is a checked, newly owned descriptor and is transferred exactly once.
        let queue = unsafe { OwnedFd::from_raw_fd(raw) };
        let change = libc::kevent {
            ident: directory.as_raw_fd() as usize,
            filter: libc::EVFILT_VNODE,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags: libc::NOTE_WRITE | libc::NOTE_RENAME | libc::NOTE_DELETE | libc::NOTE_REVOKE,
            data: 0,
            udata: ptr::null_mut(),
        };
        // SAFETY: both descriptors stay open, one initialized change is borrowed and no output is requested.
        let rc =
            unsafe { libc::kevent(raw, &raw const change, 1, ptr::null_mut(), 0, ptr::null()) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            queue,
            _directory: directory,
        })
    }

    /// # Errors
    /// Reports a timeout, a replaced directory or an event delivery error.
    pub fn wait(&self, deadline: Instant) -> io::Result<()> {
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let timeout = libc::timespec {
                tv_sec: remaining.as_secs().try_into().map_err(io::Error::other)?,
                tv_nsec: remaining.subsec_nanos().into(),
            };
            let mut event = std::mem::MaybeUninit::<libc::kevent>::uninit();
            // SAFETY: no input changes, one correctly sized output slot and a live timespec.
            let count = unsafe {
                libc::kevent(
                    self.queue.as_raw_fd(),
                    ptr::null(),
                    0,
                    event.as_mut_ptr(),
                    1,
                    &raw const timeout,
                )
            };
            if count < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if count == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            // SAFETY: kevent returned one event, initializing the only output slot.
            let event = unsafe { event.assume_init() };
            if event.flags & libc::EV_ERROR != 0 {
                return Err(io::Error::from_raw_os_error(event.data as i32));
            }
            if event.fflags & (libc::NOTE_RENAME | libc::NOTE_DELETE | libc::NOTE_REVOKE) != 0 {
                return Err(io::Error::other(
                    "The application support folder changed during launch.",
                ));
            }
            return Ok(());
        }
    }
}
