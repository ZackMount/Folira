use std::{
    collections::HashMap,
    io,
    os::{
        fd::{AsRawFd, RawFd},
        unix::net::UnixStream,
    },
    time::{Duration, Instant},
};

pub(super) fn peer(socket: &UnixStream) -> io::Result<(u32, u32)> {
    let fd = socket.as_raw_fd();
    let mut uid = 0;
    let mut gid = 0;
    let mut pid = 0i32;
    let mut len = size_of::<i32>() as libc::socklen_t;
    // SAFETY: Both calls borrow an open Unix socket. Darwin writes uid_t,
    // gid_t and a pid_t into the supplied, correctly sized stack slots.
    unsafe {
        if libc::getpeereid(fd, &raw mut uid, &raw mut gid) != 0
            || libc::getsockopt(
                fd,
                libc::SOL_LOCAL,
                libc::LOCAL_PEERPID,
                (&raw mut pid).cast(),
                &raw mut len,
            ) != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    if len as usize != size_of::<i32>() || pid <= 0 {
        return Err(io::Error::other("missing local peer PID"));
    }
    Ok((uid, pid.cast_unsigned()))
}
pub(super) fn root() -> bool {
    // SAFETY: geteuid has no parameters or borrowed resources.
    unsafe { libc::geteuid() == 0 }
}
pub(super) fn ready<const N: usize>(fds: [RawFd; N], timeout: i32) -> io::Result<[bool; N]> {
    let mut poll = fds.map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    loop {
        // SAFETY: poll receives exactly N initialized pollfd slots for the call.
        let n = unsafe { libc::poll(poll.as_mut_ptr(), N as libc::nfds_t, timeout) };
        if n >= 0 {
            return Ok(poll.map(|p| p.revents != 0));
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}
fn pids() -> io::Result<Vec<i32>> {
    let mut ids = vec![0i32; 1024];
    loop {
        let bytes = i32::try_from(size_of_val(ids.as_slice())).map_err(io::Error::other)?;
        // SAFETY: proc_listallpids takes a byte capacity and returns the number of pid_t entries.
        let count = unsafe { libc::proc_listallpids(ids.as_mut_ptr().cast(), bytes) };
        if count <= 0 {
            return Err(io::Error::last_os_error());
        }
        if (count as usize) < ids.len() {
            ids.truncate(count as usize);
            return Ok(ids);
        }
        ids.resize(ids.len() * 2, 0);
    }
}
fn threads(pid: i32, buf: &mut Vec<u64>) -> io::Result<usize> {
    // XNU PROC_PIDLISTTHREADIDS returns unique 64-bit thread IDs. Flavor 6
    // returns thread handles instead, which cannot identify fs_usage rows.
    const THREAD_IDS: i32 = 28;
    loop {
        let bytes = i32::try_from(size_of_val(buf.as_slice())).map_err(io::Error::other)?;
        // SAFETY: The Darwin flavor writes an array of u64 values and returns bytes written.
        let written =
            unsafe { libc::proc_pidinfo(pid, THREAD_IDS, 0, buf.as_mut_ptr().cast(), bytes) };
        if written <= 0 {
            return Err(io::Error::last_os_error());
        }
        if written % 8 != 0 {
            return Err(io::Error::other("invalid thread ID list length"));
        }
        if written < bytes {
            return Ok(written as usize / 8);
        }
        buf.resize(buf.len() * 2, 0);
    }
}
#[derive(Default)]
pub(super) struct Owners {
    map: HashMap<u64, u32>,
    updated: Option<Instant>,
    pub inaccessible: u64,
}
impl Owners {
    pub fn lookup(&mut self, tid: u64) -> io::Result<Option<u32>> {
        // A kernel thread ID stays unique for the boot. Rate-limit refreshes on
        // misses so short-lived or inaccessible threads cannot trigger a scan per row.
        if !self.map.contains_key(&tid)
            && self
                .updated
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(500))
        {
            self.map.clear();
            self.inaccessible = 0;
            let mut buf = vec![0; 128];
            for pid in pids()? {
                match threads(pid, &mut buf) {
                    Ok(n) => self
                        .map
                        .extend(buf[..n].iter().map(|&id| (id, pid.cast_unsigned()))),
                    Err(e) if matches!(e.raw_os_error(), Some(libc::ESRCH | libc::ENOENT)) => (),
                    Err(e) if e.kind() == io::ErrorKind::PermissionDenied => self.inaccessible += 1,
                    Err(e) => return Err(e),
                }
            }
            self.updated = Some(Instant::now());
        }
        Ok(self.map.get(&tid).copied())
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn maps_the_current_darwin_thread() -> std::io::Result<()> {
        let mut tid = 0;
        // SAFETY: A null pthread selects this thread and the output is one u64.
        let rc = unsafe { libc::pthread_threadid_np(0, &raw mut tid) };
        if rc != 0 {
            return Err(std::io::Error::from_raw_os_error(rc));
        }
        assert_eq!(
            super::Owners::default().lookup(tid)?,
            Some(std::process::id())
        );
        Ok(())
    }
}
