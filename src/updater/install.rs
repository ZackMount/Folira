use super::{DOWNLOAD_PREFIX, InstallFiles, InstallStage, ReleaseAsset, http, parse_sha256sums};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

const EXPECTED_BUNDLE_ID: &str = "com.folira.desktop";
const APP_NAME: &str = "Folira.app";
// Older releases list hashes but no Content-Length in SHA256SUMS.txt.
const MAX_UNKNOWN_SIZE: u64 = 512 * 1024 * 1024;

const SWAP_SCRIPT: &str = r#"
pid="$1"
workdir="$2"
target="$3"
original="$4"
staged="$workdir/Folira.app"
backup="$workdir/Previous.app"

i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 150 ]; do
  sleep 0.1
  i=$((i + 1))
done

# Never replace a running app or one that changed during the download.
if kill -0 "$pid" 2>/dev/null || [ "$(/usr/bin/stat -f '%d:%i' "$target")" != "$original" ]; then
  /bin/rm -rf "$workdir"
  exit 1
fi
if ! /bin/mv "$target" "$backup"; then
  /bin/rm -rf "$workdir"
  exit 1
fi
if [ ! -e "$target" ] && /bin/mv "$staged" "$target"; then
  if /usr/bin/open -n "$target"; then
    /bin/rm -rf "$workdir"
    exit 0
  fi
  /bin/mv "$target" "$staged" || exit 1
fi
# Leave the backup untouched if another app appeared at the target.
if [ ! -e "$target" ] && /bin/mv "$backup" "$target"; then
  /bin/rm -rf "$workdir"
  /usr/bin/open -n "$target"
fi
exit 1
"#;

#[derive(Debug)]
pub enum InstallError {
    Cancelled,
    Failed(String),
}

