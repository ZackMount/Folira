#![forbid(unsafe_code)]

use std::process::Command;

#[test]
fn filesystem_crates_are_headless() {
    // Check the resolved graph, including transitive dependencies and renamed packages.
    let graph = Command::new(env!("CARGO"))
        .args([
            "tree",
            "--offline",
            "--locked",
            "--color",
            "never",
            "-p",
            "fs-*",
            "--edges",
            "normal",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ])
        .output()
        .expect("read Cargo dependency tree");
    assert!(
        graph.status.success(),
        "{}",
        String::from_utf8_lossy(&graph.stderr)
    );
    let packages = String::from_utf8(graph.stdout).expect("UTF-8 Cargo output");
    for name in packages
        .lines()
        .filter_map(|line| line.split_ascii_whitespace().next())
    {
        assert!(
            !matches!(
                name,
                "ui-kit"
                    | "egui"
                    | "eframe"
                    | "wgpu"
                    | "winit"
                    | "objc2-app-kit"
                    | "cocoa"
                    | "muda"
                    | "tray-icon"
                    | "global-hotkey"
            ),
            "unexpected UI dependency {name} in the filesystem crates"
        );
    }
}
