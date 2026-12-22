use super::{
    Backend, Client, Desktop, DesktopAccess, Permissions, Root, VERSION, View, authorize_folder,
    protocol::{Incoming, Protocol},
    runtime, schema, session,
};
use anyhow::{Context, Result};
use fs_query::executor::Generation;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

struct TestDesktop {
    engine: crate::engine::Engine,
    client: Client,
}
impl TestDesktop {
    fn shutdown(mut self) -> Result<()> {
        self.engine.shutdown()
    }
}

fn indexed(home: &Path, roots: &[PathBuf], excluded: &[PathBuf]) -> Result<TestDesktop> {
    use crate::engine::{Engine, Notice};
    let _registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
    let ctx = egui::Context::default();
    let mut engine = Engine::new(&ctx, home, roots.to_vec())?;
    engine.panels(false, false, false)?;
    engine.set_exclusions(excluded);
    let mut view = View::default();
    for (n, root) in roots.iter().enumerate() {
        let id = fs_index::VolumeId(n as u16);
        let mount = fs_macos::volumes::inspect(root)?;
        engine.load(id, mount.clone(), true)?;
        loop {
            match engine.notices.recv_timeout(Duration::from_secs(15))? {
                Notice::Loaded(volume, _) => {
                    assert_eq!(volume, id);
                    break;
                }
                Notice::Failed(_, e) => anyhow::bail!(e.detail),
                Notice::Error(e) => anyhow::bail!(e),
                Notice::Mounts(_) => (),
            }
        }
        view.roots.push(Root {
            id,
            mount,
            progress: None,
            failure: None,
        });
    }
    let (queue, _requests) = crossbeam_channel::bounded(1);
    let backend = Backend::new(&engine, view, Desktop { queue, ctx });
    let client = Client {
        backend,
        grant: blake3::hash(b"test"),
        access: Permissions {
            content: true,
            events: true,
            ..Permissions::default()
        },
    };
    Ok(TestDesktop { engine, client })
}

fn call(client: &Client, tool: &str, params: Value) -> Result<Value> {
    let tools = schema::definitions(&client.access);
    let entry = tools
        .iter()
        .find(|t| t.name == tool)
        .context("tool unavailable")?;
    let args = entry.validate(params)?;
    client.execute(entry.tool, &args, &Arc::new(Generation::default()))
}

struct Fixture {
    _home: tempfile::TempDir,
    root: PathBuf,
    docs: PathBuf,
    inner: PathBuf,
    file: PathBuf,
    outside: PathBuf,
    server: TestDesktop,
}

impl Fixture {
    fn new() -> Result<Self> {
        let home = tempfile::tempdir()?;
        let root = home.path().canonicalize()?.join("root");
        let docs = root.join("文档");
        let inner = docs.join("sub");
        fs::create_dir_all(&inner)?;
        let file = docs.join("report.csv");
        fs::write(&file, "你好,one")?;
        fs::write(inner.join("report.csv"), "double")?;
        fs::write(inner.join("no-ext"), "")?;
        let outside = root.join("secret.txt");
        fs::write(&outside, b"private")?;
        let excluded = root.join("private");
        fs::create_dir(&excluded)?;
        fs::write(excluded.join("invisible.txt"), "private")?;
        let server = indexed(home.path(), std::slice::from_ref(&root), &[excluded])?;
        Ok(Self {
            _home: home,
            root,
            docs,
            inner,
            file,
            outside,
            server,
        })
    }

    fn client(&self) -> &Client {
        &self.server.client
    }

    fn restrict(&self, path: &Path) -> Result<Client> {
        let mut client = self.client().clone();
        let index = self.client().index()?;
        client.access.folder = Some(authorize_folder(
            &index.catalog,
            index.enabled.iter().copied(),
            path,
        )?);
        Ok(client)
    }
}