impl From<io::Error> for InstallError {
    fn from(err: io::Error) -> Self {
        Self::Failed(err.to_string())
    }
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
        match Command::new("/usr/bin/hdiutil")
            .args(["detach", "-quiet"])
            .arg(&self.0)
            .status()
        {
            Ok(status) if status.success() => {}
            Ok(status) => {
                crate::logging::warn("updater", &format!("Failed to detach installer: {status}"));
            }
            Err(err) => {
                crate::logging::warn("updater", &format!("Failed to detach installer: {err}"));
            }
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

fn download(
    url: &str,
    dest: &Path,
    limit: u64,
    timeout: u32,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<u64, InstallError> {
    if !url.starts_with(DOWNLOAD_PREFIX) {
        return Err(InstallError::Failed("Untrusted download URL".into()));
    }
    check_cancelled(cancel)?;
    let mut command = http::curl();
    command.arg("--max-filesize").arg(limit.to_string());
    let mut child = command
        .args([
            "--fail",
            "--connect-timeout",
            "15",
            "--max-time",
            &timeout.to_string(),
            "--output",
        ])
        .arg(dest)
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let mut last = 0;
    loop {
        if cancel.load(Ordering::Acquire) {
            child.kill()?;
            child.wait()?;
            return Err(InstallError::Cancelled);
        }
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(InstallError::Failed(format!("Download failed ({status})")));
            }
            let size = fs::metadata(dest)?.len();
            if size == 0 || size > limit {
                return Err(InstallError::Failed("Unexpected download size".into()));
            }
            progress(size);
            return Ok(size);
        }
        if let Ok(meta) = fs::metadata(dest)
            && meta.len() != last
        {
            last = meta.len();
            progress(last);
        }
        thread::sleep(Duration::from_millis(80));
    }
}

fn verify_checksum_file(file: &ReleaseAsset, path: &Path, size: u64) -> Result<(), InstallError> {
    if file.size != 0 && file.size != size {
        return Err(InstallError::Failed("SHA256SUMS.txt size mismatch".into()));
    }
    if let Some(hash) = &file.sha256
        && sha256_file(path)? != *hash
    {
        return Err(InstallError::Failed(
            "SHA256SUMS.txt digest mismatch".into(),
        ));
    }
    Ok(())
}

fn expected_checksum(dmg: &ReleaseAsset, sums: &str) -> Result<String, InstallError> {
    let hash = parse_sha256sums(sums, &dmg.name)
        .ok_or_else(|| InstallError::Failed(format!("Invalid SHA-256 entry for {}", dmg.name)))?;
    if dmg
        .sha256
        .as_ref()
        .is_some_and(|declared| *declared != hash)
    {
        return Err(InstallError::Failed(
            "Release digest and SHA256SUMS disagree".into(),
        ));
    }
    Ok(hash)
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

fn verify_bundle(app_path: &Path, version: &str) -> Result<(), InstallError> {
    let plist = app_path.join("Contents/Info.plist");
    if !fs::symlink_metadata(app_path)?.is_dir() || !plist.is_file() {
        return Err(InstallError::Failed("Invalid application bundle".into()));
    }
    for (field, expected) in [
        ("CFBundleIdentifier", EXPECTED_BUNDLE_ID),
        ("CFBundleShortVersionString", version),
        ("CFBundleExecutable", "folira"),
    ] {
        let value = Command::new("/usr/libexec/PlistBuddy")
            .args(["-c", &format!("Print :{field}")])
            .arg(&plist)
            .output()?;
        if !value.status.success() || String::from_utf8_lossy(&value.stdout).trim() != expected {
            return Err(InstallError::Failed(format!(
                "Unexpected {field} in update"
            )));
        }
    }
    let sign = Command::new("/usr/bin/codesign")
        .args([
            "--verify",
            "--deep",
            "--strict",
            "--architecture",
            super::ARCH,
        ])
        .arg(app_path)
        .output()
        .map_err(|e| InstallError::Failed(e.to_string()))?;
    if !sign.status.success() {
        return Err(InstallError::Failed(
            "App signature or architecture verification failed".into(),
        ));
    }
    Ok(())
}

fn prepare(
    files: &InstallFiles,
    version: &str,
    parent: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(InstallStage, u64, u64),
) -> Result<tempfile::TempDir, InstallError> {
    check_cancelled(cancel)?;
    let InstallFiles { dmg, checksums } = files;
    let work = tempfile::Builder::new()
        .prefix("folira-update-")
        .tempdir()?;
    let sums = work.path().join("SHA256SUMS.txt");
    progress(InstallStage::Downloading, 0, dmg.size);
    let size = download(
        &checksums.download_url,
        &sums,
        http::MAX_BYTES,
        20,
        cancel,
        |_| {},
    )?;
    verify_checksum_file(checksums, &sums, size)?;
    let hash = expected_checksum(dmg, &fs::read_to_string(sums)?)?;
    let path = work.path().join("update.dmg");
    let limit = if dmg.size == 0 {
        MAX_UNKNOWN_SIZE
    } else {
        dmg.size
    };
    let bytes = download(&dmg.download_url, &path, limit, 300, cancel, |done| {
        progress(InstallStage::Downloading, done, dmg.size);
    })?;
    check_cancelled(cancel)?;
    progress(InstallStage::Verifying, bytes, bytes);
    if dmg.size != 0 && bytes != dmg.size {
        return Err(InstallError::Failed("Installer size mismatch".into()));
    }
    if sha256_file(&path)? != hash {
        return Err(InstallError::Failed("SHA-256 checksum mismatch".into()));
    }

    let mount = work.path().join("mnt");
    fs::create_dir(&mount)?;
    let attach = Command::new("/usr/bin/hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-noautoopen",
            "-readonly",
            "-quiet",
            "-mountpoint",
        ])
        .arg(&mount)
        .arg(&path)
        .output()?;
    if !attach.status.success() {
        return Err(InstallError::Failed(format!(
            "Failed to mount DMG: {}",
            attach.status
        )));
    }
    let _mount_guard = MountGuard(mount.clone());
    let source = mount.join(APP_NAME);
    verify_bundle(&source, version)?;
    check_cancelled(cancel)?;

    progress(InstallStage::Installing, bytes, bytes);
    // Both staged app and rollback copy live on the target volume. A unique
    // private directory keeps an abandoned update from colliding with a new one.
    let staging = tempfile::Builder::new()
        .prefix(".Folira-update-")
        .tempdir_in(parent)?;
    let staged = staging.path().join(APP_NAME);
    let copy = Command::new("/usr/bin/ditto")
        .arg(source)
        .arg(&staged)
        .output()?;
    if !copy.status.success() {
        return Err(InstallError::Failed("Failed to stage updated app".into()));
    }
    verify_bundle(&staged, version)?;
    check_cancelled(cancel)?;
    Ok(staging)
}

pub fn download_verify_and_stage(
    files: &InstallFiles,
    version: &str,
    target_app: &Path,
    cancel: &AtomicBool,
    progress: impl FnMut(InstallStage, u64, u64),
) -> Result<(), InstallError> {
    let parent = target_app
        .parent()
        .ok_or_else(|| InstallError::Failed("Invalid target app path".into()))?;
    let meta = fs::symlink_metadata(target_app)?;
    let staging = prepare(files, version, parent, cancel, progress)?;
    Command::new("/bin/sh")
        .args(["-c", SWAP_SCRIPT, "folira-updater"])
        .arg(std::process::id().to_string())
        .arg(staging.path())
        .arg(target_app)
        .arg(format!("{}:{}", meta.dev(), meta.ino()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // The helper owns cleanup only after spawn succeeds.
    drop(staging.keep());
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

    #[test]
    fn manifest_and_checksum_list_must_agree_but_legacy_assets_are_supported() {
        let mut dmg = super::ReleaseAsset {
            name: "Folira-0.2.1-arm64.dmg".into(),
            download_url: String::new(),
            size: 123,
            sha256: None,
        };
        let hash = "a".repeat(64);
        let sums = format!("{hash}  {}\n", dmg.name);
        assert_eq!(super::expected_checksum(&dmg, &sums).unwrap(), hash);
        dmg.sha256 = Some(hash.clone());
        assert_eq!(super::expected_checksum(&dmg, &sums).unwrap(), hash);
        dmg.sha256 = Some("b".repeat(64));
        assert!(super::expected_checksum(&dmg, &sums).is_err());
        assert!(super::expected_checksum(&dmg, "").is_err());
    }

    #[test]
    fn checksum_file_digest_covers_both_rows_and_is_optional_for_old_releases()
    -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("SHA256SUMS.txt");
        let mut file = super::InstallFiles::sample().checksums;
        let contents = format!(
            "{}  arm64.dmg\n{}  x86_64.dmg\n",
            "a".repeat(64),
            "b".repeat(64)
        );
        std::fs::write(&path, &contents)?;
        file.size = contents.len() as u64;
        file.sha256 = Some(sha256_file(&path).unwrap());
        super::verify_checksum_file(&file, &path, file.size).unwrap();
        assert!(super::verify_checksum_file(&file, &path, file.size - 1).is_err());
        for marker in ["a", "b"] {
            std::fs::write(&path, contents.replacen(marker, "c", 1))?;
            assert!(super::verify_checksum_file(&file, &path, file.size).is_err());
        }
        file.sha256 = None;
        super::verify_checksum_file(&file, &path, file.size).unwrap();
        Ok(())
    }

    #[test]
    fn cancellation_precedes_network_and_never_creates_a_stage() {
        let temp = tempfile::tempdir().unwrap();
        let files = super::InstallFiles::sample();
        let cancel = std::sync::atomic::AtomicBool::new(true);
        let result = super::prepare(&files, "0.2.1", temp.path(), &cancel, |_, _, _| {
            panic!("already cancelled")
        });
        assert!(matches!(result, Err(super::InstallError::Cancelled)));
        assert_eq!(temp.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn swap_checks_original_identity_and_restores_it_on_launch_failure() -> std::io::Result<()> {
        use std::{fs, os::unix::fs::MetadataExt, process::Command};
        for (changed, launches) in [(true, true), (false, false), (false, true)] {
            let root = tempfile::tempdir()?;
            let target = root.path().join("Fo lira '$.app");
            let work = root.path().join("test stage");
            let staged = work.join("Folira.app");
            fs::create_dir(&target)?;
            fs::write(target.join("version"), "old")?;
            fs::create_dir_all(&staged)?;
            fs::write(staged.join("version"), "new")?;
            let meta = fs::metadata(&target)?;
            if changed {
                fs::rename(&target, root.path().join("moved.app"))?;
                fs::create_dir(&target)?;
                fs::write(target.join("version"), "replacement")?;
            }
            // Run the real same-volume swap against disposable directories without launching Finder.
            let script = super::SWAP_SCRIPT.replace(
                "/usr/bin/open -n \"$target\"",
                if launches { "true" } else { "false" },
            );
            assert!(!script.contains("/usr/bin/open"));
            let ok = Command::new("/bin/sh")
                .args(["-c", &script, "test", "2147483647"])
                .arg(&work)
                .arg(&target)
                .arg(format!("{}:{}", meta.dev(), meta.ino()))
                .status()?
                .success();
            assert_eq!(ok, !changed && launches);
            let expected = if changed {
                "replacement"
            } else if launches {
                "new"
            } else {
                "old"
            };
            assert_eq!(fs::read_to_string(target.join("version"))?, expected);
            assert!(!work.exists());
        }
        Ok(())
    }
}
