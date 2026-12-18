#![forbid(unsafe_code)]

use anyhow::Result;
use std::{fs, path::Path, process::Command};

fn command(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_folira"));
    cmd.env_remove("FOLIRA_MCP_TOKEN")
        .env("FOLIRA_DATA_HOME", home)
        .arg("--mcp");
    cmd
}

#[test]
fn retired_scan_options_and_missing_tokens_never_open_the_gui_or_create_an_index() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path();
    for args in [
        vec![],
        vec!["--root"],
        vec!["--allow-content"],
        vec!["--exclude", "/tmp"],
        vec!["--root", "/"],
        vec!["--root", home.to_str().unwrap(), "--allow-content"],
        vec!["--unknown"],
    ] {
        let output = command(home).args(args).output()?;
        assert!(!output.status.success());
        assert_eq!(output.stdout, b"");
        assert!(String::from_utf8(output.stderr)?.contains("Settings"));
    }
    let output = command(home).arg("--help").output()?;
    assert!(output.status.success());
    assert_eq!(output.stdout, b"");
    let help = String::from_utf8(output.stderr)?;
    assert!(help.contains("--mcp") && !help.contains("--root"));
    assert!(!home.join("Library").exists());
    Ok(())
}

#[test]
fn disabled_or_revoked_credentials_never_trigger_a_cold_launch() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("Library/Application Support/Folira");
    fs::create_dir_all(&dir)?;
    for enabled in [false, true] {
        let prefs = serde_json::json!({"mcp":{"enabled":enabled,"connections":[]}});
        fs::write(dir.join("preferences.json"), prefs.to_string())?;
        let out = command(temp.path())
            .env("FOLIRA_MCP_TOKEN", "a".repeat(64))
            .output()?;
        assert!(!out.status.success());
        assert_eq!(out.stdout, b"");
        let stderr = String::from_utf8(out.stderr)?;
        assert!(
            stderr.contains(if enabled { "revoked" } else { "disabled" }),
            "{stderr}"
        );
        assert!(!stderr.contains(&"a".repeat(64)));
        assert_eq!(fs::read_dir(&dir)?.count(), 1);
    }
    Ok(())
}
