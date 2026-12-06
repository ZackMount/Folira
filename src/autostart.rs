use anyhow::{Context, Result};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const LABEL: &str = "com.folira.desktop";
const PLIST_NAME: &str = "com.folira.desktop.plist";

/// Returns `~/Library/LaunchAgents/com.folira.desktop.plist`.
#[must_use]
pub fn agent_path(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents").join(PLIST_NAME)
}

#[must_use]
pub fn is_enabled(home: &Path) -> bool {
    agent_path(home).is_file()
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn render_plist(executable: &Path) -> Result<String> {
    let exe_str = executable
        .to_str()
        .context("Launch agent executable path must be valid UTF-8")?;
    let escaped = xml_escape(exe_str);
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{escaped}</string>
        <string>--background</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
    ))
}

fn write_agent(home: &Path, executable: &Path) -> Result<()> {
    let path = agent_path(home);
    let dir = path
        .parent()
        .context("LaunchAgents directory path missing parent")?;
    fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    let content = render_plist(executable)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)
        .with_context(|| format!("stage plist in {}", dir.display()))?;
    tmp.write_all(content.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(&path)
        .map_err(|e| e.error)
        .with_context(|| format!("install {}", path.display()))?;
    Ok(())
}

fn remove_agent(home: &Path) -> Result<()> {
    let path = agent_path(home);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("remove {}", path.display())),
    }
}

/// Enable or disable macOS Launch at Login via a per-user `LaunchAgent` plist.
/// Starts silently in the menu bar (`--background`) with interactive `QoS` for instant hotkey wake.
pub fn set_enabled(home: &Path, enabled: bool) -> Result<()> {
    if enabled {
        let exe = std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .context("resolve current executable path")?;
        write_agent(home, &exe)
    } else {
        remove_agent(home)
    }
}

#[cfg(test)]
mod tests {
    use super::{agent_path, is_enabled, remove_agent, render_plist, write_agent};
    use std::path::Path;

    #[test]
    fn write_and_remove_launch_agent_round_trip() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        assert!(!is_enabled(home.path()));

        let exe = Path::new("/Applications/Folira.app/Contents/MacOS/folira");
        write_agent(home.path(), exe)?;
        assert!(is_enabled(home.path()));

        let raw = std::fs::read_to_string(agent_path(home.path()))?;
        assert!(raw.contains("<string>com.folira.desktop</string>"));
        assert!(raw.contains("<string>/Applications/Folira.app/Contents/MacOS/folira</string>"));
        assert!(raw.contains("<string>--background</string>"));
        assert!(raw.contains("<key>RunAtLoad</key>"));
        assert!(raw.contains("<string>Interactive</string>"));

        remove_agent(home.path())?;
        assert!(!is_enabled(home.path()));
        // Removing again is a clean no-op.
        remove_agent(home.path())?;
        Ok(())
    }

    #[test]
    fn plist_escapes_xml_special_characters() -> anyhow::Result<()> {
        let plist = render_plist(Path::new(
            "/Users/a&b/Folira <Dev>.app/Contents/MacOS/folira",
        ))?;
        assert!(plist.contains("/Users/a&amp;b/Folira &lt;Dev&gt;.app/Contents/MacOS/folira"));
        Ok(())
    }
}
