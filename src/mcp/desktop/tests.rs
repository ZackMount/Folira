use super::{
    Backend, Configuration, Connection, Desktop, HANDSHAKE, Host, Permissions, Root, Settings,
    TOKEN, View, address,
};
use crate::{
    engine::{Engine, Notice},
    mcp::{Action, DesktopAccess, IndexPhase, Reply},
};
use anyhow::{Result, bail};
use crossbeam_channel::bounded;
use fs_index::VolumeId;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::Path,
    time::Duration,
};

fn config(access: Permissions) -> Result<(Connection, String)> {
    let (grant, config) = Connection::issue(access, Configuration::Json)?;
    let spec = &serde_json::from_str::<Value>(&config)?["mcpServers"]["folira"];
    assert_eq!(spec["args"], json!(["--mcp"]));
    let token = spec["env"][TOKEN].as_str().unwrap().to_string();
    assert!(!serde_json::to_string(&grant)?.contains(&token));
    Ok((grant, token))
}

fn paired(home: &Path, secret: &str) -> Result<BufReader<UnixStream>> {
    let key = blake3::Hash::from_hex(secret)?;
    let stream = crate::mcp::launch::connect(home, key.as_bytes())?;
    stream.set_read_timeout(Some(HANDSHAKE))?;
    Ok(BufReader::new(stream))
}

fn request(
    stream: &mut BufReader<UnixStream>,
    id: u32,
    method: &str,
    params: &Value,
) -> Result<()> {
    let mut params = params.clone();
    params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}});
    writeln!(
        stream.get_mut(),
        "{}",
        json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
    )?;
    Ok(())
}
fn response(stream: &mut BufReader<UnixStream>) -> Result<Value> {
    let mut line = String::new();
    stream.read_line(&mut line)?;
    Ok(serde_json::from_str(&line)?)
}

fn indexed(home: &Path, root: &Path, id: VolumeId) -> Result<Engine> {
    let _registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
    fs::create_dir(root)?;
    fs::write(root.join("test.txt"), "some data")?;
    let mut engine = Engine::new(&egui::Context::default(), home, vec![root.to_owned()])?;
    engine.panels(false, false, false)?;
    engine.load(id, fs_macos::volumes::inspect(root)?, true)?;
    loop {
        match engine.notices.recv_timeout(Duration::from_secs(10))? {
            Notice::Loaded(..) => break,
            Notice::Failed(_, failure) => bail!(failure.detail),
            Notice::Error(error) => bail!(error),
            Notice::Mounts(_) => (),
        }
    }
    Ok(engine)
}

#[test]
fn desktop_auth_scopes_and_revocation_close_only_the_right_connection() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let root = home.canonicalize()?.join("authorized");
    let id = VolumeId(0);
    let mut engine = indexed(home, &root, id)?;
    let (one, token) = config(Permissions::default())?;
    let (two, other) = config(Permissions {
        desktop: DesktopAccess {
            show: true,
            ..Default::default()
        },
        ..Permissions::default()
    })?;
    assert_ne!(token, other);
    let mut settings = Settings {
        enabled: true,
        connections: vec![one, two],
    };
    let (queue, requests) = bounded(4);
    let view = View {
        roots: vec![Root {
            id,
            mount: fs_macos::volumes::inspect(&root)?,
            progress: None,
            failure: None,
        }],
        ..View::default()
    };
    let backend = Backend::new(
        &engine,
        view,
        Desktop {
            queue,
            ctx: egui::Context::default(),
        },
    );
    let host = Host::bind(home, backend, requests, &settings)?;
    let path = fs::read_to_string(address(home))?;
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(Path::new(&path).parent().unwrap())?
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert!(paired(home, &"0".repeat(64)).is_err());
    let mut a = paired(home, &token)?;
    let mut b = paired(home, &other)?;
    request(
        &mut a,
        1,
        "tools/call",
        &json!({"name":"folira_search","arguments":{"query":"test.txt"}}),
    )?;
    let row = response(&mut a)?;
    assert_eq!(row["result"]["structuredContent"]["total"], 1, "{row}");
    request(
        &mut a,
        2,
        "tools/call",
        &json!({"name":"folira_show_search"}),
    )?;
    assert_eq!(response(&mut a)?["error"]["code"], -32602);
    request(
        &mut b,
        3,
        "tools/call",
        &json!({"name":"folira_show_search","arguments":{"query":"ext:txt"}}),
    )?;
    let pending = host.requests.recv_timeout(HANDSHAKE)?;
    host.validate(&pending)?;
    assert!(matches!(pending.action, Action::Show(state) if state.text=="ext:txt"));
    pending
        .reply
        .send(Ok(crate::mcp::Reply::Applied))
        .expect("MCP action response");
    assert_eq!(
        response(&mut b)?["result"]["structuredContent"]["applied"],
        true
    );
    check_live_edits(&host, &mut settings, &mut a, &token)?;
    let mut a = paired(home, &token)?;
    settings.connections.remove(0);
    host.connections(&settings);
    assert_eq!(a.read(&mut [0])?, 0);
    assert!(paired(home, &token).is_err());
    request(&mut b, 4, "tools/call", &json!({"name":"folira_status"}))?;
    assert_eq!(
        response(&mut b)?["result"]["structuredContent"]["mode"],
        "desktop"
    );
    drop(host);
    assert_eq!(b.read(&mut [0])?, 0);
    assert!(!address(home).try_exists()?);
    assert!(!Path::new(&path).try_exists()?);
    engine.shutdown()
}

