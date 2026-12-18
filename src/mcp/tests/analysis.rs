use super::{call, indexed};
use crate::mcp::{authorize_folder, schema};
use anyhow::Result;
use fs_query::executor::Generation;
use serde_json::{Value, json};
use std::{fs, os::unix::fs::symlink, path::Path, sync::Arc, time::SystemTime};

const LARGEST: &str = "folira_largest_folders";
const DEVELOPMENT: &str = "folira_development_artifacts";

fn file(path: &Path, n: usize) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, vec![b'x'; n])?;
    Ok(())
}

#[test]
fn coverage_is_local_to_the_grant_and_unknown_snapshots_stay_searchable() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path().canonicalize()?;
    let root = home.join("volume");
    let project = root.join("project");
    file(&project.join("main.rs"), 8)?;
    let mut desktop = indexed(&home, std::slice::from_ref(&root), &[])?;
    {
        let mut c = desktop.engine.catalog.write().unwrap();
        let coordinator = &mut c.volumes.values_mut().next().unwrap().coordinator;
        coordinator.state = fs_macos::coordinator::State::Live;
        coordinator.scan_errors.push((
            root.join("private"),
            std::io::ErrorKind::PermissionDenied.into(),
        ));
    }
    let all = call(&desktop.client, "folira_status", json!({}))?;
    assert_eq!(all["incomplete"], true);
    assert_eq!(all["roots"][0]["coverage_known"], true);
    {
        let c = desktop.engine.catalog.read().unwrap();
        desktop.client.access.folder =
            Some(authorize_folder(&c, c.volumes.keys().copied(), &project)?);
    }
    let scoped = call(&desktop.client, "folira_status", json!({}))?;
    assert_eq!(scoped["incomplete"], false);
    assert_eq!(scoped["roots"][0]["complete"], true);
    assert!(scoped["roots"][0].get("scan_errors").is_none());
    {
        let mut c = desktop.engine.catalog.write().unwrap();
        c.volumes
            .values_mut()
            .next()
            .unwrap()
            .coordinator
            .coverage_known = false;
    }
    let unknown = call(&desktop.client, "folira_status", json!({}))?;
    assert_eq!(unknown["ready"], true);
    assert_eq!(unknown["incomplete"], true);
    assert_eq!(unknown["roots"][0]["coverage_known"], false);
    let search = call(&desktop.client, "folira_search", json!({"query":"main.rs"}))?;
    assert_eq!(search["total"], 1);
    assert_eq!(search["incomplete"], true);
    desktop.shutdown()
}

#[test]
fn independent_large_branches_have_consistent_totals_and_pages() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path().canonicalize()?;
    let root = home.join("scope");
    let work = root.join("home/projects");
    let project = work.join("app");
    let vm = root.join("home/VMs/guest.pvm");
    file(&project.join("Cargo.toml"), 40)?;
    file(&project.join("output/debug/large"), 80)?;
    file(&vm.join("disk/part"), 110)?;
    file(&root.join("mixed/top"), 70)?;
    file(&root.join("mixed/small/data"), 10)?;
    file(&root.join("other"), 50)?;
    file(&work.join("small/files"), 20)?;
    let mut desktop = indexed(&home, std::slice::from_ref(&root), &[])?;
    let cl = &desktop.client;
    let report = call(cl, LARGEST, json!({"metric":"logical"}))?;
    let rows = report["items"].as_array().unwrap();
    assert_eq!(rows.len(), 4, "{report}");
    assert_eq!(rows[0]["path"], json!(project));
    assert_eq!(rows[0]["boundary"], "project");
    assert_eq!(rows[1]["path"], json!(vm));
    assert_eq!(rows[1]["boundary"], "package");
    assert_eq!(rows[2]["path"], json!(root.join("mixed")));
    assert_eq!(report["summary"]["covered"]["logical_bytes"], 330);
    assert_eq!(report["summary"]["other"]["logical_bytes"], 50);
    for a in rows {
        for b in rows {
            if a != b {
                assert!(
                    !Path::new(a["path"].as_str().unwrap())
                        .starts_with(b["path"].as_str().unwrap())
                );
            }
        }
    }
    let page = call(
        cl,
        LARGEST,
        json!({"metric":"logical","offset":1,"limit":2,"snapshot":report["snapshot"]}),
    )?;
    assert_eq!(page["items"], json!(&rows[1..3]));
    assert!(
        call(
            cl,
            LARGEST,
            json!({"metric":"allocated","snapshot":report["snapshot"]})
        )
        .is_err()
    );
    let top = call(cl, LARGEST, json!({"metric":"logical","max_depth":1}))?;
    assert_eq!(top["total"], 2);
    let deep = call(cl, LARGEST, json!({"folder":project,"max_depth":1}))?;
    assert_eq!(deep["items"][0]["path"], json!(project.join("output")));
    {
        let c = desktop.engine.catalog.read().unwrap();
        desktop.client.access.folder =
            Some(authorize_folder(&c, c.volumes.keys().copied(), &work)?);
    }
    assert_eq!(call(&desktop.client, LARGEST, json!({}))?["total"], 2);
    for tool in [LARGEST, DEVELOPMENT] {
        assert!(call(&desktop.client, tool, json!({"folder":root})).is_err());
        let entries = schema::definitions(&desktop.client.access);
        let spec = entries.iter().find(|t| t.name == tool).unwrap();
        let token = Arc::new(Generation::default());
        token.next();
        assert!(
            desktop
                .client
                .execute(spec.tool, &spec.validate(json!({}))?, &token)
                .is_err()
        );
    }
    desktop.shutdown()
}