#[test]
fn scoped_pages_and_totals_match_the_desktop() -> Result<()> {
    let f = Fixture::new()?;
    let cl = f.client();
    let hits = call(
        cl,
        "folira_search",
        json!({"query":"file: dup:name","folder":f.docs,"limit":1}),
    )?;
    assert_eq!(hits["total"], 2);
    assert_eq!(hits["next_offset"], 1);
    let page = call(
        cl,
        "folira_search",
        json!({"query":"file: dup:name","folder":f.docs,
        "limit":1,"snapshot":hits["snapshot"],"offset":1}),
    )?;
    assert_eq!(page["next_offset"], Value::Null);
    assert_ne!(hits["items"][0]["path"], page["items"][0]["path"]);
    assert!(
        call(
            cl,
            "folira_search",
            json!({"query":"file:","snapshot":hits["snapshot"]})
        )
        .is_err()
    );
    let direct = call(
        cl,
        "folira_list_directory",
        json!({"path":f.docs,"sort":"name"}),
    )?;
    assert_eq!(direct["total"], 2);
    let children = call(
        cl,
        "folira_search",
        json!({"folder":f.docs,"recursive":false,"sort":"name"}),
    )?;
    assert_eq!(direct["items"], children["items"]);
    let stats = call(cl, "folira_space", json!({"folder":f.docs}))?;
    assert_eq!(stats["direct"]["files"], 3);
    assert_eq!(stats["direct"]["logical_bytes"], 16);
    assert_eq!(stats["covered"], stats["direct"]);
    let tree = call(
        cl,
        "folira_inspect",
        json!({"paths":[f.docs,f.file,f.inner,f.docs]}),
    )?;
    assert_eq!(tree["summary"]["covered"], stats["covered"]);
    assert_eq!(tree["summary"]["matched"], 3);
    let extensions = call(
        cl,
        "folira_extensions",
        json!({"folder":f.docs,"by":"files"}),
    )?;
    assert_eq!(extensions["items"][0]["extension"], "csv");
    assert_eq!(extensions["items"][0]["files"], 2);
    assert_eq!(extensions["items"][1]["extension"], "");
    let directories = call(cl, "folira_space", json!({"folder":f.root,"kind":"folder"}))?;
    assert_eq!(directories["direct"]["files"], 0);
    assert_eq!(directories["covered"], stats["covered"]);
    let filters = call(cl, "folira_filters", json!({}))?;
    assert_eq!(filters["total"], 13);
    let data = call(
        cl,
        "folira_export",
        json!({"extension":"CSV","format":"csv"}),
    )?;
    assert_eq!(data["csv"].as_str().unwrap().lines().count(), 3);
    assert_eq!(
        call(cl, "folira_search", json!({"extension":""}))?["total"],
        1
    );
    assert_eq!(
        call(cl, "folira_search", json!({"query":"invisible"}))?["total"],
        0
    );
    f.server.shutdown()
}

#[test]
fn grant_never_widens_or_falls_back_to_all() -> Result<()> {
    let f = Fixture::new()?;
    let cl = f.restrict(&f.docs)?;
    let status = call(&cl, "folira_status", json!({}))?;
    assert_eq!(status["roots"].as_array().unwrap().len(), 1);
    assert_eq!(status["roots"][0]["path"], json!(f.docs));
    assert_eq!(status["roots"][0]["files"], 3);
    assert!(status["roots"][0].get("volume").is_none());
    assert_eq!(
        call(&cl, "folira_search", json!({"query":"secret"}))?["total"],
        0
    );
    for (tool, args) in [
        ("folira_search", json!({"folder":f.root})),
        ("folira_search", json!({"roots":[f.root]})),
        ("folira_search", json!({"folder":f.docs.join("../")})),
        ("folira_search", json!({"folder":f.docs.join("absent")})),
        ("folira_inspect", json!({"paths":[f.file,f.outside]})),
        ("folira_read_file", json!({"path":f.outside})),
        ("folira_list_directory", json!({"path":f.file})),
        (
            "folira_compare_files",
            json!({"left":f.file,"right":f.outside}),
        ),
        ("folira_search", json!({"current":true})),
        ("folira_read_file", json!({"path":f.file,"unexpected":1})),
        ("folira_search", json!({"query":"size:>"})),
        ("folira_search", json!({"limit":0})),
        ("folira_search", json!({"limit":201})),
    ] {
        assert!(call(&cl, tool, args.clone()).is_err(), "{tool} {args}");
    }
    assert_eq!(
        call(
            &cl,
            "folira_search",
            json!({"kind":"file","folder":f.inner})
        )?["total"],
        2
    );
    let backend = &cl.backend;
    backend.view.write().expect("view").roots.clear();
    assert!(call(&cl, "folira_search", json!({})).is_err());
    f.server.shutdown()
}