#[test]
fn paused_desktop_rechecks_access_on_demand_without_reconnecting() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let root = home.canonicalize()?.join("authorized");
    let id = VolumeId(0);
    let mut engine = indexed(home, &root, id)?;
    let (grant, token) = config(Permissions::default())?;
    let settings = Settings {
        enabled: true,
        connections: vec![grant],
    };
    let (queue, requests) = bounded(1);
    let backend = Backend::new(
        &engine,
        View {
            paused: true,
            ..View::default()
        },
        Desktop {
            queue,
            ctx: egui::Context::default(),
        },
    );
    backend.phase.send_replace(IndexPhase::Paused);
    let host = Host::bind(home, backend, requests, &settings)?;
    let mut client = paired(home, &token)?;
    request(
        &mut client,
        1,
        "tools/call",
        &json!({"name":"folira_status"}),
    )?;
    let pending = host.requests.recv_timeout(HANDSHAKE)?;
    host.validate(&pending)?;
    assert!(matches!(pending.action, Action::CheckAccess));
    pending
        .reply
        .send(Ok(Reply::Applied))
        .expect("access check");
    let status = response(&mut client)?;
    assert_eq!(
        status["result"]["structuredContent"]["index_state"],
        "paused"
    );

    request(
        &mut client,
        2,
        "tools/call",
        &json!({"name":"folira_search","arguments":{"query":"test.txt"}}),
    )?;
    let pending = host.requests.recv_timeout(HANDSHAKE)?;
    host.validate(&pending)?;
    assert!(matches!(pending.action, Action::CheckAccess));
    host.backend.view.write().expect("MCP view").paused = false;
    host.backend.phase.send_replace(IndexPhase::Discovering);
    pending
        .reply
        .send(Ok(Reply::Applied))
        .expect("access check");
    host.backend
        .view
        .write()
        .expect("MCP view")
        .roots
        .push(Root {
            id,
            mount: fs_macos::volumes::inspect(&root)?,
            progress: None,
            failure: None,
        });
    host.backend.phase.send_replace(IndexPhase::Ready);
    let result = response(&mut client)?;
    assert_eq!(
        result["result"]["structuredContent"]["total"], 1,
        "{result}"
    );
    request(
        &mut client,
        3,
        "tools/call",
        &json!({"name":"folira_status"}),
    )?;
    let ready = response(&mut client)?;
    assert_eq!(ready["result"]["structuredContent"]["index_state"], "ready");
    assert!(host.requests.is_empty());
    drop(host);
    engine.shutdown()
}