fn cargo_profile(path: &Path, len: usize) -> Result<()> {
    file(&path.join(".cargo-lock"), 0)?;
    fs::create_dir_all(path.join(".fingerprint"))?;
    file(&path.join("deps/obj.o"), len)
}

#[test]
fn wide_project_tree_keeps_ownership_group_totals_and_page_order() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path().canonicalize()?;
    let root = home.join("projects");
    let count = 137;
    for n in 0..count {
        let project = root.join(format!("app-{n:03}"));
        file(&project.join("Cargo.toml"), 1)?;
        file(&project.join("src/lib.rs"), 3)?;
        cargo_profile(&project.join("custom/debug"), 100)?;
        cargo_profile(&project.join("custom/release"), 20)?;
    }
    let desktop = indexed(&home, &[root], &[])?;
    let cl = &desktop.client;
    let first = call(cl, DEVELOPMENT, json!({"metric":"logical","limit":100}))?;
    assert_eq!(first["total"], 2 * count);
    let page = call(
        cl,
        DEVELOPMENT,
        json!({"metric":"logical","limit":100,"offset":100,"snapshot":first["snapshot"]}),
    )?;
    let prefix = call(cl, DEVELOPMENT, json!({"metric":"logical","limit":200}))?;
    let all = prefix["items"].as_array().unwrap();
    assert_eq!(&all[..100], first["items"].as_array().unwrap());
    assert_eq!(&all[100..], page["items"].as_array().unwrap());
    for row in all {
        assert!(row["project_input_modified_unix"].is_i64());
        assert!(row["latest_modified_unix"].is_i64());
        let path = Path::new(row["path"].as_str().unwrap());
        assert_eq!(
            path.ancestors().nth(2).unwrap(),
            Path::new(row["project"].as_str().unwrap())
        );
    }
    for (by, expected) in [("project", count), ("category", 1)] {
        let args = json!({"metric":"logical","group_by":by,"limit":200});
        let grouped = call(cl, DEVELOPMENT, args)?;
        assert_eq!(grouped["total"], expected);
        assert_eq!(grouped["summary"], first["summary"]);
        let recent = call(
            cl,
            DEVELOPMENT,
            json!({"metric":"logical","group_by":by,"inactive_days":1}),
        )?;
        assert_eq!(recent["total"], 0);
    }
    desktop.shutdown()
}