#[test]
fn local_content_utf8_symlinks_hardlinks_and_replacement() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?.join("read");
    fs::create_dir(&root)?;
    let file = root.join("hello");
    let link = root.join("hardlink");
    let alias = root.join("alias");
    let raw = root.join("binary");
    let different = root.join("other");
    fs::write(&file, "你好x")?;
    fs::write(&different, "你好y")?;
    fs::write(&raw, [0, 0xff, 0x7f])?;
    fs::hard_link(&file, &link)?;
    symlink(&file, &alias)?;
    let local = indexed(tmp.path(), std::slice::from_ref(&root), &[])?;
    let cl = &local.client;
    let first = call(cl, "folira_read_file", json!({"path":file,"max_bytes":4}))?;
    assert_eq!(first["data"], "你");
    assert_eq!(first["next_offset"], 3);
    assert_eq!(
        call(cl, "folira_read_file", json!({"path":file,"offset":3}))?["data"],
        "好x"
    );
    assert!(call(cl, "folira_read_file", json!({"path":file,"offset":1})).is_err());
    assert!(call(cl, "folira_read_file", json!({"path":raw})).is_err());
    assert_eq!(
        call(
            cl,
            "folira_read_file",
            json!({"path":raw,"format":"base64"})
        )?["data"],
        "AP9/"
    );
    assert_eq!(
        call(cl, "folira_hash_file", json!({"path":file}))?["digest"],
        blake3::hash("你好x".as_bytes()).to_hex().as_str()
    );
    assert!(call(cl, "folira_read_file", json!({"path":alias})).is_err());
    assert_eq!(
        call(
            cl,
            "folira_compare_files",
            json!({"left":file,"right":link})
        )?["same_file"],
        true
    );
    assert_eq!(
        call(
            cl,
            "folira_compare_files",
            json!({"left":file,"right":different})
        )?["equal"],
        false
    );
    let selection = call(cl, "folira_inspect", json!({"paths":[file,link]}))?;
    assert_eq!(selection["summary"]["direct"]["logical_bytes"], 14);
    assert_eq!(
        selection["summary"]["direct"]["allocated_bytes"],
        std::os::unix::fs::MetadataExt::blocks(&file.metadata()?) * 512
    );
    fs::rename(&file, root.join("moved"))?;
    symlink(&different, &file)?;
    assert!(call(cl, "folira_hash_file", json!({"path":file})).is_err());
    local.shutdown()
}

fn reply(p: &mut Protocol, packet: &Value) -> Value {
    let Incoming::Reply(reply) = p.receive(packet) else {
        panic!("expected response to {packet}")
    };
    reply
}
fn modern(id: u32, method: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":{"_meta":{
        "io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}
    }}})
}

