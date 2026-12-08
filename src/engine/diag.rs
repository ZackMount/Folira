use crossbeam_channel::{Sender, bounded};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::SystemTime,
};
const LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Clone, Default)]
pub(super) struct Log(Option<Arc<Writer>>);
struct Writer {
    tx: Option<Sender<serde_json::Value>>,
    job: Option<thread::JoinHandle<()>>,
    dropped: Arc<AtomicU64>,
    debug: bool,
}
impl Drop for Writer {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(job) = self.job.take()
            && job.join().is_err()
        {
            eprintln!("Folira diagnostic writer panicked");
        }
    }
}
impl Log {
    pub fn new(home: &Path) -> Self {
        let debug = match std::env::var("FOLIRA_LOG") {
            Ok(v) if v == "debug" => true,
            Ok(v) if v == "info" => false,
            Err(std::env::VarError::NotPresent) => return Self::default(),
            other => {
                eprintln!("Invalid FOLIRA_LOG ({other:?}), expected info or debug");
                return Self::default();
            }
        };
        let directory = home.join("Library/Logs/Folira");
        let (tx, rx) = bounded::<serde_json::Value>(512);
        let dropped = Arc::new(AtomicU64::new(0));
        let losses = dropped.clone();
        let job = thread::Builder::new()
            .name("Folira diagnostics".into())
            .spawn(move || {
                let result = (|| -> io::Result<()> {
                    fs::create_dir_all(&directory)?;
                    let path = directory.join("folira-diag.jsonl");
                    let mut file = open(&path)?;
                    let mut size = file.metadata()?.len();
                    for mut entry in rx {
                        entry["unix_ms"] = serde_json::json!(
                            SystemTime::now()
                                .duration_since(SystemTime::UNIX_EPOCH)
                                .map_err(io::Error::other)?
                                .as_millis()
                        );
                        let lost = losses.swap(0, Ordering::Relaxed);
                        if lost > 0 {
                            entry["dropped_logs"] = lost.into();
                        }
                        let mut bytes = serde_json::to_vec(&entry)?;
                        bytes.push(b'\n');
                        if bytes.len() as u64 > LIMIT {
                            return Err(io::Error::other(
                                "diagnostic record exceeds rotation limit",
                            ));
                        }
                        if size + bytes.len() as u64 > LIMIT {
                            fs::rename(&path, directory.join("folira-diag.jsonl.1"))?;
                            file = open(&path)?;
                            size = 0;
                        }
                        file.write_all(&bytes)?;
                        size += bytes.len() as u64;
                    }
                    Ok(())
                })();
                if let Err(e) = result {
                    eprintln!("Folira diagnostics stopped: {e}");
                }
            });
        match job {
            Ok(job) => Self(Some(Arc::new(Writer {
                tx: Some(tx),
                job: Some(job),
                dropped,
                debug,
            }))),
            Err(e) => {
                eprintln!("Folira diagnostics unavailable: {e}");
                Self::default()
            }
        }
    }
    pub fn enabled(&self) -> bool {
        self.0.is_some()
    }
    pub fn info(&self, entry: impl FnOnce() -> serde_json::Value) {
        self.write(false, entry);
    }
    pub fn debug(&self, entry: impl FnOnce() -> serde_json::Value) {
        self.write(true, entry);
    }
    fn write(&self, debug: bool, entry: impl FnOnce() -> serde_json::Value) {
        if let Some(w) = &self.0
            && (!debug || w.debug)
            && w.tx
                .as_ref()
                .expect("active writer")
                .try_send(entry())
                .is_err()
        {
            w.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}
fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)
}
