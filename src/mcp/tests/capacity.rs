use super::{Fixture, call, indexed, modern};
use crate::mcp::protocol::{Incoming, Protocol};
use anyhow::Result;
use fs_macos::volumes;
use fs_query::executor::Generation;
use serde_json::{Value, json};
use std::{fs, sync::Arc};

#[test]
fn status_tool_and_resource_ignore_stale_desktop_capacity() -> Result<()> {
    let f = Fixture::new()?;
    let client = f.client();
    let actual = volumes::inspect(&f.root)?;
    let mut protocol = Protocol::new(client.access.clone());
    let mut tool = modern(1, "tools/call");
    tool["params"]["name"] = "folira_status".into();
    let mut resource = modern(2, "resources/read");
    resource["params"]["uri"] = "folira://index/status".into();
    for packet in [tool, resource] {
        {
            let mut view = client.backend.view.write().unwrap();
            let cached = &mut view.roots[0].mount;
            cached.total = 1;
            cached.available = 1;
            cached.read_only = !actual.read_only;
        }
        let Incoming::Run(request) = protocol.receive(&packet) else {
            panic!("expected a live status request");
        };
        let result = client.execute(
            request.tool,
            &request.args,
            &Arc::new(Generation::default()),
        )?;
        let reply = request.request.success(&result);
        let status = if packet["method"] == "resources/read" {
            serde_json::from_str::<Value>(reply["result"]["contents"][0]["text"].as_str().unwrap())?
        } else {
            reply["result"]["structuredContent"].clone()
        };
        let volume = &status["roots"][0]["volume"];
        assert_eq!(volume["capacity_bytes"], actual.total);
        assert_eq!(volume["filesystem"], actual.fs_type);
        assert_eq!(volume["read_only"], actual.read_only);
        // Free blocks can change between two real statfs calls.
        let free = volume["available_bytes"].as_u64().unwrap();
        assert_ne!(free, 1);
        assert!(free <= actual.total);
        assert_eq!(
            client.backend.view.read().unwrap().roots[0].mount.available,
            1
        );
    }
    f.server.shutdown()
}

#[test]
fn missing_and_replaced_volumes_cannot_report_cached_or_parent_capacity() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path().canonicalize()?;
    let paths = [
        home.join("live"),
        home.join("unmounted"),
        home.join("changed"),
    ];
    for path in &paths {
        fs::create_dir(path)?;
    }
    let desktop = indexed(&home, &paths, &[])?;
    {
        let mut view = desktop.client.backend.view.write().unwrap();
        view.roots[1].mount.path = home.join("missing");
        view.roots[2].mount.device ^= 1;
    }
    let status = call(&desktop.client, "folira_status", json!({}))?;
    assert_eq!(status["ready"], true);
    assert_eq!(status["incomplete"], true);
    assert!(status["roots"][0]["volume"]["available_bytes"].is_u64());
    for i in [1, 2] {
        let volume = &status["roots"][i]["volume"];
        assert_eq!(volume["error"], "Unavailable");
        assert!(volume["capacity_bytes"].is_null());
        assert!(volume["available_bytes"].is_null());
    }
    desktop.shutdown()
}