#[test]
fn modern_cache_hints_cover_discovery_lists_and_both_resource_paths() {
    let mut p = Protocol::new(Permissions::default());
    let check = |reply: Value| {
        assert_eq!(reply["result"]["ttlMs"], 0);
        assert_eq!(reply["result"]["cacheScope"], "private");
    };
    for method in [
        "server/discover",
        "tools/list",
        "prompts/list",
        "resources/list",
        "resources/templates/list",
    ] {
        check(reply(&mut p, &modern(0, method)));
    }
    let mut resource = modern(1, "resources/read");
    resource["params"]["uri"] = "folira://reference/search".into();
    check(reply(&mut p, &resource));
    resource["params"]["uri"] = "folira://index/status".into();
    let Incoming::Run(call) = p.receive(&resource) else {
        panic!("expected live status")
    };
    check(call.request.success(&json!({"ready":true})));
    let mut tool = modern(2, "tools/call");
    tool["params"]["name"] = "folira_status".into();
    let Incoming::Run(call) = p.receive(&tool) else {
        panic!("expected status tool")
    };
    assert!(
        call.request.success(&json!({}))["result"]
            .get("ttlMs")
            .is_none()
    );
}

#[test]
fn modern_discovery_and_legacy_handshake_have_distinct_rules() {
    let mut p = Protocol::new(Permissions::default());
    let first = reply(&mut p, &modern(1, "server/discover"));
    assert_eq!(first["result"]["resultType"], "complete");
    assert_eq!(
        first["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["version"],
        VERSION
    );
    let mut wrong = modern(2, "tools/list");
    wrong["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"] = "2030-01-01".into();
    assert_eq!(reply(&mut p, &wrong)["error"]["code"], -32022);
    assert_eq!(
        reply(
            &mut p,
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/list"})
        )["error"]["code"],
        -32602
    );
    for version in [
        "2024-11-05",
        "2025-03-26",
        "2025-06-18",
        "2025-11-25",
        "unknown",
    ] {
        let mut legacy = Protocol::new(Permissions::default());
        let init = reply(
            &mut legacy,
            &json!({"jsonrpc":"2.0","id":"hello","method":"initialize","params":{
                "protocolVersion":version, "capabilities":{},"clientInfo":{"name":"test","version":"1"}
            }}),
        );
        assert_eq!(init["id"], "hello");
        assert_eq!(
            init["result"]["protocolVersion"],
            if version == "unknown" {
                "2025-11-25"
            } else {
                version
            }
        );
        assert!(matches!(
            legacy.receive(&json!({"jsonrpc":"2.0","method":"notifications/initialized"})),
            Incoming::Ignore
        ));
        let tools = reply(
            &mut legacy,
            &json!({"jsonrpc":"2.0","id":4,"method":"tools/list"}),
        );
        assert!(tools["result"].get("resultType").is_none());
        assert!(tools["result"].get("cacheScope").is_none());
        assert!(tools["result"].get("ttlMs").is_none());
        assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 13);
        let denied = reply(
            &mut legacy,
            &json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"folira_read_file","arguments":{"path":"/x"}}}),
        );
        assert_eq!(denied["error"]["code"], -32602);
    }
}

#[test]
fn metadata_only_and_full_catalogs_have_consistent_schemas() {
    let access = Permissions {
        content: true,
        events: true,
        desktop: DesktopAccess {
            library: true,
            show: true,
            save: true,
        },
        folder: None,
    };
    let mut p = Protocol::new(access);
    let list = reply(&mut p, &modern(1, "tools/list"));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 23);
    let mut names = std::collections::HashSet::new();
    for tool in tools {
        assert!(names.insert(tool["name"].as_str().unwrap()));
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        for arg in tool["inputSchema"]["required"].as_array().unwrap() {
            assert!(
                tool["inputSchema"]["properties"]
                    .get(arg.as_str().unwrap())
                    .is_some()
            );
        }
        let mutation = matches!(
            tool["name"].as_str(),
            Some("folira_show_search" | "folira_save_bookmark")
        );
        assert_eq!(tool["annotations"]["readOnlyHint"], !mutation);
    }
    for (method, field, count) in [
        ("resources/list", "resources", 3),
        ("prompts/list", "prompts", 4),
    ] {
        let listed = reply(&mut p, &modern(2, method));
        assert_eq!(listed["result"][field].as_array().unwrap().len(), count);
    }
    let mut file = modern(3, "resources/read");
    file["params"]["uri"] = "file:///etc/hosts".into();
    assert_eq!(reply(&mut p, &file)["error"]["code"], -32602);
}

