use super::{DOWNLOAD_PREFIX, InstallStage, ReleaseAsset, parse_sha256sums};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

const EXPECTED_BUNDLE_ID: &str = "com.folira.desktop";
const APP_NAME: &str = "Folira.app";

const SWAP_SCRIPT: &str = r#"
pid="$1"
staged="$2"
target="$3"
workdir="$4"
backup="${target}.folira-backup-${pid}"

i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 150 ]; do
  sleep 0.1
  i=$((i + 1))
done

rm -rf "$backup"
if mv "$target" "$backup"; then
  if mv "$staged" "$target"; then
    rm -rf "$backup" "$workdir"
    /usr/bin/open -n "$target"
    exit 0
  else
    mv "$backup" "$target"
  fi
fi
rm -rf "$staged" "$workdir"
exit 1
"#;

#[derive(Debug)]
pub enum InstallError {
    Cancelled,
    Failed(String),
}

fn resolve_bundle_from_exe(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name().and_then(|n| n.to_str()) != Some("MacOS") {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name().and_then(|n| n.to_str()) != Some("Contents") {
        return None;
    }
    let bundle = contents_dir.parent()?;
    (bundle.extension().and_then(|e| e.to_str()) == Some("app")).then(|| bundle.to_path_buf())
}

/// Returns the running `.app` bundle path if it resides in a writable directory (e.g. `/Applications`).
///
/// # Errors
/// Returns an error if the process is not running from an `.app` bundle or its parent directory
/// is read-only / non-writable (such as a mounted `.dmg` volume).
pub fn current_writable_bundle() -> Result<PathBuf, String> {
    let exe = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| e.to_string())?;
    let bundle = resolve_bundle_from_exe(&exe)
        .ok_or_else(|| "Not running inside a packaged .app bundle".to_owned())?;
    let parent = bundle
        .parent()
        .ok_or_else(|| "App bundle has no parent directory".to_owned())?;
    tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    Ok(bundle)
}

struct MountGuard(PathBuf);

impl Drop for MountGuard {
    fn drop(&mut self) {
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", "-quiet"])
            .arg(&self.0)
            .status();
    }
}

struct StagingGuard {
    path: PathBuf,
    armed: bool,
}

impl StagingGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn check_cancelled(cancel: &AtomicBool) -> Result<(), InstallError> {
    if cancel.load(Ordering::Acquire) {
        Err(InstallError::Cancelled)
    } else {
        Ok(())
    }
}

fn fetch_text(url: &str) -> Result<String, InstallError> {
    if !url.starts_with(DOWNLOAD_PREFIX) {
        return Err(InstallError::Failed("Untrusted download URL".into()));
    }
    let out = Command::new("/usr/bin/curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--max-time",
            "20",
            url,
        ])
        .output()
        .map_err(|e| InstallError::Failed(e.to_string()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(InstallError::Failed(if err.is_empty() {
            format!("curl exit {}", out.status)
        } else {
            err
        }));
    }
    String::from_utf8(out.stdout).map_err(|e| InstallError::Failed(e.to_string()))
}

fn download_file_with_progress(
    url: &str,
    dest: &Path,
    expected_total: u64,
    cancel: &AtomicBool,
    progress: &mut impl FnMut(InstallStage, u64, u64),
) -> Result<(), InstallError> {
    if !url.starts_with(DOWNLOAD_PREFIX) {
        return Err(InstallError::Failed("Untrusted download URL".into()));
    }
    let mut child = Command::new("/usr/bin/curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "15",
            "--max-time",
            "300",
            "--output",
        ])
        .arg(dest)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| InstallError::Failed(e.to_string()))?;

    loop {
        if cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(InstallError::Cancelled);
        }
        let downloaded = fs::metadata(dest).map_or(0, |m| m.len());
        progress(InstallStage::Downloading, downloaded, expected_total);
        match child
            .try_wait()
            .map_err(|e| InstallError::Failed(e.to_string()))?
        {
            Some(status) => {
                if !status.success() {
                    let mut stderr_buf = String::new();
                    if let Some(mut err) = child.stderr.take() {
                        let _ = std::io::Read::read_to_string(&mut err, &mut stderr_buf);
                    }
                    let msg = stderr_buf.trim();
                    return Err(InstallError::Failed(if msg.is_empty() {
                        format!("Download failed ({status})")
                    } else {
                        msg.to_owned()
                    }));
                }
                let final_bytes = fs::metadata(dest).map_or(expected_total, |m| m.len());
                progress(
                    InstallStage::Downloading,
                    final_bytes,
                    expected_total.max(final_bytes),
                );
                return Ok(());
            }
            None => thread::sleep(Duration::from_millis(80)),
        }
    }
}

