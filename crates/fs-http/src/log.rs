use axum::{body::Body, response::Response};
use futures_util::StreamExt;
use std::{
    collections::{BTreeMap, VecDeque},
    net::IpAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, SystemTime},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Active,
    Complete,
    Interrupted,
}
#[derive(Clone)]
pub struct Record {
    pub id: u64,
    pub client_ip: IpAddr,
    pub path: String,
    pub method: String,
    pub status: u16,
    pub started_at: SystemTime,
    pub started: Instant,
    pub total: Option<u64>,
    pub outcome: Outcome,
    bytes: Arc<AtomicU64>,
    rate: Arc<Mutex<Rate>>,
}
#[derive(Default)]
struct Rate {
    sample: Option<(Instant, u64)>,
    speed: f64,
}
impl Record {
    /// # Panics
    /// A prior panic poisoned the transfer lock.
    #[must_use]
    pub fn bytes_per_second(&self) -> f64 {
        let mut rate = self.rate.lock().expect("transfer rate");
        let (last, bytes) = rate.sample.unwrap_or((self.started, 0));
        let now = Instant::now();
        let elapsed = now.duration_since(last);
        if elapsed.as_millis() >= 250 {
            let current = self.bytes();
            rate.speed = (current - bytes) as f64 / elapsed.as_secs_f64();
            rate.sample = Some((now, current));
        }
        rate.speed
    }

    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }
}
#[derive(Default)]
struct Entries {
    next: u64,
    active: BTreeMap<u64, Record>,
    recent: VecDeque<Record>,
}
#[derive(Clone, Default)]
pub struct TransferLog(Arc<Mutex<Entries>>);
impl TransferLog {
    #[must_use]
    /// # Panics
    /// A prior panic poisoned the log lock.
    pub fn active(&self) -> (Vec<Record>, usize) {
        let e = self.0.lock().expect("log");
        (e.active.values().cloned().collect(), e.recent.len())
    }
    /// # Panics
    /// A prior panic poisoned the log lock.
    #[must_use]
    pub fn recent(&self, range: std::ops::Range<usize>) -> Vec<Record> {
        self.0
            .lock()
            .expect("log")
            .recent
            .iter()
            .skip(range.start)
            .take(range.len())
            .cloned()
            .collect()
    }
    /// # Panics
    /// A prior panic poisoned the log lock.
    pub fn clear(&self) {
        self.0.lock().expect("log").recent.clear();
    }
    pub(crate) fn begin(&self, client_ip: IpAddr, method: String, path: String) -> Ticket {
        let mut e = self.0.lock().expect("log");
        e.next += 1;
        let id = e.next;
        let bytes = Arc::default();
        e.active.insert(
            id,
            Record {
                id,
                client_ip,
                method,
                path,
                status: 0,
                started_at: SystemTime::now(),
                started: Instant::now(),
                total: None,
                outcome: Outcome::Active,
                bytes: Arc::clone(&bytes),
                rate: Arc::default(),
            },
        );
        Ticket {
            meter: Meter(self.clone(), id, bytes),
            done: false,
        }
    }
}
#[derive(Clone)]
pub(crate) struct Meter(TransferLog, u64, Arc<AtomicU64>);
impl Meter {
    fn edit(&self, f: impl FnOnce(&mut Record)) {
        // A disconnected request can finish a blocking directory lookup after its ticket drops.
        if let Some(row) = self.0.0.lock().expect("log").active.get_mut(&self.1) {
            f(row);
        }
    }
    pub fn path(&self, path: String) {
        self.edit(|r| r.path = path);
    }
    pub fn add(&self, n: usize) {
        self.2.fetch_add(n as u64, Ordering::Relaxed);
    }
    pub fn total(&self, n: Option<u64>) {
        self.edit(|r| r.total = n);
    }
}
pub(crate) struct Ticket {
    pub meter: Meter,
    done: bool,
}
impl Ticket {
    pub fn track(mut self, response: Response, upload: bool, head: bool) -> Response {
        let (parts, body) = response.into_parts();
        self.meter.edit(|r| r.status = parts.status.as_u16());

        let len = parts
            .headers
            .get("content-length")
            .map(|v| {
                v.to_str()
                    .expect("generated length")
                    .parse()
                    .expect("numeric length")
            })
            .or_else(|| axum::body::HttpBody::size_hint(&body).exact());
        if !upload {
            self.meter.total(len);
        }
        self.done = upload || head || len == Some(0);
        let mut stream = body.into_data_stream();
        let body = Body::from_stream(futures_util::stream::poll_fn(move |cx| {
            let item = stream.poll_next_unpin(cx);
            match &item {
                std::task::Poll::Ready(Some(Ok(b))) => {
                    if !upload {
                        self.meter.add(b.len());
                        self.done = Some(self.meter.2.load(Ordering::Relaxed)) == len;
                    }
                }
                std::task::Poll::Ready(None) => {
                    self.done =
                        upload || len.is_none_or(|n| n == self.meter.2.load(Ordering::Relaxed));
                }
                std::task::Poll::Ready(Some(Err(_))) => self.done = false,
                _ => (),
            }
            item
        }));
        Response::from_parts(parts, body)
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        let mut e = self.meter.0.0.lock().expect("log");
        let mut r = e.active.remove(&self.meter.1).expect("live request");
        r.outcome = if self.done {
            Outcome::Complete
        } else {
            Outcome::Interrupted
        };
        e.recent.push_front(r);
        e.recent.truncate(1000);
    }
}
