use super::{
    REPO_URL, ReleaseAsset, ReleaseInfo, UpdateEvent, parse_release_notes, parse_sha256sums,
    release::{self, Release, Source},
};

#[test]
fn semver_ordering_handles_v_prefix_and_prerelease() {
    let v010 = release::version("0.1.0").expect("v0.1.0");
    let v020_rc = release::version("v0.2.0-rc.1").expect("v0.2.0-rc.1");
    let v020 = release::version("v0.2.0").expect("v0.2.0");
    let v100 = release::version("V1.0.0").expect("V1.0.0");
    assert!(v010 < v020_rc);
    assert!(v020_rc < v020);
    assert!(v020 < v100);
    assert!(release::version("not-a-version").is_err());
}

#[test]
fn parse_release_notes_cleans_bullets_and_strips_changelog_link() {
    let notes = parse_release_notes(
        "\n- Fix context menu overlap\n* Reduce idle CPU\n• Improve layout\n\nFull Changelog: https://github.com/ZackMount/Folira/commits/v0.1.1\n",
    );
    assert_eq!(
        notes,
        vec![
            ui_kit::components::MarkdownBlock::Bullet(vec![
                ui_kit::components::MarkdownSpan::Text("Fix context menu overlap".into())
            ]),
            ui_kit::components::MarkdownBlock::Bullet(vec![
                ui_kit::components::MarkdownSpan::Text("Reduce idle CPU".into())
            ]),
            ui_kit::components::MarkdownBlock::Bullet(vec![
                ui_kit::components::MarkdownSpan::Text("Improve layout".into())
            ]),
        ]
    );
}

#[test]
fn parse_sha256sums_validates_hex_and_matches_exact_asset() {
    let valid_hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let sums =
        format!("{valid_hash}  Folira-0.2.0-arm64.dmg\nnot-a-hash  Folira-0.2.0-x86_64.dmg\n");
    assert_eq!(
        parse_sha256sums(&sums, "Folira-0.2.0-arm64.dmg").as_deref(),
        Some(valid_hash)
    );
    assert_eq!(parse_sha256sums(&sums, "Folira-0.2.0-x86_64.dmg"), None);
    assert_eq!(parse_sha256sums(&sums, "missing.dmg"), None);
}

#[test]
fn parse_release_handles_notes_assets_untrusted_urls_and_errors() {
    let payload = r#"{
        "tag_name": "v0.2.0",
        "html_url": "https://github.com/ZackMount/Folira/releases/tag/v0.2.0",
        "body": "- One-click update\n- Show release notes",
        "assets": [
            {
                "name": "Folira-0.2.0-arm64.dmg",
                "browser_download_url": "https://github.com/ZackMount/Folira/releases/download/v0.2.0/Folira-0.2.0-arm64.dmg",
                "size": 10048576
            },
            {
                "name": "Folira-0.2.0-x86_64.dmg",
                "browser_download_url": "https://evil.example/Folira-0.2.0-x86_64.dmg",
                "size": 10048576
            },
            {
                "name": "SHA256SUMS.txt",
                "browser_download_url": "https://github.com/ZackMount/Folira/releases/download/v0.2.0/SHA256SUMS.txt",
                "size": 180
            }
        ]
    }"#;
    assert_eq!(
        parse_api(payload, "0.1.1", "arm64"),
        UpdateEvent::Available(ReleaseInfo {
            version: "0.2.0".into(),
            html_url: "https://github.com/ZackMount/Folira/releases/tag/v0.2.0".into(),
            notes: parse_release_notes("- One-click update\n- Show release notes"),
            files: Some(
                super::InstallFiles {
                    dmg: ReleaseAsset {
                        name: "Folira-0.2.0-arm64.dmg".into(),
                        download_url: format!(
                            "{REPO_URL}/releases/download/v0.2.0/Folira-0.2.0-arm64.dmg"
                        ),
                        size: 10_048_576,
                        sha256: None,
                    },
                    checksums: ReleaseAsset {
                        name: "SHA256SUMS.txt".into(),
                        download_url: format!("{REPO_URL}/releases/download/v0.2.0/SHA256SUMS.txt"),
                        size: 180,
                        sha256: None,
                    }
                }
                .into()
            ),
        })
    );
    // Untrusted asset URLs are rejected cleanly.
    let untrusted_arch = parse_api(payload, "0.1.1", "x86_64");
    assert!(matches!(
        untrusted_arch,
        UpdateEvent::Available(ReleaseInfo { files: None, .. })
    ));
    // Non-GitHub release URLs fall back cleanly to the canonical repository releases page.
    assert_eq!(
        parse_api(
            r#"{"tag_name":"v0.3.0","html_url":"http://untrusted.example/x"}"#,
            "0.1.0",
            "arm64"
        ),
        UpdateEvent::Available(ReleaseInfo {
            version: "0.3.0".into(),
            html_url: format!("{REPO_URL}/releases"),
            notes: vec![],
            files: None,
        })
    );
    assert_eq!(
        parse_api(r#"{"tag_name":"v0.1.1"}"#, "0.1.1", "arm64"),
        UpdateEvent::UpToDate("0.1.1".into())
    );
}

