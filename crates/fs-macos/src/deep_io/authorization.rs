use std::{
    io,
    path::Path,
    process::{Child, Command, Stdio},
};

// The authorized shell stages a private copy, checks the digest of that
// exact copy, and executes it with an empty environment. Neither arguments
// nor user-controlled paths are interpolated into shell or AppleScript code.
const STAGE: &str = r#"set -eu
umask 077
cd /
dir=$(/usr/bin/mktemp -d /private/tmp/Folira.XXXXXXXX)
trap '/bin/rm -f "$dir/bridge"; /bin/rmdir "$dir"' EXIT
/bin/cat "$1" > "$dir/bridge"
actual=$(/usr/bin/shasum -a 256 "$dir/bridge")
[ "${actual%% *}" = "$2" ] || exit 65
/bin/chmod 500 "$dir/bridge"
"$dir/bridge" --deep-io-pipe "$3" "$4""#;
const SCRIPT: &str = r#"on run argv
set cmd to "/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /bin/sh -c " & quoted form of (item 1 of argv) & " Folira"
repeat with arg in items 2 thru 5 of argv
set cmd to cmd & " " & quoted form of (contents of arg)
end repeat
do shell script cmd with administrator privileges with prompt "Folira requests temporary access to run fs_usage for system-wide file I/O monitoring."
end run"#;
pub(super) fn launch(path: &Path, errors: std::fs::File) -> io::Result<Child> {
    let exe = std::env::current_exe()?;
    let output = Command::new("/usr/bin/shasum")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .args(["-a", "256"])
        .arg(&exe)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    let digest = std::str::from_utf8(&output.stdout)
        .map_err(io::Error::other)?
        .split_whitespace()
        .next()
        .ok_or_else(|| io::Error::other("missing executable digest"))?;
    Command::new("/usr/bin/osascript")
        .args(["-e", SCRIPT, "--", STAGE])
        .arg(exe)
        .arg(digest)
        .arg(path)
        .arg(std::process::id().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(errors)
        .spawn()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staged_copy_rejects_wrong_digest_and_quotes_literal_arguments() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("app ' with spaces");
        std::fs::write(&source, b"#!/bin/sh\nprintf '%s\\n' \"$@\"\n")?;
        let run = |digest: &str| {
            Command::new("/bin/sh")
                .args(["-c", STAGE, "test"])
                .arg(&source)
                .arg(digest)
                .args(["socket ' name", "123"])
                .output()
        };
        assert_eq!(run("incorrect")?.status.code(), Some(65));
        let hash = Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .arg(&source)
            .output()?;
        let text = String::from_utf8(hash.stdout).map_err(io::Error::other)?;
        let output = run(text.split_whitespace().next().unwrap())?;
        assert!(output.status.success(), "{:?}", output.stderr);
        assert_eq!(output.stdout, b"--deep-io-pipe\nsocket ' name\n123\n");
        Ok(())
    }
}
