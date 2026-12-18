use super::desktop::{self, Settings, TOKEN};
use anyhow::{Context, Result, ensure};
use fs_macos::local::DirectoryChanges;
use serde::Deserialize;
use std::{
    fs::{self, File, TryLockError},
    io,
    os::unix::{fs::OpenOptionsExt, net::UnixStream},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const STARTUP: Duration = Duration::from_secs(15);

fn claim(path: &Path) -> io::Result<Option<File>> {
    let file = File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Hold this from before mount discovery until the desktop has finished saving its index.
pub(crate) fn claim_desktop(home: &Path) -> io::Result<Option<File>> {
    let path = desktop::address(home).with_extension("desktop.lock");
    fs::create_dir_all(path.parent().expect("application support"))?;
    claim(&path)
}

#[derive(Deserialize)]
struct Preferences {
    #[serde(default)]
    mcp: Settings,
}

fn allowed(folder: &Path, key: &[u8; 32]) -> Result<()> {
    let file = File::open(folder.join("preferences.json"))
        .context("Set up MCP in Folira Settings first.")?;
    let settings = serde_json::from_reader::<_, Preferences>(file)?.mcp;
    ensure!(settings.enabled, "MCP is disabled in Folira Settings.");
    ensure!(
        desktop::identify(&settings.connections, key)?.is_some(),
        "MCP connection revoked or unknown. Copy a new configuration."
    );
    Ok(())
}

fn endpoint(address: &Path) -> io::Result<Option<UnixStream>> {
    match fs::read_to_string(address).and_then(UnixStream::connect) {
        Ok(stream) => Ok(Some(stream)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

pub(super) fn connect(home: &Path, key: &[u8; 32]) -> Result<UnixStream> {
    connect_with(home, key, || start_background(home))
}

pub(super) fn connect_with(
    home: &Path,
    key: &[u8; 32],
    start: impl FnOnce() -> Result<()>,
) -> Result<UnixStream> {
    let address = desktop::address(home);
    if let Some(socket) = endpoint(&address)? {
        return desktop::authenticate(socket, key);
    }
    let folder = address.parent().expect("application support");
    allowed(folder, key)?;
    // Subscribe before the second check so an atomic rename between them cannot be lost.
    let changes = DirectoryChanges::watch(folder)?;
    let leader = claim(&address.with_extension("launch.lock"))?;
    if let Some(socket) = endpoint(&address)? {
        return desktop::authenticate(socket, key);
    }
    let deadline = Instant::now() + STARTUP;
    if leader.is_some() && claim_desktop(home)?.is_some() {
        start()?;
    }
    loop {
        if let Some(socket) = endpoint(&address)? {
            return desktop::authenticate(socket, key);
        }
        changes.wait(deadline).context("Folira did not publish its local MCP endpoint. Check the running version and MCP settings.")?;
    }
}

fn start_background(home: &Path) -> Result<()> {
    let exe = std::env::current_exe()?;
    if let Some(bundle) = exe.ancestors().nth(3)
        && bundle.extension().is_some_and(|ext| ext == "app")
        && exe.ends_with("Contents/MacOS/folira")
    {
        // LaunchServices gives the app its own lifetime and macOS permission identity.
        let mut open = Command::new("/usr/bin/open");
        open.args(["-g", "-j"]);
        if std::env::var_os("FOLIRA_DATA_HOME").is_some() {
            let mut profile = std::ffi::OsString::from("FOLIRA_DATA_HOME=");
            profile.push(home);
            open.args(["-n", "--env"]).arg(profile);
        }
        let status = open
            .arg("-a")
            .arg(bundle)
            .args(["--args", "--background"])
            .env_remove(TOKEN)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()?;
        ensure!(
            status.success(),
            "Could not start Folira in the background ({status})."
        );
    } else {
        let mut child = Command::new(exe)
            .arg("--background")
            .env_remove(TOKEN)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        std::thread::Builder::new()
            .name("Folira desktop exit".into())
            .spawn(move || match child.wait() {
                Ok(status) if !status.success() => eprintln!("Folira desktop exited with {status}"),
                Err(error) => eprintln!("Folira desktop exit: {error}"),
                Ok(_) => (),
            })?;
    }
    Ok(())
}
