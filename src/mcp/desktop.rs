//! Preferences store the grant fingerprint. Only an explicit copy or scope
//! edit retrieves its locally saved key from the macOS Keychain.
mod credentials;
pub(crate) use credentials::{Assignment, Operation, Prepared};

use super::{Backend, Client, Desktop, Pending, Permissions, Root, View, runtime, session};
use crate::{app::files::Files, persistence};
use anyhow::{Context, Result, ensure};
use crossbeam_channel::{Receiver, bounded};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream as Socket},
    sync::{oneshot, watch},
    task::JoinSet,
    time::timeout,
};

pub(crate) const MAX_CLIENTS: usize = 16;
pub(super) const TOKEN: &str = "FOLIRA_MCP_TOKEN";
const HANDSHAKE: Duration = Duration::from_secs(3);

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Settings {
    pub enabled: bool,
    pub connections: Vec<Connection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Connection {
    pub name: String,
    digest: String,
    pub issued: String,
    pub access: Permissions,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    format: Option<Configuration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Configuration {
    #[default]
    Json,
    Codex,
}

impl Connection {
    pub fn id(&self) -> &str {
        &self.digest
    }

    pub fn short_id(&self) -> &str {
        self.digest.get(..8).unwrap_or("invalid")
    }

    pub fn format(&self) -> Configuration {
        self.format.unwrap_or_else(|| {
            if self.name.eq_ignore_ascii_case("Codex") {
                Configuration::Codex
            } else {
                Configuration::Json
            }
        })
    }

    pub fn stored(&self) -> bool {
        self.account.is_some()
    }

    pub fn row_id(&self) -> &str {
        self.account.as_deref().unwrap_or(&self.digest)
    }

    fn matches(&self, digest: &blake3::Hash) -> bool {
        blake3::Hash::from_hex(&self.digest).is_ok_and(|hash| hash == *digest)
    }
}

fn fingerprint(access: &Permissions, key: &[u8; 32]) -> io::Result<blake3::Hash> {
    // Bind each key to the scope and capabilities approved when it was issued.
    Ok(blake3::keyed_hash(key, &serde_json::to_vec(access)?))
}

pub(super) fn identify(
    grants: &[Connection],
    key: &[u8; 32],
) -> io::Result<Option<(blake3::Hash, Permissions)>> {
    for grant in grants {
        let digest = fingerprint(&grant.access, key)?;
        if grant.matches(&digest) {
            return Ok(Some((digest, grant.access.clone())));
        }
    }
    Ok(None)
}

pub(super) fn address(home: &Path) -> PathBuf {
    home.join("Library/Application Support/Folira/mcp.socket")
}

pub(super) fn connect(home: &Path) -> Result<()> {
    let secret = std::env::var(TOKEN).context("Copy a connection from Folira Settings > MCP.")?;
    let key = blake3::Hash::from_hex(&secret).context("Invalid MCP token.")?;
    let mut socket = super::launch::connect(home, key.as_bytes())?;
    let mut upstream = socket.try_clone()?;
    // Closing the desktop also closes stdout even when the client keeps stdin open.
    thread::Builder::new()
        .name("Folira MCP relay".into())
        .spawn(move || {
            if let Err(error) = io::copy(&mut io::stdin().lock(), &mut upstream)
                && !matches!(
                    error.kind(),
                    io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
                )
            {
                eprintln!("MCP stdin: {error}");
            }
            if let Err(error) = upstream.shutdown(Shutdown::Write)
                && error.kind() != io::ErrorKind::NotConnected
            {
                eprintln!("MCP relay shutdown: {error}");
            }
        })?;
    io::copy(&mut socket, &mut io::stdout().lock())?;
    Ok(())
}

pub(super) fn authenticate(mut socket: UnixStream, key: &[u8; 32]) -> Result<UnixStream> {
    fs_macos::local::verify_peer(&socket).context("Unexpected Folira endpoint.")?;
    socket.set_read_timeout(Some(HANDSHAKE))?;
    socket.write_all(key)?;
    let mut status = [0];
    socket.read_exact(&mut status)?;
    ensure!(
        status == [1],
        "MCP connection revoked or unknown. Copy a new configuration."
    );
    socket.set_read_timeout(None)?;
    Ok(socket)
}

type Grants = Arc<[Connection]>;

pub(crate) struct Host {
    background_notices: Option<Arc<AtomicBool>>,
    backend: Arc<Backend>,
    grants: watch::Sender<Grants>,
    requests: Receiver<Pending>,
    stop: Option<oneshot::Sender<()>>,
    worker: Option<thread::JoinHandle<Result<()>>>,
}

impl Host {
    pub fn start(
        home: &Path,
        ctx: &egui::Context,
        files: &Files,
        settings: &Settings,
    ) -> Result<Self> {
        let (queue, requests) = bounded(8);
        let backend = Backend::new(
            &files.engine,
            View::default(),
            Desktop {
                queue,
                ctx: ctx.clone(),
            },
        );
        publish(&backend, files, settings);
        let mut host = Self::bind(home, backend, requests, settings)?;
        files
            .engine
            .background_notices
            .store(true, Ordering::Release);
        host.background_notices = Some(files.engine.background_notices.clone());
        ctx.request_repaint();
        Ok(host)
    }

    fn bind(
        home: &Path,
        backend: Arc<Backend>,
        requests: Receiver<Pending>,
        settings: &Settings,
    ) -> Result<Self> {
        ensure!(
            settings.enabled && !settings.connections.is_empty(),
            "No authorized connections"
        );
        let (grants, clients) = watch::channel(Grants::from(settings.connections.clone()));
        let (stop, stopped) = oneshot::channel();
        let registration = Registration::bind(home)?;
        let rt = runtime()?;
        let listener = {
            let _entered = rt.enter();
            UnixListener::bind(registration.dir.path().join("stdio"))?
        };
        registration.publish()?;
        let host = backend.clone();
        let worker = thread::Builder::new()
            .name("Folira MCP host".into())
            .spawn(move || {
                let result = rt.block_on(listen(listener, host, clients, stopped));
                rt.shutdown_background();
                drop(registration);
                result
            })?;
        Ok(Self {
            background_notices: None,
            backend,
            grants,
            requests,
            stop: Some(stop),
            worker: Some(worker),
        })
    }

    pub fn connections(&self, settings: &Settings) {
        self.grants
            .send_replace(Grants::from(settings.connections.clone()));
    }

    pub fn publish(&self, files: &Files, settings: &Settings) {
        publish(&self.backend, files, settings);
    }

    pub fn pending(&self) -> Option<Pending> {
        self.requests.try_iter().next()
    }

    pub fn validate(&self, pending: &Pending) -> Result<()> {
        pending.cancel.check(0)?;
        ensure!(
            self.grants
                .borrow()
                .iter()
                .any(|g| g.matches(&pending.grant)),
            "Connection revoked."
        );
        self.backend.validate(pending.policy, pending.revision)
    }

    pub fn finished(&self) -> bool {
        self.worker
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(subscribed) = &self.background_notices {
            subscribed.store(false, Ordering::Release);
        }
        if let Some(stop) = self.stop.take()
            && stop.send(()).is_err()
        {
            eprintln!("MCP listener already closed");
        }
        if let Some(worker) = self.worker.take() {
            match worker.join() {
                Ok(Ok(())) => (),
                Ok(Err(e)) => eprintln!("MCP server: {e:#}"),
                Err(_) => eprintln!("MCP listener panicked"),
            }
        }
    }
}

fn publish(backend: &Backend, files: &Files, settings: &Settings) {
    let mut view = backend.view.write().expect("MCP view");
    let enabled = &files.model.filter.enabled;
    let cards = &files.model.cards;
    let changed = view.roots.len() != enabled.len()
        || view.roots.iter().any(|r| {
            !enabled.contains(&r.id)
                || cards.get(&r.id).is_none_or(|c| {
                    c.mount.path != r.mount.path
                        || c.mount.device != r.mount.device
                        || c.failure.as_ref().map(|f| &f.detail) != r.failure.as_ref()
                })
        });
    if changed {
        view.roots = enabled
            .iter()
            .filter_map(|id| {
                cards.get(id).map(|c| Root {
                    id: *id,
                    mount: c.mount.clone(),
                    progress: c.progress.clone(),
                    failure: c.failure.as_ref().map(|e| e.detail.clone()),
                })
            })
            .collect();
        view.roots.sort_unstable_by_key(|r| r.id);
        view.revision += 1;
    } else {
        // Finishing a scan changes progress, not authority for an in-flight call.
        for root in &mut view.roots {
            let card = &cards[&root.id];
            if root.mount != card.mount {
                root.mount.clone_from(&card.mount);
            }
            let progress = &card.progress;
            if root.progress.is_some() != progress.is_some() {
                root.progress.clone_from(progress);
            }
        }
    }
    let loading = view.roots.iter().any(|r| r.progress.is_some())
        && !view
            .roots
            .iter()
            .any(|r| r.progress.is_none() && r.failure.is_none());
    view.paused = matches!(files.engine.target(), crate::engine::IndexTarget::Paused);
    let phase = if view.paused {
        super::IndexPhase::Paused
    } else if cards.is_empty() {
        super::IndexPhase::Discovering
    } else if loading {
        super::IndexPhase::Scanning
    } else {
        super::IndexPhase::Ready
    };
    backend
        .phase
        .send_if_modified(|old| std::mem::replace(old, phase) != phase);
    if settings
        .connections
        .iter()
        .any(|g| g.access.desktop.library)
    {
        let library = files.searches.data();
        if view.current.is_none() || view.library.revision() != library.revision() {
            view.library = Arc::new(library.clone());
        }
        let current = &files.model.filter.state;
        if view.current.as_ref() != Some(current) {
            view.current = Some(current.clone());
        }
    } else if view.current.take().is_some() {
        view.library = Arc::default();
    }
}

struct Registration {
    descriptor: PathBuf,
    dir: tempfile::TempDir,
    _lock: File,
}

impl Registration {
    fn bind(home: &Path) -> Result<Self> {
        let descriptor = address(home);
        fs::create_dir_all(descriptor.parent().expect("application support"))?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(descriptor.with_extension("lock"))?;
        lock.try_lock()
            .context("Another Folira MCP instance is running.")?;
        // Darwin's sockaddr_un is too short for arbitrary user data directories.
        let dir = tempfile::Builder::new()
            .prefix("folira-mcp-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/private/tmp")?;
        Ok(Self {
            descriptor,
            dir,
            _lock: lock,
        })
    }
    fn publish(&self) -> Result<()> {
        let socket = self.dir.path().join("stdio");
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
        persistence::replace(&self.descriptor, socket.as_os_str().as_encoded_bytes())?;
        Ok(())
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_file(&self.descriptor)
            && e.kind() != io::ErrorKind::NotFound
        {
            eprintln!("MCP registration: {e}");
        }
    }
}

async fn listen(
    listener: UnixListener,
    backend: Arc<Backend>,
    grants: watch::Receiver<Grants>,
    mut stop: oneshot::Receiver<()>,
) -> Result<()> {
    let mut tasks = JoinSet::new();
    let expire = backend.expire_cache();
    tokio::pin!(expire);
    loop {
        tokio::select! {
            _=&mut stop=>break,
            ()=&mut expire=>unreachable!(),
            peer=listener.accept()=>{
                let (socket,_)=peer?;
                if tasks.len()<MAX_CLIENTS {
                    tasks.spawn(serve(socket,backend.clone(),grants.clone()));
                }
            }
            Some(done)=tasks.join_next(),if !tasks.is_empty()=>{
                match done? {
                    Ok(())=>(),
                    Err(e) if matches!(e.kind(),io::ErrorKind::ConnectionReset|io::ErrorKind::BrokenPipe|io::ErrorKind::UnexpectedEof)=>(),
                    Err(e)=>eprintln!("MCP connection: {e}"),
                }
            }
        }
    }
    tasks.shutdown().await;
    Ok(())
}

async fn serve(
    socket: Socket,
    backend: Arc<Backend>,
    mut grants: watch::Receiver<Grants>,
) -> io::Result<()> {
    let peer = socket.into_std()?;
    fs_macos::local::verify_peer(&peer)?;
    let mut socket = Socket::from_std(peer)?;
    let mut key = [0; 32];
    timeout(HANDSHAKE, socket.read_exact(&mut key)).await??;
    let paired = identify(&grants.borrow_and_update(), &key)?;
    socket.write_all(&[u8::from(paired.is_some())]).await?;
    let Some((digest, access)) = paired else {
        return Ok(());
    };
    let client = Client {
        backend,
        access: access.clone(),
        grant: digest,
    };
    let (input, output) = socket.into_split();
    let session = session::serve(client, input, output);
    tokio::pin!(session);
    loop {
        tokio::select! {
            biased;
            changed=grants.changed()=>{
                if changed.is_err() || !grants.borrow_and_update().iter().any(|g|g.matches(&digest)&&g.access==access) {
                    return Ok(())
                }
            }
            result=&mut session=>return result,
        }
    }
}

#[cfg(test)]
mod tests;
