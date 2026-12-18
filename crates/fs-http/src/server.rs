use crate::{
    AuthMode, Item, MISSING, Result, SearchRequest, SharedRoot, TransferLog, api, archive,
    auth::{self, Auth},
    download, upload,
};
use axum::{
    Router,
    extract::DefaultBodyLimit,
    middleware,
    response::Html,
    routing::{get, post},
};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    sync::Arc,
    thread,
};
use tokio::sync::{Semaphore, oneshot};
pub struct Config {
    pub bind: SocketAddr,
    pub roots: Vec<SharedRoot>,
    pub auth: AuthMode,
    pub upload_enabled: bool,
    pub max_upload_bytes: u64,
}
pub struct QrMatrix {
    pub width: usize,
    pub modules: Vec<bool>,
}
/// # Errors
/// Reports interface discovery failures and absence of a LAN interface.
pub fn lan_address() -> io::Result<Ipv4Addr> {
    let interfaces = local_ip_address::list_afinet_netifas().map_err(io::Error::other)?;
    interfaces
        .into_iter()
        .filter_map(|(name, ip)| match ip {
            IpAddr::V4(v) if !v.is_loopback() && !v.is_unspecified() => Some((name != "en0", v)),
            _ => None,
        })
        .min()
        .map(|v| v.1)
        .ok_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, "No LAN IPv4 address"))
}
type Lookup = dyn Fn(&SharedRoot, &SearchRequest) -> Result<Vec<Item>> + Send + Sync;
pub(crate) struct Data {
    pub host: String,
    pub auth: Auth,
    pub roots: Vec<SharedRoot>,
    pub upload: bool,
    pub cap: u64,
    pub log: TransferLog,
    pub lookup: Box<Lookup>,
    pub jobs: Arc<Semaphore>,
}
pub(crate) type StateData = Arc<Data>;
impl Data {
    pub fn root(&self, id: u32) -> Result<&SharedRoot> {
        self.roots.iter().find(|r| r.id == id).ok_or(MISSING)
    }
}
pub struct Server {
    pub address: SocketAddr,
    pub qr: QrMatrix,
    pub log: TransferLog,
    worker: Option<(oneshot::Sender<()>, thread::JoinHandle<io::Result<()>>)>,
}
impl Config {
    /// Check the proposed share without opening a listener.
    ///
    /// # Errors
    /// Reports invalid addresses, credentials, or unavailable or overlapping folders.
    pub fn validate(&self) -> io::Result<()> {
        let invalid = |s| io::Error::new(io::ErrorKind::InvalidInput, s);
        if self.roots.is_empty() {
            return Err(invalid("Add a shared folder first"));
        }
        if !self.bind.is_ipv4() || self.bind.ip().is_unspecified() || self.max_upload_bytes == 0 {
            return Err(invalid(
                "Select one IPv4 interface and a positive upload limit",
            ));
        }
        for (i, r) in self.roots.iter().enumerate() {
            if !crate::access::component(&r.alias) {
                return Err(invalid("Invalid share name"));
            }
            r.check()
                .map_err(|e| io::Error::other(format!("Shared folder unavailable ({})", e.0)))?;
            if self.roots[..i].iter().any(|v| {
                v.id == r.id
                    || v.alias == r.alias
                    || v.path().starts_with(r.path())
                    || r.path().starts_with(v.path())
            }) {
                return Err(invalid("Duplicate or overlapping shares"));
            }
        }
        self.auth.validate()
    }
}
impl Server {
    /// # Errors
    /// Reports invalid configuration, unavailable listeners and runtime failures.
    pub fn start(
        config: Config,
        lookup: impl Fn(&SharedRoot, &SearchRequest) -> Result<Vec<Item>> + Send + Sync + 'static,
    ) -> io::Result<Self> {
        // A directory can be replaced while the owner is confirming the share.
        config.validate()?;
        let auth = Auth::new(config.auth);
        let socket = TcpListener::bind(config.bind)?;
        socket.set_nonblocking(true)?;
        let address = socket.local_addr()?;
        let code = qrcode::QrCode::new(format!("http://{address}/")).map_err(io::Error::other)?;
        let qr = QrMatrix {
            width: code.width(),
            modules: code
                .to_colors()
                .into_iter()
                .map(|c| c == qrcode::Color::Dark)
                .collect(),
        };
        let log = TransferLog::default();
        let state = Arc::new(Data {
            host: if address.port() == 80 {
                address.ip().to_string()
            } else {
                address.to_string()
            },
            auth,
            roots: config.roots,
            upload: config.upload_enabled,
            cap: config.max_upload_bytes,
            log: log.clone(),
            lookup: Box::new(lookup),
            jobs: Arc::new(Semaphore::new(8)),
        });
        let limit = usize::try_from(state.cap.saturating_add(65536)).map_err(io::Error::other)?;
        let router = build_router(state, limit);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let (stop, rx) = oneshot::channel();
        let join = thread::Builder::new()
            .name("http".into())
            .spawn(move || rt.block_on(serve(socket, router, rx)))?;
        Ok(Self {
            address,
            qr,
            log,
            worker: Some((stop, join)),
        })
    }
    #[must_use]
    pub fn finished(&self) -> bool {
        self.worker.as_ref().is_none_or(|w| w.1.is_finished())
    }
    /// # Errors
    /// Reports listener or worker failure after closing all connections.
    pub fn stop(&mut self) -> io::Result<()> {
        if let Some((stop, join)) = self.worker.take() {
            drop(stop);
            join.join()
                .map_err(|_| io::Error::other("HTTP worker panicked"))??;
        }
        Ok(())
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Err(e) = self.stop() {
            eprintln!("HTTP shutdown: {e}");
        }
    }
}
fn build_router(state: StateData, limit: usize) -> Router {
    Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../web/index.html")) }),
        )
        .route(
            "/icon.svg",
            get(|| async {
                (
                    [(
                        axum::http::header::CONTENT_TYPE,
                        "image/svg+xml; charset=utf-8",
                    )],
                    include_bytes!("../../../assets/icon/Folira.svg").as_slice(),
                )
            }),
        )
        .route("/api/roots", get(api::roots))
        .route("/api/browse", get(api::browse))
        .route("/api/search", get(api::search))
        .route("/api/download", get(download::send))
        .route(
            "/api/zip",
            post(archive::send).layer(DefaultBodyLimit::max(65536)),
        )
        .route(
            "/api/upload",
            post(upload::receive).layer(DefaultBodyLimit::max(limit)),
        )
        .layer(middleware::from_fn_with_state(state.clone(), auth::guard))
        .with_state(state)
}
async fn serve(
    socket: TcpListener,
    router: Router,
    mut stop: oneshot::Receiver<()>,
) -> io::Result<()> {
    let listener = tokio::net::TcpListener::from_std(socket)?;
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = &mut stop => {
                tasks.shutdown().await;
                return Ok(());
            }
            Some(result) = tasks.join_next() => result.map_err(io::Error::other)?,
            client = listener.accept(), if tasks.len() < 128 => {
                let (socket, peer) = client?;
                let app = router.clone().layer(axum::Extension(axum::extract::ConnectInfo(peer)));
                tasks.spawn(connection(socket,app));
            }
        }
    }
}

async fn connection(socket: tokio::net::TcpStream, app: Router) {
    use hyper_util::{
        rt::{TokioIo, TokioTimer},
        service::TowerToHyperService,
    };
    let result = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .serve_connection(TokioIo::new(socket), TowerToHyperService::new(app))
        .await;
    if let Err(e) = result
        && !e.is_incomplete_message()
        && !e.is_closed()
    {
        eprintln!("HTTP connection: {e}");
    }
}
