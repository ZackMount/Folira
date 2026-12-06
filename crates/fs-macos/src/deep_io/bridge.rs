use super::darwin::{peer, ready, root};
use std::{
    fs,
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
        },
    },
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

/// Privileged entry. No paths, commands or arguments are accepted over IPC.
/// # Errors
/// Rejects incorrect ownership, mode, peer identity, launch or relay failure.
pub fn run(path: &Path, desktop: u32) -> io::Result<()> {
    if !root() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_socket() || meta.mode() & 0o777 != 0o600 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut socket = UnixStream::connect(path)?;
    if peer(&socket)? != (meta.uid(), desktop) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    let helper = std::process::id();
    writeln!(socket, "{helper}")?;
    let mut start = [0];
    socket.read_exact(&mut start)?;
    if start != [1] {
        return Err(io::Error::other("invalid start acknowledgement"));
    }
    // Kernel-side exclusion also covers desktop threads that exit before PID resolution.
    let child = Command::new("/usr/bin/fs_usage")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .args([
            "-w",
            "-f",
            "filesys",
            "-e",
            &desktop.to_string(),
            &helper.to_string(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    relay(socket, child)
}
fn relay(mut socket: UnixStream, mut child: Child) -> io::Result<()> {
    // Keep the child's stdout read end open until after reaping so an orderly
    // client disconnect cannot trigger a spurious SIGPIPE before try_wait/kill.
    let mut output = child.stdout.take().expect("piped stdout");
    let result = forward(&mut socket, &mut output, child.id());
    // The relay owns the only child handle. Always reap, including handshake,
    // read, timeout and disconnect errors. Never signal a PID supplied by IPC.
    if let Some(status) = child.try_wait()? {
        if !status.success() {
            return Err(io::Error::other(format!("fs_usage exited {status}")));
        }
    } else {
        child.kill()?;
        child.wait()?;
    }
    drop(output);
    result
}
fn forward(
    socket: &mut UnixStream,
    output: &mut std::process::ChildStdout,
    pid: u32,
) -> io::Result<()> {
    writeln!(socket, "{pid}")?;
    let mut buf = vec![0u8; 32 * 1024];
    loop {
        // Monitor the control direction even when fs_usage emits no output.
        let [closed, data] = ready([socket.as_raw_fd(), output.as_raw_fd()], -1)?;
        if closed {
            break;
        }
        if data {
            let n = output.read(&mut buf)?;
            if n == 0 {
                return Err(io::Error::other("fs_usage closed its output"));
            }
            if let Err(e) = socket.write_all(&buf[..n]) {
                if matches!(
                    e.kind(),
                    io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
                ) {
                    break;
                }
                return Err(e);
            }
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    #[test]
    fn idle_disconnect_reaps_only_owned_child() -> io::Result<()> {
        let (client, server) = UnixStream::pair()?;
        let child = Command::new("/bin/sleep")
            .arg("60")
            .stdout(Stdio::piped())
            .spawn()?;
        let id = child.id();
        let worker = std::thread::spawn(move || relay(server, child));
        let mut reader = io::BufReader::new(client);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        assert_eq!(line.trim(), id.to_string());
        drop(reader);
        worker.join().expect("relay")?;
        assert!(
            !Command::new("/bin/ps")
                .args(["-p", &id.to_string()])
                .stdout(Stdio::null())
                .status()?
                .success()
        );
        Ok(())
    }
    #[test]
    fn abnormal_exit_is_visible() -> io::Result<()> {
        let (_client, server) = UnixStream::pair()?;
        let child = Command::new("/usr/bin/false")
            .stdout(Stdio::piped())
            .spawn()?;
        assert!(relay(server, child).is_err());
        Ok(())
    }
}

#[cfg(test)]
mod disconnect {
    use super::*;
    #[test]
    fn disconnect_while_writing_stops_and_reaps() -> io::Result<()> {
        let (client, server) = UnixStream::pair()?;
        server.set_write_timeout(Some(Duration::from_secs(2)))?;
        let child = Command::new("/usr/bin/yes")
            .stdout(Stdio::piped())
            .spawn()?;
        let pid = child.id();
        let job = std::thread::spawn(move || relay(server, child));
        let mut input = client;
        let mut bytes = [0; 1024];
        input.read_exact(&mut bytes)?;
        drop(input);
        job.join().expect("relay")?;
        assert!(
            !Command::new("/bin/ps")
                .args(["-p", &pid.to_string()])
                .stdout(Stdio::null())
                .status()?
                .success()
        );
        Ok(())
    }
}