#[test]
fn codex_catalog_discovery_reuses_the_desktop() -> Result<()> {
    let fixture = Fixture::new()?;
    let local = &fixture.server;
    let original = local.client.index()?.catalog.volumes[&fs_index::VolumeId(0)]
        .index()
        .revision()
        .0;
    runtime()?.block_on(async {
        let (wire, peer) = tokio::io::duplex(64 * 1024);
        let (reader, writer) = tokio::io::split(wire);
        let (input, mut output) = tokio::io::split(peer);
        let mut lines = BufReader::new(input).lines();
        let session = tokio::spawn(session::serve(local.client.clone(), reader, writer));
        for (i, method) in [
            "server/discover",
            "tools/list",
            "resources/list",
            "resources/templates/list",
            "tools/call",
        ]
        .into_iter()
        .enumerate()
        {
            let mut request = modern(i as u32, method);
            if method == "tools/call" {
                request["params"]["name"] = "folira_query_help".into();
            }
            output.write_all(format!("{request}\n").as_bytes()).await?;
            let response: Value = serde_json::from_str(&lines.next_line().await?.unwrap())?;
            assert_eq!(response["result"]["resultType"], "complete");
            assert!(Arc::ptr_eq(
                &local.client.backend.catalog,
                &local.engine.catalog
            ));
            assert_eq!(
                local.client.index()?.catalog.volumes[&fs_index::VolumeId(0)]
                    .index()
                    .revision()
                    .0,
                original
            );
        }
        output.shutdown().await?;
        session.await??;
        Ok::<_, anyhow::Error>(())
    })?;
    fixture.server.shutdown()
}

#[test]
fn malformed_frames_cancel_and_id_reuse() -> Result<()> {
    let f = Fixture::new()?;
    let client = f.client().clone();
    runtime()?.block_on(async {
        let (wire, peer) = tokio::io::duplex(256 * 1024);
        let (reader, writer) = tokio::io::split(wire);
        let (input, mut output) = tokio::io::split(peer);
        let mut lines = BufReader::new(input).lines();
        let blocker = client.backend.search.clone().acquire_owned().await?;
        let process = tokio::spawn(session::serve(client, reader, writer));
        output.write_all(&vec![b'x'; 70_000]).await?;
        output.write_all(b"\nnot json\nnull\n").await?;
        for code in [-32700, -32700, -32600] {
            let response: Value = serde_json::from_str(&lines.next_line().await?.unwrap())?;
            assert_eq!(response["error"]["code"], code);
        }
        let mut query = modern(4, "tools/call");
        query["params"]["name"] = "folira_search".into();
        query["params"]["_meta"]["progressToken"] = "search".into();
        for req in [
            query,
            json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":4}}),
            modern(4, "ping"),
        ] {
            output.write_all(format!("{req}\n").as_bytes()).await?;
        }
        let progress: Value = serde_json::from_str(&lines.next_line().await?.unwrap())?;
        assert_eq!(progress["method"], "notifications/progress");
        let pong: Value = serde_json::from_str(&lines.next_line().await?.unwrap())?;
        assert_eq!(pong["id"], 4);
        assert_eq!(pong["result"]["resultType"], "complete");
        drop(blocker);
        output.shutdown().await?;
        tokio::time::timeout(Duration::from_secs(2), process).await???;
        assert!(lines.next_line().await?.is_none());
        Ok::<_, anyhow::Error>(())
    })?;
    f.server.shutdown()
}

mod boundaries;

mod analysis;
mod capacity;
