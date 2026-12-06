#![forbid(unsafe_code)]
use fs_http::{AuthMode, Config, Server, SharedRoot, search_index};
use fs_index::{EntryFlags, EntryId, Metadata, Volume, VolumeId, VolumeIndex};
use std::{
    fs,
    io::{Cursor, Read, Write},
    net::TcpStream,
    os::unix::fs::{MetadataExt, symlink},
    path::Path,
    time::Duration,
};
use tempfile::TempDir;
fn config(path: &Path, auth: AuthMode, write: bool) -> Config {
    Config {
        bind: ([127, 0, 0, 1], 0).into(),
        auth,
        roots: vec![SharedRoot::new(1, "Public".into(), path, write, false).unwrap()],
        upload_enabled: true,
        max_upload_bytes: 16,
    }
}
fn start(dir: &TempDir, auth: AuthMode, write: bool) -> Server {
    Server::start(config(dir.path(), auth, write), |_, _| Err(fs_http::BUSY)).unwrap()
}
struct Reply {
    status: u16,
    headers: String,
    body: Vec<u8>,
}
fn request(server: &Server, method: &str, path: &str, headers: &str, data: &str) -> Reply {
    let mut sock = TcpStream::connect(server.address).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(sock,"{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{data}",server.address,data.len()).unwrap();
    let mut raw = vec![];
    sock.read_to_end(&mut raw).unwrap();
    let cut = raw.windows(4).position(|b| b == b"\r\n\r\n").unwrap();
    let headers = String::from_utf8(raw[..cut].to_vec()).unwrap();
    let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
    let mut payload = &raw[cut + 4..];
    let mut body = vec![];
    if headers.contains("transfer-encoding: chunked") && method != "HEAD" {
        loop {
            let end = payload.iter().position(|b| *b == 13).unwrap();
            let size =
                usize::from_str_radix(std::str::from_utf8(&payload[..end]).unwrap(), 16).unwrap();
            if size == 0 {
                break;
            }
            payload = &payload[end + 2..];
            body.extend_from_slice(&payload[..size]);
            payload = &payload[size + 2..];
        }
    } else {
        body.extend_from_slice(payload);
    }
    Reply {
        status,
        headers,
        body,
    }
}
fn get(s: &Server, path: &str, h: &str) -> Reply {
    request(s, "GET", path, h, "")
}
const ROOTS: &str = "/api/roots";
const FILE: &str = "/api/download?root=1&path=a.txt";
#[test]
fn authentication_and_stop() {
    let dir = TempDir::new().unwrap();
    let mut server = start(&dir, AuthMode::Pin("012345".into()), false);
    assert_eq!(get(&server, ROOTS, "X-Folira-Pin: 111111\r\n").status, 401);
    let ok = get(&server, ROOTS, "X-Folira-Pin: 012345\r\n");
    assert_eq!(ok.status, 200);
    let cookie = ok
        .headers
        .lines()
        .find_map(|s| s.strip_prefix("set-cookie: "))
        .unwrap();
    assert!(cookie.contains("HttpOnly; SameSite=Strict"));
    let header = format!("Cookie: {}\r\n", cookie.split(';').next().unwrap());
    assert_eq!(get(&server, ROOTS, &header).status, 200);
    server.stop().unwrap();
    assert!(TcpStream::connect(server.address).is_err());
    let server = start(&dir, AuthMode::Pin("012345".into()), false);
    assert_eq!(get(&server, ROOTS, &header).status, 401);
    let server = start(
        &dir,
        AuthMode::Basic {
            username: "u".into(),
            password: "p".into(),
        },
        false,
    );
    let denied = get(&server, ROOTS, "");
    assert_eq!(denied.status, 401);
    assert!(denied.headers.contains("www-authenticate: Basic"));
    assert_eq!(
        get(&server, ROOTS, "Authorization: Basic dTp4\r\n").status,
        401
    );
    assert_eq!(
        get(&server, ROOTS, "Authorization: Basic dTpw\r\n").status,
        200
    );
    assert_eq!(
        get(&server, ROOTS, "Origin: https://example.org\r\n").status,
        403
    );
}
#[test]
fn boundaries() {
    let dir = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    fs::write(outside.path().join("private"), "outside").unwrap();
    symlink(outside.path(), dir.path().join("link")).unwrap();
    let server = start(&dir, AuthMode::None, false);
    for path in [
        "..%2Fprivate",
        "%2Fprivate",
        "link/private",
        "%00",
        "a%5Cb",
        "a//b",
    ] {
        let r = get(&server, &format!("/api/download?root=1&path={path}"), "");
        assert_eq!(r.status, 403, "{path}");
    }
    assert_eq!(get(&server, "/api/browse?root=1", "").body, b"[]");
    assert_eq!(get(&server, "/api/browse?root=2", "").status, 404);
    assert!(SharedRoot::new(2, "disk".into(), Path::new("/"), false, false).is_err());
    let mut cfg = config(dir.path(), AuthMode::None, false);
    cfg.roots.clear();
    assert!(Server::start(cfg, |_, _| unreachable!()).is_err());
}
#[test]
fn ranges() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.txt"), b"0123456789").unwrap();
    let server = start(&dir, AuthMode::None, false);
    for (range, expected) in [
        ("2-5", "2345"),
        ("7-", "789"),
        ("-2", "89"),
        ("8-999", "89"),
    ] {
        let r = get(&server, FILE, &format!("Range: bytes={range}\r\n"));
        assert_eq!(r.status, 206);
        assert_eq!(r.body, expected.as_bytes());
        assert!(r.headers.contains("accept-ranges: bytes"));
        assert!(r.headers.contains("content-range: bytes "));
    }
    for range in ["10-", "-0", "5-1", "0-2,4-5", "+2-"] {
        let r = get(&server, FILE, &format!("Range: bytes={range}\r\n"));
        assert_eq!(r.status, 416);
        assert!(r.headers.contains("bytes */10"));
    }
    let r = request(&server, "HEAD", FILE, "", "");
    assert_eq!(r.body, [] as [u8; 0]);
    assert!(r.headers.contains("content-length: 10"));
    assert_eq!(
        get(&server, FILE, "Range: bytes=1-\r\nIf-Range: \"old\"\r\n").status,
        200
    );
    fs::write(dir.path().join("a.txt"), []).unwrap();
    assert_eq!(get(&server, FILE, "Range: bytes=0-\r\n").status, 416);
}
#[test]
fn archive_round_trip() {
    let dir = TempDir::new().unwrap();
    let path = dir.path();
    fs::create_dir_all(path.join("folder/empty")).unwrap();
    let bytes = vec![42; 1_234_567];
    fs::write(path.join("folder/file"), &bytes).unwrap();
    fs::write(path.join("a.txt"), "hello").unwrap();
    symlink("../a.txt", path.join("folder/link")).unwrap();
    let server = start(&dir, AuthMode::None, false);
    let r = request(
        &server,
        "POST",
        "/api/zip",
        "Content-Type: application/json\r\n",
        r#"{"root":1,"paths":["folder","folder/file","a.txt"]}"#,
    );
    assert_eq!(r.status, 200);
    let mut zip = zip::ZipArchive::new(Cursor::new(r.body)).unwrap();
    assert_eq!(zip.len(), 4);
    assert!(zip.by_name("folder/empty/").unwrap().is_dir());
    let mut decoded = vec![];
    zip.by_name("folder/file")
        .unwrap()
        .read_to_end(&mut decoded)
        .unwrap();
    assert_eq!(decoded, bytes);
}
fn upload(s: &Server, name: &str, body: &str) -> Reply {
    request(
        s,
        "POST",
        "/api/upload?root=1",
        "Content-Type: multipart/form-data; boundary=XXX\r\n",
        &format!(
            "--XXX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n{body}\r\n--XXX--\r\n"
        ),
    )
}
#[test]
fn upload_permissions_limits_and_collision() {
    let dir = TempDir::new().unwrap();
    let ro = start(&dir, AuthMode::None, false);
    assert_eq!(upload(&ro, "a.txt", "x").status, 403);
    let mut cfg = config(dir.path(), AuthMode::None, true);
    cfg.upload_enabled = false;
    let off = Server::start(cfg, |_, _| unreachable!()).unwrap();
    assert_eq!(upload(&off, "a.txt", "x").status, 403);
    let server = start(&dir, AuthMode::None, true);
    assert_eq!(upload(&server, "../a.txt", "x").status, 400);
    assert_eq!(upload(&server, "big", "12345678901234567").status, 413);
    assert_eq!(upload(&server, "a.txt", "first").status, 200);
    assert_eq!(upload(&server, "a.txt", "second").status, 200);
    assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), b"first");
    assert_eq!(fs::read(dir.path().join("a (1).txt")).unwrap(), b"second");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}