#[test]
fn project_evidence_survives_renamed_outputs_and_prunes_nested_dependencies() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path().canonicalize()?;
    let root = home.join("scope");
    let cargo = root.join("rust");
    let web = root.join("web");
    let python = root.join("python");
    file(&cargo.join("Cargo.toml"), 64)?;
    file(&cargo.join("src/lib.rs"), 32)?;
    cargo_profile(&cargo.join("custom/debug"), 100)?;
    cargo_profile(&cargo.join("custom/release"), 80)?;
    file(&cargo.join("target/notes.txt"), 900)?;
    file(&cargo.join("build/document.pdf"), 500)?;
    file(&web.join("package.json"), 30)?;
    file(&web.join("node_modules/.package-lock.json"), 2)?;
    file(&web.join("node_modules/@org/pkg/package.json"), 8)?;
    cargo_profile(&web.join("node_modules/@org/pkg/target/debug"), 20)?;
    file(&web.join("node_modules-fake/index.js"), 60)?;
    file(&python.join("pyproject.toml"), 3)?;
    file(&python.join("env-custom/pyvenv.cfg"), 9)?;
    file(&python.join("env-custom/bin/activate"), 4)?;
    file(
        &python.join("env-custom/lib/python3.14/site-packages/pkg.py"),
        4,
    )?;
    file(&root.join("unrelated/target/.cargo-lock"), 100)?;
    file(&root.join("unrelated/node_modules/readme"), 200)?;
    file(&root.join("unrelated/.venv/pyvenv.cfg"), 20)?;
    symlink(cargo.join("custom/debug"), root.join("linked"))?;
    let desktop = indexed(&home, std::slice::from_ref(&root), &[])?;
    let client = &desktop.client;
    let report = call(client, DEVELOPMENT, json!({"metric":"logical"}))?;
    assert_eq!(report["total"], 4, "{report}");
    assert_eq!(report["summary"]["covered"]["logical_bytes"], 227);
    assert_eq!(report["items"][0]["project"], json!(cargo));
    assert_eq!(report["items"][0]["toolchain"], "cargo");
    assert_eq!(report["items"][2]["toolchain"], "npm");
    assert_eq!(report["items"][3]["category"], "environment");
    let grouped = call(
        client,
        DEVELOPMENT,
        json!({"metric":"logical","group_by":"project"}),
    )?;
    assert_eq!(grouped["total"], 3);
    assert_eq!(grouped["items"][0]["artifact_folders"], 2);
    assert_eq!(grouped["items"][0]["logical_bytes"], 180);
    let kind = call(
        client,
        DEVELOPMENT,
        json!({"category":"dependencies","group_by":"category"}),
    )?;
    assert_eq!(kind["items"][0]["logical_bytes"], 30);
    let filtered = call(
        client,
        DEVELOPMENT,
        json!({"toolchain":"cargo","profile":"debug"}),
    )?;
    assert_eq!(filtered["total"], 1);
    assert_eq!(
        filtered["items"][0]["path"],
        json!(cargo.join("custom/debug"))
    );
    assert_eq!(
        call(client, DEVELOPMENT, json!({"inactive_days":1}))?["total"],
        0
    );
    let scoped = call(client, DEVELOPMENT, json!({"folder":cargo.join("custom")}))?;
    assert_eq!(scoped["items"][0]["project"], Value::Null);
    assert_eq!(scoped["total"], 2);
    desktop.shutdown()
}

#[test]
fn tree_timestamp_tracks_deep_writes_and_ignores_output_modifications_for_project_inputs()
-> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let temp = tempfile::tempdir()?;
    let home = temp.path().canonicalize()?;
    let root = home.join("project");
    let profile = root.join("target/debug");
    cargo_profile(&profile, 64)?;
    file(&root.join("Cargo.toml"), 1)?;
    let old = SystemTime::now() - chrono::Duration::days(180).to_std()?;
    for p in [
        root.join("Cargo.toml"),
        profile.join(".cargo-lock"),
        profile.join(".fingerprint"),
        profile.join("deps"),
        profile.clone(),
    ] {
        fs::File::open(p)?.set_modified(old)?;
    }
    let actual = profile.join("deps/obj.o").metadata()?.mtime();
    let desktop = indexed(&home, std::slice::from_ref(&root), &[])?;
    let report = call(&desktop.client, DEVELOPMENT, json!({}))?;
    let first = &report["items"][0];
    assert_eq!(first["latest_modified_unix"], actual);
    assert_eq!(
        first["project_input_modified_unix"],
        root.join("Cargo.toml").metadata()?.mtime()
    );
    assert_eq!(
        call(&desktop.client, DEVELOPMENT, json!({"inactive_days":30}))?["total"],
        0
    );
    desktop.shutdown()
}