#[test]
fn codex_config_has_a_unique_key_and_plain_arguments() -> Result<()> {
    let (grant, config) = Connection::issue(Permissions::default(), Configuration::Codex)?;
    assert!(config.contains("[mcp_servers.folira.env]"));
    assert!(config.contains("args = [\"--mcp\"]"));
    assert!(!config.contains(&grant.digest));
    let secret = config
        .lines()
        .find_map(|s| s.strip_prefix("FOLIRA_MCP_TOKEN = "))
        .unwrap();
    let key = blake3::Hash::from_hex(serde_json::from_str::<String>(secret)?)?;
    assert!(grant.matches(&super::fingerprint(&grant.access, key.as_bytes())?));
    let mut modified = grant;
    modified.access.content = true;
    assert!(super::identify(&[modified], key.as_bytes())?.is_none());
    Ok(())
}

#[test]
fn concurrent_cold_connections_replace_stale_address_and_reuse_one_desktop() -> Result<()> {
    use std::sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    let temp = tempfile::tempdir()?;
    let home = temp.path();
    let dir = address(home).parent().unwrap().to_owned();
    fs::create_dir_all(&dir)?;
    fs::write(
        address(home),
        home.join("stale").as_os_str().as_encoded_bytes(),
    )?;
    let (grant, secret) = config(Permissions::default())?;
    let key = blake3::Hash::from_hex(secret)?;
    let settings = Settings {
        enabled: true,
        connections: vec![grant],
    };
    fs::write(
        dir.join("preferences.json"),
        serde_json::to_vec(&json!({"mcp":settings}))?,
    )?;
    let engine = Engine::new(&egui::Context::default(), home, vec![home.to_owned()])?;
    let (queue, requests) = bounded(1);
    let backend = Backend::new(
        &engine,
        View::default(),
        Desktop {
            queue,
            ctx: egui::Context::default(),
        },
    );
    let server = Mutex::new(None);
    let count = AtomicUsize::new(0);
    let start = Arc::new(Barrier::new(8));
    std::thread::scope(|threads| -> Result<()> {
        let mut clients = Vec::new();
        for _ in 0..8 {
            clients.push(threads.spawn(|| -> Result<()> {
                start.wait();
                let stream = crate::mcp::launch::connect_with(home, key.as_bytes(), || {
                    count.fetch_add(1, Ordering::SeqCst);
                    let host = Host::bind(home, backend.clone(), requests.clone(), &settings)?;
                    *server.lock().unwrap() = Some(host);
                    Ok(())
                })?;
                stream.set_read_timeout(Some(HANDSHAKE))?;
                let mut stream = BufReader::new(stream);
                request(&mut stream, 0, "server/discover", &json!({}))?;
                assert_eq!(response(&mut stream)?["result"]["cacheScope"], "private");
                Ok(())
            }));
        }
        for client in clients {
            client.join().expect("MCP client")?;
        }
        Ok(())
    })?;
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let socket =
        crate::mcp::launch::connect_with(home, key.as_bytes(), || panic!("duplicate desktop"))?;
    drop(socket);
    drop(server);
    assert!(!address(home).try_exists()?);
    let first = crate::mcp::claim_desktop(home)?.unwrap();
    assert!(crate::mcp::claim_desktop(home)?.is_none());
    drop(first);
    assert!(crate::mcp::claim_desktop(home)?.is_some());
    Ok(())
}

fn check_live_edits(
    host: &Host,
    settings: &mut Settings,
    a: &mut BufReader<UnixStream>,
    token: &str,
) -> Result<()> {
    // Renaming keeps the active session. A changed scope invalidates only
    // that session and the same client can reconnect with the new policy.
    let mut change = super::Assignment::from_connection(&settings.connections[0]);
    change.name = "Renamed".to_owned();
    let new = settings.connections[0].updated(change, None)?.unwrap();
    assert_eq!(settings.connections[0].id(), new.id());
    settings.connections[0] = new;
    host.connections(settings);
    request(a, 5, "tools/call", &json!({"name":"folira_status"}))?;
    assert_eq!(
        response(a)?["result"]["structuredContent"]["mode"],
        "desktop"
    );
    let mut change = super::Assignment::from_connection(&settings.connections[0]);
    change.access.events = true;
    let key = blake3::Hash::from_hex(token)?;
    settings.connections[0] = settings.connections[0]
        .updated(change, Some(key.as_bytes()))?
        .unwrap();
    host.connections(settings);
    assert_eq!(a.read(&mut [0])?, 0);
    Ok(())
}
