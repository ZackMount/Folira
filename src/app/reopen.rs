use anyhow::{Context as _, Result, ensure};
use std::{
    cell::Cell,
    ffi::OsString,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
};

pub const AFTER_ACCESS: &str = "--after-access-restart";

/// Take the request only after eframe's shutdown and release of the desktop lock.
#[derive(Clone, Default)]
pub struct Reopen(Rc<Cell<Option<Launch>>>);

struct Launch {
    command: Command,
    packaged: bool,
}

impl Reopen {
    pub(super) fn request(&self, roots: &[PathBuf]) -> Result<()> {
        let exe = std::env::current_exe()?;
        ensure!(exe.is_file(), "Folira has moved. Reopen it from Finder.");
        self.0.set(Some(Launch::new(
            &exe,
            std::env::var_os("FOLIRA_DATA_HOME"),
            roots,
        )));
        Ok(())
    }

    pub fn finish(&self) -> Result<()> {
        let Some(mut next) = self.0.take() else {
            return Ok(());
        };
        if next.packaged {
            let status = next
                .command
                .status()
                .context("Launch Services unavailable")?;
            ensure!(status.success(), "Could not reopen Folira ({status})");
        } else {
            next.command.spawn().context("Could not reopen Folira")?;
        }
        Ok(())
    }
}

impl Launch {
    fn new(exe: &Path, home: Option<OsString>, roots: &[PathBuf]) -> Self {
        let bundle = exe.ancestors().nth(3).filter(|p| {
            p.extension().is_some_and(|ext| ext == "app") && exe.ends_with("Contents/MacOS/folira")
        });
        let mut command = if let Some(bundle) = bundle {
            let mut open = Command::new("/usr/bin/open");
            open.arg("-n");
            if let Some(path) = home {
                let mut profile = OsString::from("FOLIRA_DATA_HOME=");
                profile.push(path);
                open.arg("--env").arg(profile);
            }
            open.arg("-a").arg(bundle).arg("--args");
            open
        } else {
            Command::new(exe)
        };
        command
            .arg(AFTER_ACCESS)
            .env_remove("FOLIRA_MCP_TOKEN")
            .stdin(Stdio::null());
        for path in roots {
            command.arg("--root").arg(path);
        }
        Self {
            command,
            packaged: bundle.is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relaunch_keeps_exact_bundle_isolated_profile_and_restricted_roots() {
        let launch = Launch::new(
            Path::new("/Applications/A & B/Folira.app/Contents/MacOS/folira"),
            Some("/tmp/test profile".into()),
            &["/tmp/folder one".into(), "/tmp/目录".into()],
        );
        assert!(launch.packaged);
        assert_eq!(launch.command.get_program(), "/usr/bin/open");
        assert!(launch.command.get_args().eq([
            "-n",
            "--env",
            "FOLIRA_DATA_HOME=/tmp/test profile",
            "-a",
            "/Applications/A & B/Folira.app",
            "--args",
            AFTER_ACCESS,
            "--root",
            "/tmp/folder one",
            "--root",
            "/tmp/目录"
        ]));
        let bare = Launch::new(Path::new("/tmp/build/folira"), None, &[]);
        assert!(!bare.packaged);
        assert_eq!(bare.command.get_program(), "/tmp/build/folira");
        assert!(bare.command.get_args().eq([AFTER_ACCESS]));
    }
}