fn sha256_file(path: &Path) -> Result<String, InstallError> {
    let out = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .arg(path)
        .output()
        .map_err(|e| InstallError::Failed(e.to_string()))?;
    if !out.status.success() {
        return Err(InstallError::Failed("SHA-256 calculation failed".into()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let hash = text
        .split_whitespace()
        .next()
        .ok_or_else(|| InstallError::Failed("Malformed shasum output".into()))?;
    Ok(hash.to_ascii_lowercase())
}

fn verify_bundle(app_path: &Path) -> Result<(), InstallError> {
    let plist = app_path.join("Contents/Info.plist");
    if !plist.is_file() {
        return Err(InstallError::Failed(
            "Downloaded app missing Info.plist".into(),
        ));
    }
    let id_out = Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", "Print :CFBundleIdentifier"])
        .arg(&plist)
        .output()
        .map_err(|e| InstallError::Failed(e.to_string()))?;
    if !id_out.status.success() {
        return Err(InstallError::Failed("Failed to read app Info.plist".into()));
    }
    let bundle_id = String::from_utf8_lossy(&id_out.stdout).trim().to_owned();
    if bundle_id != EXPECTED_BUNDLE_ID {
        return Err(InstallError::Failed(format!(
            "Unexpected bundle identifier: {bundle_id}"
        )));
    }
    let sign = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(app_path)
        .output()
        .map_err(|e| InstallError::Failed(e.to_string()))?;
    if !sign.status.success() {
        return Err(InstallError::Failed(
            "App signature verification failed".into(),
        ));
    }
    Ok(())
}

pub fn download_verify_and_stage(
    dmg: &ReleaseAsset,
    checksums_url: &str,
    target_app: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(InstallStage, u64, u64),
) -> Result<(), InstallError> {
    let parent = target_app
        .parent()
        .ok_or_else(|| InstallError::Failed("Invalid target app path".into()))?;
    let pid = std::process::id();
    let work_dir = std::env::temp_dir().join(format!("folira-update-{pid}"));
    let _ = fs::remove_dir_all(&work_dir);
    fs::create_dir_all(&work_dir).map_err(|e| InstallError::Failed(e.to_string()))?;

    let result = (|| -> Result<PathBuf, InstallError> {
        check_cancelled(cancel)?;
        progress(InstallStage::Downloading, 0, dmg.size);
        let sums_text = fetch_text(checksums_url)?;
        let expected_hash = parse_sha256sums(&sums_text, &dmg.name).ok_or_else(|| {
            InstallError::Failed(format!("Missing SHA-256 entry for {}", dmg.name))
        })?;

        let dmg_path = work_dir.join("update.dmg");
        download_file_with_progress(
            &dmg.download_url,
            &dmg_path,
            dmg.size,
            cancel,
            &mut progress,
        )?;
        check_cancelled(cancel)?;

        progress(InstallStage::Verifying, dmg.size, dmg.size);
        let actual_hash = sha256_file(&dmg_path)?;
        if actual_hash != expected_hash {
            return Err(InstallError::Failed("SHA-256 checksum mismatch".into()));
        }

        let mount_point = work_dir.join("mnt");
        fs::create_dir_all(&mount_point).map_err(|e| InstallError::Failed(e.to_string()))?;
        let attach = Command::new("/usr/bin/hdiutil")
            .args(["attach", "-nobrowse", "-readonly", "-quiet", "-mountpoint"])
            .arg(&mount_point)
            .arg(&dmg_path)
            .output()
            .map_err(|e| InstallError::Failed(e.to_string()))?;
        if !attach.status.success() {
            let err = String::from_utf8_lossy(&attach.stderr).trim().to_owned();
            return Err(InstallError::Failed(if err.is_empty() {
                "Failed to mount DMG".into()
            } else {
                err
            }));
        }
        let _mount_guard = MountGuard(mount_point.clone());

        let source_app = mount_point.join(APP_NAME);
        if !source_app.is_dir() {
            return Err(InstallError::Failed(
                "DMG does not contain Folira.app".into(),
            ));
        }
        verify_bundle(&source_app)?;
        check_cancelled(cancel)?;

        progress(InstallStage::Installing, dmg.size, dmg.size);
        // Stage in the target's parent directory so the final swap is an atomic same-FS rename.
        let staged_path = parent.join(format!(".Folira-update-{pid}.app"));
        let _ = fs::remove_dir_all(&staged_path);
        let mut staging_guard = StagingGuard::new(staged_path.clone());
        let copy = Command::new("/usr/bin/ditto")
            .arg(&source_app)
            .arg(&staged_path)
            .output()
            .map_err(|e| InstallError::Failed(e.to_string()))?;
        if !copy.status.success() {
            return Err(InstallError::Failed("Failed to stage updated app".into()));
        }
        check_cancelled(cancel)?;
        staging_guard.disarm();
        Ok(staged_path)
    })();

    let staged_app = match result {
        Ok(path) => path,
        Err(err) => {
            let _ = fs::remove_dir_all(&work_dir);
            return Err(err);
        }
    };

    // Pass all paths as positional arguments (zero shell interpolation).
    let spawned = Command::new("/bin/sh")
        .args(["-c", SWAP_SCRIPT, "folira-updater"])
        .arg(pid.to_string())
        .arg(&staged_app)
        .arg(target_app)
        .arg(&work_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Err(err) = spawned {
        let _ = fs::remove_dir_all(&staged_app);
        let _ = fs::remove_dir_all(&work_dir);
        return Err(InstallError::Failed(err.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{resolve_bundle_from_exe, sha256_file};
    use std::path::Path;

    #[test]
    fn resolves_bundle_only_from_packaged_macos_app_layout() {
        assert_eq!(
            resolve_bundle_from_exe(Path::new("/Applications/Folira.app/Contents/MacOS/folira"))
                .as_deref(),
            Some(Path::new("/Applications/Folira.app"))
        );
        assert_eq!(
            resolve_bundle_from_exe(Path::new("/tmp/target/debug/folira")),
            None
        );
        assert_eq!(
            resolve_bundle_from_exe(Path::new("/Applications/Folira/Contents/MacOS/folira")),
            None
        );
    }

    #[test]
    fn sha256_file_matches_known_digest() {
        let mut tmp = tempfile::NamedTempFile::new().expect("temp file");
        // NIST FIPS 180-4 SHA-256 test vector for "abc".
        std::io::Write::write_all(&mut tmp, b"abc").expect("write");
        let hash = sha256_file(tmp.path()).expect("shasum");
        assert_eq!(
            hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
