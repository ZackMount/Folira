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

fn sources(dir: &std::path::Path, check: &mut impl FnMut(&std::path::Path, &str)) {
    for item in std::fs::read_dir(dir).expect("inspect workspace sources") {
        let item = item.expect("source entry");
        let path = item.path();
        let ty = item.file_type().expect("source entry type");
        if ty.is_dir() && item.file_name() != "tests" {
            sources(&path, check);
        } else if ty.is_file()
            && path.extension().is_some_and(|ext| ext == "rs")
            && item.file_name() != "tests.rs"
        {
            let contents = std::fs::read_to_string(&path).expect("UTF-8 Rust source");
            check(&path, &contents);
        }
    }
}

#[test]
fn transitions_have_one_layer_and_timing_owner() {
    // Guard the escape hatches, not the number or names of screen components.
    // The actual frame-by-frame contract is tested in ui-kit/tiles/tests/pages.
    let mut violations = vec![];
    for root in ["src", "crates/ui-kit/src"] {
        sources(std::path::Path::new(root), &mut |path, file| {
            let local = path.strip_prefix(root).unwrap();
            let app = root == "src";
            let owns = |name: &str| !app && local == std::path::Path::new(name);
            for (index, line) in file.lines().enumerate() {
                let code = line.split("//").next().unwrap().trim();
                if code.is_empty() {
                    continue;
                }
                let mut forbid = |violates: bool, rule: &str| {
                    if violates {
                        violations.push(format!("{}:{} {rule}: {code}", path.display(), index + 1));
                    }
                };
                forbid(
                    !owns("motion.rs")
                        && (code.contains(".animate_bool") || code.contains(".animate_value")),
                    "use motion tracks",
                );
                forbid(
                    !owns("layers.rs")
                        && code
                            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_' && ch != ':')
                            .any(|part| part == "Area::new" || part.ends_with("::Area::new")),
                    "use layers",
                );
                forbid(
                    !owns("viewport.rs") && code.contains(".show_viewport_immediate("),
                    "use the viewport host",
                );
                forbid(
                    !owns("components/reveal/page.rs") && code.contains("Crossfade::page("),
                    "use the common page transition",
                );
                forbid(
                    code.contains(".pages.page_travel")
                        && !(owns("motion.rs")
                            || owns("tokens/motion.rs")
                            || path.ends_with("preferences/motion.rs")),
                    "travel belongs to motion",
                );
                if app {
                    forbid(
                        [
                            ".graphics_mut(",
                            ".set_opacity(",
                            ".multiply_opacity(",
                            "blur_layer_range(",
                            "set_transform_layer(",
                            "resolve_captured_shapes(",
                            "egui::Area::",
                            "egui::Modal::",
                            "egui::Window::",
                        ]
                        .iter()
                        .any(|pattern| code.contains(pattern)),
                        "use UI Kit composition",
                    );
                    forbid(
                        code.contains("consume_key(") && code.contains("Key::Tab)"),
                        "use exact Tab modifier handling",
                    );
                }
            }
        });
    }
    assert_eq!(violations, Vec::<String>::new());
}