fn parse_api(raw: &str, current: &str, arch: &str) -> UpdateEvent {
    serde_json::from_str::<Release>(raw)
        .unwrap()
        .resolve(Source::Api, current, arch)
        .unwrap()
}

pub(super) fn manifest(version: &str) -> serde_json::Value {
    use serde_json::json;
    let names = [
        format!("Folira-{version}-arm64.dmg"),
        format!("Folira-{version}-x86_64.dmg"),
        "SHA256SUMS.txt".to_owned(),
    ];
    let assets = names.map(|name| {
        json!({
            "name":name,
            "browser_download_url": format!("{REPO_URL}/releases/download/v{version}/{name}"),
            "size":12345,
            "digest": format!("sha256:{}", "a".repeat(64))
        })
    });
    json!({
        "schema_version":1, "tag_name":format!("v{version}"),
        "html_url":format!("{REPO_URL}/releases/tag/v{version}"),
        "body":"### Fixed\n- 修正更新提示", "assets":assets
    })
}

#[test]
fn future_schema_duplicates_mismatches_and_unstable_releases_are_rejected() {
    use serde_json::json;
    let good = manifest("0.2.1");
    for (path, value) in [
        ("/schema_version", json!(2)),
        ("/schema_version", json!(null)),
        ("/draft", json!(true)),
        ("/prerelease", json!(true)),
        ("/html_url", json!("https://github.com/another/repo")),
        ("/tag_name", json!("v0.2.0")),
        ("/tag_name", json!("v0.2.1-rc.1")),
        ("/tag_name", json!("v0.2.1/../other")),
        ("/body", json!(null)),
        ("/assets/1/size", json!(0)),
        ("/assets/0/digest", json!("sha256:abcd")),
        ("/assets/2/digest", json!(null)),
        ("/assets/0/name", json!("../Folira-0.2.1-arm64.dmg")),
        (
            "/assets/1/browser_download_url",
            json!(
                "https://github.com/ZackMount/Folira/releases/download/v0.2.0/Folira-0.2.1-x86_64.dmg"
            ),
        ),
        (
            "/assets/2/browser_download_url",
            json!(
                "https://github.com/ZackMount/Folira/releases/download/v0.2.1/SHA256SUMS.txt?other"
            ),
        ),
        ("/assets", json!([])),
    ] {
        let mut wrong = good.clone();
        match path {
            "/draft" => wrong["draft"] = value,
            "/prerelease" => wrong["prerelease"] = value,
            _ => *wrong.pointer_mut(path).unwrap() = value,
        }
        let feed: Release = serde_json::from_value(wrong).unwrap();
        assert!(
            feed.resolve(Source::Manifest, "0.2.0", "arm64").is_err(),
            "{path}"
        );
    }
    let mut duplicate = good.clone();
    duplicate["assets"]
        .as_array_mut()
        .unwrap()
        .push(good["assets"][0].clone());
    let feed: Release = serde_json::from_value(duplicate).unwrap();
    assert!(feed.resolve(Source::Manifest, "0.1.9", "arm64").is_err());
    let UpdateEvent::Available(info) = feed.resolve(Source::Api, "0.1.9", "arm64").unwrap() else {
        panic!()
    };
    assert!(info.files.is_none());
}

#[test]
fn no_downgrade_or_ambiguous_checksum() {
    let feed: Release = serde_json::from_value(manifest("0.2.1")).unwrap();
    for current in ["0.2.1", "0.2.10", "1.0.0"] {
        assert_eq!(
            feed.resolve(Source::Manifest, current, "x86_64").unwrap(),
            UpdateEvent::UpToDate(current.into())
        );
    }
    let hash = "a".repeat(64);
    let line = format!("{hash} *Folira.dmg");
    assert_eq!(parse_sha256sums(&line, "Folira.dmg"), Some(hash));
    assert_eq!(
        parse_sha256sums(&format!("{line}\n{line}"), "Folira.dmg"),
        None
    );
    assert_eq!(
        parse_sha256sums(&format!("{line} trailing"), "Folira.dmg"),
        None
    );
    assert_eq!(
        parse_sha256sums(&format!("bad  Folira.dmg\n{line}"), "Folira.dmg"),
        None
    );
}