fn metadata(path: &Path) -> Metadata {
    let m = path.metadata().unwrap();
    Metadata {
        inode: m.ino(),
        logical: m.len(),
        flags: if m.is_dir() {
            EntryFlags::IS_DIR
        } else {
            EntryFlags::empty()
        },
        ..Metadata::default()
    }
}
#[test]
fn scoped_search() {
    let dir = TempDir::new().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let share = base.join("visible");
    fs::create_dir(&share).unwrap();
    for parent in [&share, &base] {
        fs::write(parent.join("sample.txt"), "duplicate").unwrap();
    }
    let mut index = VolumeIndex::new(
        Volume {
            id: VolumeId(1),
            mount: base.clone(),
            uuid: String::new(),
            name: String::new(),
        },
        metadata(&base),
    )
    .unwrap();
    let root = index
        .insert(EntryId::ROOT, b"visible", metadata(&share))
        .unwrap();
    for (id, path) in [(root, &share), (EntryId::ROOT, &base)] {
        index
            .insert(id, b"sample.txt", metadata(&path.join("sample.txt")))
            .unwrap();
    }
    let server = Server::start(config(&share, AuthMode::None, false), move |r, q| {
        search_index(&index, r, q)
    })
    .unwrap();
    let search = |q: &str| {
        let reply = get(&server, &format!("/api/search?root=1&q={q}"), "");
        assert_eq!(reply.status, 200);
        serde_json::from_slice::<serde_json::Value>(&reply.body).unwrap()
    };
    assert_eq!(search("ext:txt")[0]["path"], "sample.txt");
    for q in ["dup:size", "path:visible"] {
        assert_eq!(search(q), serde_json::json!([]));
    }
    fs::remove_file(share.join("sample.txt")).unwrap();
    assert_eq!(search("sample"), serde_json::json!([]));
}
#[test]
fn stop_interrupts_active_download_and_retains_log() {
    let dir = TempDir::new().unwrap();
    fs::File::create(dir.path().join("a.txt"))
        .unwrap()
        .set_len(256 * 1024 * 1024)
        .unwrap();
    let mut server = start(&dir, AuthMode::None, false);
    let mut sock = TcpStream::connect(server.address).unwrap();
    write!(
        sock,
        "GET {FILE} HTTP/1.1\r\nHost: {}\r\n\r\n",
        server.address
    )
    .unwrap();
    sock.read_exact(&mut [0; 1024]).unwrap();
    let (active, _count) = server.log.active();
    assert_eq!(active[0].total, Some(256 * 1024 * 1024));
    assert!(active[0].bytes() > 0);
    server.stop().unwrap();
    let rows = server.log.recent(0..1);
    assert_eq!(rows[0].outcome, fs_http::Outcome::Interrupted);
    assert_eq!(rows[0].path, "Public/a.txt");
    server.log.clear();
    assert_eq!(server.log.active().1, 0);
}
#[test]
fn browser_form_and_replaced_root() {
    let parent = TempDir::new().unwrap();
    let path = parent.path().join("shared");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("a.txt"), "original").unwrap();
    let server =
        Server::start(config(&path, AuthMode::None, false), |_, _| unreachable!()).unwrap();
    let headers = format!(
        "Content-Type: application/x-www-form-urlencoded\r\nOrigin: http://{}\r\nSec-Fetch-Site: same-origin\r\n",
        server.address
    );
    let page = get(&server, "/", "");
    assert!(page.headers.contains("referrer-policy: same-origin"));
    let html = std::str::from_utf8(&page.body).unwrap();
    assert!(!html.contains("<video"));
    assert!(!html.contains("ext:pdf"));
    let icon = get(&server, "/icon.svg", "");
    assert_eq!(icon.status, 200);
    assert!(icon.headers.contains("content-type: image/svg+xml"));
    fs::write(path.join("clip.mp4"), b"mp4bytes").unwrap();
    let media = get(&server, "/api/download?root=1&path=clip.mp4", "");
    assert_eq!(media.status, 200);
    assert!(
        media
            .headers
            .contains("content-disposition: attachment; filename*=UTF-8''clip%2Emp4")
    );
    fs::remove_file(path.join("clip.mp4")).unwrap();
    let reply = request(
        &server,
        "POST",
        "/api/zip",
        &headers,
        "root=1&paths=%5B%22%22%5D",
    );
    assert_eq!(reply.status, 200);
    let mut zip = zip::ZipArchive::new(Cursor::new(reply.body)).unwrap();
    assert_eq!(zip.by_name("Public/a.txt").unwrap().size(), 8);
    fs::rename(&path, parent.path().join("old")).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(path.join("a.txt"), "replacement").unwrap();
    assert_eq!(get(&server, FILE, "").status, 403);
}
#[test]
fn incomplete_upload_never_publishes() {
    let dir = TempDir::new().unwrap();
    let mut server = start(&dir, AuthMode::None, true);
    let mut sock = TcpStream::connect(server.address).unwrap();
    write!(sock,"POST /api/upload?root=1 HTTP/1.1\r\nHost: {}\r\nExpect: 100-continue\r\nContent-Type: multipart/form-data; boundary=test\r\nContent-Length: 512\r\n\r\n",server.address).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut ack = [0; 12];
    sock.read_exact(&mut ack).unwrap();
    assert_eq!(&ack, b"HTTP/1.1 100");
    sock.write_all(b"--test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"partial.txt\"\r\n\r\npartial").unwrap();
    sock.shutdown(std::net::Shutdown::Write).unwrap();
    let mut response = vec![];
    sock.read_to_end(&mut response).unwrap();
    server.stop().unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}
#[test]
fn log_is_bounded_and_does_not_store_query_strings() {
    let dir = TempDir::new().unwrap();
    let mut server = start(&dir, AuthMode::None, false);
    for _ in 0..1002 {
        assert_eq!(get(&server, "/api/roots?private=omitted", "").status, 200);
    }
    server.stop().unwrap();
    let rows = server.log.recent(0..1002);
    assert_eq!(rows.len(), 1000);
    assert_eq!(rows[0].id, 1002);
    assert!(rows.iter().all(|r| r.path == ROOTS
        && r.status == 200
        && r.bytes() > 0
        && r.outcome == fs_http::Outcome::Complete));
}
