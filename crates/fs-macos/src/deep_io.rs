//! The privileged side only forwards the fixed system trace. Parsing and
//! event ownership stay in the unprivileged process.
mod authorization;
mod bridge;
pub(crate) mod darwin;
mod parse;
pub use bridge::run as run_helper;
use fs_events::{LiveEvent, Origin};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Seek, Write},
    net::Shutdown,
    os::{
        fd::AsRawFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::Path,
    process::Child,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread,
    time::Duration,
};
#[derive(Default)]
pub struct Stats {
    pub running: AtomicBool,
    pub invalid: AtomicU64,
    pub unsupported: AtomicU64,
    pub unresolved: AtomicU64,
    pub excluded: AtomicU64,
    pub inaccessible: AtomicU64,
    pub tracer: AtomicU64,
}
pub struct Session {
    stop: Arc<AtomicBool>,
    pub stats: Arc<Stats>,
    worker: Option<thread::JoinHandle<io::Result<()>>>,
}
impl Session {
    /// # Errors
    /// Reports thread creation failure. Authorization and trace errors arrive via finish.
    pub fn start(
        cache: &Path,
        mut publish: impl FnMut(Vec<LiveEvent>) + Send + 'static,
    ) -> io::Result<Self> {
        let stats = Arc::new(Stats::default());
        let stop = Arc::new(AtomicBool::new(false));
        let (counters, cancel, cache) = (stats.clone(), stop.clone(), cache.to_owned());
        let worker = thread::Builder::new()
            .name("Folira deep I/O".into())
            .spawn(move || supervise(&cache, &cancel, &counters, &mut publish))?;
        Ok(Self {
            stop,
            stats,
            worker: Some(worker),
        })
    }
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
    #[must_use]
    pub fn finished(&self) -> bool {
        self.worker
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }
    /// # Errors
    /// Reports authorization refusal, broken IPC, tracer failure or worker panic.
    pub fn finish(&mut self) -> io::Result<()> {
        self.stop();
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| io::Error::other("deep worker panicked"))??;
        }
        Ok(())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Err(e) = self.finish() {
            eprintln!("Deep I/O: {e}");
        }
    }
}
fn supervise(
    cache: &Path,
    stop: &AtomicBool,
    stats: &Stats,
    publish: &mut impl FnMut(Vec<LiveEvent>),
) -> io::Result<()> {
    fs::create_dir_all(cache)?;
    let dir = tempfile::Builder::new().prefix("io-").tempdir_in(cache)?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let path = dir
        .path()
        .join(format!("deep-io-{}.sock", std::process::id()));
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    let mut errors = tempfile::tempfile()?;
    let mut launcher = authorization::launch(&path, errors.try_clone()?)?;
    let mut connected = false;
    let result = (|| {
        while !stop.load(Relaxed) {
            if darwin::ready([listener.as_raw_fd()], 100)?[0] {
                let (mut socket, _addr) = listener.accept()?;
                let (uid, pid) = darwin::peer(&socket)?;
                if uid != 0 {
                    continue;
                }
                socket.set_read_timeout(Some(Duration::from_secs(5)))?;
                let helper = read_pid(&mut socket)?;
                if helper != pid {
                    return Err(io::Error::other("helper PID mismatch"));
                }
                fs::remove_file(&path)?;
                if stop.load(Relaxed) {
                    return Ok(());
                }
                connected = true;
                socket.write_all(&[1])?;
                let tracer = read_pid(&mut socket)?;
                stats.tracer.store(u64::from(tracer), Relaxed);
                stats.running.store(true, Relaxed);
                return capture(
                    socket,
                    stop,
                    stats,
                    [std::process::id(), helper, tracer, launcher.id()],
                    publish,
                );
            }
            if launcher.try_wait()?.is_some() {
                break;
            }
        }
        Ok(())
    })();
    stats.running.store(false, Relaxed);
    drop(listener);
    let cleanup = dir.close();
    let outcome = reap(&mut launcher, !connected, stop.load(Relaxed), &mut errors);
    cleanup?;
    match (result, outcome) {
        (Err(cause), Err(exit)) => Err(io::Error::new(exit.kind(), format!("{cause} · {exit}"))),
        (result, outcome) => result.and(outcome),
    }
}
fn read_pid(socket: &mut UnixStream) -> io::Result<u32> {
    let mut line = String::new();
    BufReader::with_capacity(1, socket)
        .take(12)
        .read_line(&mut line)?;
    line.strip_suffix('\n')
        .ok_or_else(|| io::Error::other("incomplete helper handshake"))?
        .parse()
        .map_err(io::Error::other)
}
fn reap(
    child: &mut Child,
    pending: bool,
    cancelled: bool,
    stderr: &mut fs::File,
) -> io::Result<()> {
    if pending && child.try_wait()?.is_none() {
        child.kill()?;
    }
    let status = child.wait()?;
    let mut error = String::new();
    stderr.rewind()?;
    stderr.take(8192).read_to_string(&mut error)?;
    if pending && cancelled {
        return Ok(());
    }
    if error.contains("(-128)") {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if !status.success() {
        return Err(io::Error::other(format!(
            "osascript {status} · {}",
            error.trim()
        )));
    }
    if !cancelled {
        return Err(io::Error::other("trace ended unexpectedly"));
    }
    Ok(())
}

#[derive(Default)]
struct Lines {
    bytes: Vec<u8>,
    discard: bool,
}
impl Lines {
    fn feed(&mut self, chunk: &[u8], mut visit: impl FnMut(Option<&str>)) {
        for segment in chunk.split_inclusive(|&b| b == b'\n') {
            if !self.discard {
                if self.bytes.len() + segment.len() > 65536 {
                    self.discard = true;
                } else {
                    self.bytes.extend_from_slice(segment);
                }
            }
            if segment.ends_with(b"\n") {
                let line = if self.discard {
                    None
                } else {
                    std::str::from_utf8(&self.bytes).map(str::trim_end).ok()
                };
                visit(line);
                self.bytes.clear();
                self.discard = false;
            }
        }
    }
}
fn capture(
    mut socket: UnixStream,
    stop: &AtomicBool,
    stats: &Stats,
    exclude: [u32; 4],
    publish: &mut impl FnMut(Vec<LiveEvent>),
) -> io::Result<()> {
    let mut buf = vec![0; 32768];
    let mut lines = Lines::default();
    let mut owners = darwin::Owners::default();
    let mut events = Vec::with_capacity(256);
    let mut last = std::time::Instant::now();
    while !stop.load(Relaxed) {
        if !darwin::ready(
            [socket.as_raw_fd()],
            if events.is_empty() { 100 } else { 12 },
        )?[0]
        {
            if !events.is_empty() {
                publish(std::mem::replace(&mut events, Vec::with_capacity(256)));
                last = std::time::Instant::now();
            }
            continue;
        }
        let n = socket.read(&mut buf)?;
        if n == 0 {
            if !lines.bytes.is_empty() {
                stats.invalid.fetch_add(1, Relaxed);
            }
            break;
        }
        let now = chrono::Local::now();

        let mut failure = None;
        lines.feed(&buf[..n], |line| {
            let parsed = line.map_or(parse::Parsed::Invalid, |s| parse::line(s, now));
            match parsed {
                parse::Parsed::Invalid => {
                    stats.invalid.fetch_add(1, Relaxed);
                }
                parse::Parsed::Unsupported => {
                    stats.unsupported.fetch_add(1, Relaxed);
                }
                parse::Parsed::Event(mut event) => {
                    let Origin::Deep(ref mut process) = event.origin else {
                        unreachable!("trace parser emits deep events")
                    };
                    process.pid = match owners.lookup(process.thread_id) {
                        Ok(pid) => pid,
                        Err(e) => {
                            failure = Some(e);
                            return;
                        }
                    };
                    if process.pid.is_some_and(|pid| exclude.contains(&pid)) {
                        stats.excluded.fetch_add(1, Relaxed);
                        return;
                    }
                    if process.pid.is_none() {
                        stats.unresolved.fetch_add(1, Relaxed);
                    }
                    events.push(event);
                }
            }
        });
        if let Some(e) = failure {
            return Err(e);
        }
        stats.inaccessible.store(owners.inaccessible, Relaxed);
        if events.len() >= 256
            || (!events.is_empty() && last.elapsed() >= Duration::from_millis(12))
        {
            publish(std::mem::replace(&mut events, Vec::with_capacity(256)));
            last = std::time::Instant::now();
        }
    }
    if !events.is_empty() {
        publish(events);
    }
    if stop.load(Relaxed) {
        socket.shutdown(Shutdown::Write)?;
        io::copy(&mut socket, &mut io::sink())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_utf8_bad_and_oversized_frames_recover() {
        let mut lines = Lines::default();
        let mut seen = vec![];
        let mut visit = |s: Option<&str>| seen.push(s.map(str::to_owned));
        let data = "路径\n".as_bytes();
        lines.feed(&data[..1], &mut visit);
        lines.feed(&data[1..], &mut visit);
        lines.feed(&[255, 10], &mut visit);
        lines.feed(&vec![b'x'; 65537], &mut visit);
        lines.feed(b"\nok\n", &mut visit);
        assert_eq!(seen, [Some("路径".into()), None, None, Some("ok".into())]);
    }
    #[test]
    fn own_thread_is_excluded_without_using_process_name() -> io::Result<()> {
        let mut tid = 0;
        // SAFETY: pthread 0 denotes the caller and tid is a writable u64.
        let rc = unsafe { libc::pthread_threadid_np(0, &raw mut tid) };
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let (mut send, recv) = UnixStream::pair()?;
        writeln!(send, "11:00:00.000001 read F=4 B=0x80 0.000001 other.{tid}")?;
        writeln!(
            send,
            "11:00:00.000002 write F=4 B=0x80 0.000002 other.18446744073709551615"
        )?;
        writeln!(send, "malformed")?;
        send.shutdown(Shutdown::Write)?;
        let stats = Stats::default();
        let mut rows = vec![];
        capture(
            recv,
            &AtomicBool::new(false),
            &stats,
            [std::process::id(); 4],
            &mut |batch| rows.extend(batch),
        )?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].process().unwrap().pid, None);
        assert_eq!(stats.excluded.load(Relaxed), 1);
        assert_eq!(stats.invalid.load(Relaxed), 1);
        assert_eq!(stats.unresolved.load(Relaxed), 1);
        Ok(())
    }
    #[test]
    fn disconnected_peer_and_cancelled_launcher_are_reaped() -> io::Result<()> {
        let mut child = std::process::Command::new("/bin/sleep").arg("60").spawn()?;
        let mut errors = tempfile::tempfile()?;
        reap(&mut child, true, true, &mut errors)?;
        assert!(child.try_wait()?.is_some());
        Ok(())
    }
}

#[cfg(test)]
mod authorization_tests {
    use super::*;
    #[test]
    fn system_cancel_code_is_distinct_from_failure() -> io::Result<()> {
        let mut errors = tempfile::tempfile()?;
        writeln!(errors, "User canceled. (-128)")?;
        let mut child = std::process::Command::new("/usr/bin/false").spawn()?;
        child.wait()?;
        assert_eq!(
            reap(&mut child, true, false, &mut errors)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
        Ok(())
    }
    #[test]
    fn unix_socket_reports_the_callers_identity() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("peer.sock");
        let listener = UnixListener::bind(&path)?;
        let client = UnixStream::connect(&path)?;
        let (server, _addr) = listener.accept()?;
        assert_eq!(darwin::peer(&client)?.1, std::process::id());
        assert_eq!(darwin::peer(&server)?.1, std::process::id());
        Ok(())
    }
}