#[test]
fn publisher_keeps_legacy_names_urls_and_notes_for_both_architectures() -> anyhow::Result<()> {
    use std::{fs, process::Command};
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let changelog = dir.join("CHANGELOG.md");
    let notes = dir.join("notes.md");
    fs::write(
        &changelog,
        "## v0.2.10 - Newer\n- unrelated\n## v0.2.1 - Today\n\n### Fixed\n\n- Écran · 搜索\n## v0.2.0\n- old",
    )?;
    let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let make = |tag: &str| {
        Command::new("python3")
            .arg("scripts/release_metadata.py")
            .args(["--tag", tag, "--assets"])
            .arg(dir)
            .arg("--changelog")
            .arg(&changelog)
            .arg("--notes")
            .arg(&notes)
            .output()
    };
    let mut expected = String::new();
    for arch in ["arm64", "x86_64"] {
        let name = format!("Folira-0.2.1-{arch}.dmg");
        fs::write(dir.join(&name), "abc")?;
        let row = format!("{hash}  {name}\n");
        fs::write(dir.join(format!("{name}.sha256")), &row)?;
        expected.push_str(&row);
    }
    let generated = make("v0.2.1")?;
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let sums = fs::read_to_string(dir.join("SHA256SUMS.txt"))?;
    assert_eq!(sums, expected);
    let json: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("update.json"))?)?;
    assert_eq!(json["body"], "### Fixed\n- Écran · 搜索");
    assert_eq!(json["body"], fs::read_to_string(&notes)?.trim_end());
    let feed: Release = serde_json::from_value(json)?;
    for arch in ["arm64", "x86_64"] {
        for current in ["0.1.9", "0.2.0", "0.2.1-rc.2"] {
            let response = feed.resolve(Source::Manifest, current, arch)?;
            assert_eq!(response, feed.resolve(Source::Api, current, arch)?);
            let UpdateEvent::Available(info) = response else {
                panic!("expected {arch}")
            };
            let files = info.files.unwrap();
            let dmg = &files.dmg;
            assert_eq!(dmg.name, format!("Folira-0.2.1-{arch}.dmg"));
            assert_eq!(dmg.size, 3);
            assert_eq!(dmg.sha256.as_deref(), Some(hash));
            assert_eq!(parse_sha256sums(&sums, &dmg.name), dmg.sha256);
            assert_eq!(
                files.checksums.download_url,
                format!("{REPO_URL}/releases/download/v0.2.1/SHA256SUMS.txt")
            );
        }
    }
    assert!(!make("v0.2.0")?.status.success());
    assert!(!make("v0.2.1-rc.1")?.status.success());
    for missing in ["## v0.2.10\n- Other", "## v0.2.1\n\n## v0.2.0\n- Older"] {
        fs::write(&changelog, missing)?;
        assert!(!make("v0.2.1")?.status.success());
    }
    fs::write(&changelog, "## v0.2.1\n- Updated")?;
    let intel = dir.join("Folira-0.2.1-x86_64.dmg");
    fs::write(&intel, "modified after signing")?;
    assert!(!make("v0.2.1")?.status.success());
    fs::remove_file(intel)?;
    assert!(!make("v0.2.1")?.status.success());
    Ok(())
}

impl super::InstallFiles {
    pub(crate) fn sample() -> Self {
        let base = format!("{REPO_URL}/releases/download/v0.1.2");
        let file = |name: &str, size| ReleaseAsset {
            name: name.to_owned(),
            download_url: format!("{base}/{name}"),
            size,
            sha256: None,
        };
        Self {
            dmg: file("Folira-0.1.2-arm64.dmg", 10_048_576),
            checksums: file("SHA256SUMS.txt", 180),
        }
    }
}

#[test]
fn throttle_and_http_messages_use_each_locale_and_show_the_local_reset_time() {
    use super::UpdateFailureKind;
    let time = chrono::Utc::now().timestamp() + 90;
    let clock = chrono::DateTime::from_timestamp(time, 0)
        .unwrap()
        .with_timezone(&chrono::Local)
        .format("%H:%M:%S")
        .to_string();
    for locale in crate::i18n::Locale::ALL {
        let s = locale.strings();
        let quota = UpdateFailureKind::Limited(time).message(s);
        assert!(
            quota.contains(&clock) && !quota.contains("{time}"),
            "{}",
            locale.code()
        );
        assert_ne!(quota, s.update_check_failed);
        assert!(UpdateFailureKind::Http(403).message(s).contains("403"));
    }
}

#[test]
fn install_cancellation_returns_to_the_original_release_and_keeps_the_button_actionable() {
    use super::{InstallStage, Trigger, UpdateStatus, Updater};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let home = tempfile::tempdir().unwrap();
    let mut updater = Updater::new(home.path());
    let ctx = egui::Context::default();
    let UpdateEvent::Available(info) = parse_api(&manifest("8.1.0").to_string(), "0.2.1", "arm64")
    else {
        panic!("available")
    };
    let cancelled = Arc::new(AtomicBool::new(false));
    updater.cancel = Some(cancelled.clone());
    updater.status = UpdateStatus::Updating {
        info: info.clone(),
        stage: InstallStage::Downloading,
        downloaded: 0,
        total: 12345,
    };
    let (tx, rx) = crossbeam_channel::bounded(2);
    updater.rx = Some(rx);
    updater.check(&ctx, Trigger::Manual);
    assert!(updater.is_updating());
    updater.cancel_install();
    assert!(cancelled.load(Ordering::Acquire));
    tx.send(UpdateEvent::Progress {
        stage: InstallStage::Downloading,
        downloaded: 1250,
        total: 12345,
    })
    .unwrap();
    tx.send(UpdateEvent::InstallCancelled).unwrap();
    assert_eq!(updater.poll(), Some(UpdateEvent::InstallCancelled));
    assert_eq!(updater.status(), &UpdateStatus::Available(info));
    assert!(updater.cancel.is_none() && updater.rx.is_none());
}
