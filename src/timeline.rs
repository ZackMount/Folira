use anyhow::Result;
use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, unbounded};
use fs_events::{EventStore, Filter, Format, LiveEvent};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
};

#[derive(Clone)]
pub struct Feed {
    tx: Sender<VecDeque<LiveEvent>>,
    dropped: Arc<AtomicU64>,
}
impl Feed {
    fn channel() -> (Self, Receiver<VecDeque<LiveEvent>>) {
        let (tx, rx) = bounded(64);
        (
            Self {
                tx,
                dropped: Arc::default(),
            },
            rx,
        )
    }
    pub fn publish(&self, mut batch: VecDeque<LiveEvent>, lost: u64) {
        self.dropped.fetch_add(lost, Ordering::Relaxed);
        while !batch.is_empty() {
            let part = if batch.len() <= 256 {
                std::mem::take(&mut batch)
            } else {
                batch.drain(..256).collect()
            };
            match self.tx.try_send(part) {
                Ok(()) => (),
                Err(TrySendError::Full(part)) => {
                    self.dropped
                        .fetch_add((part.len() + batch.len()) as u64, Ordering::Relaxed);
                    break;
                }
                Err(TrySendError::Disconnected(_)) => break,
            }
        }
    }
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}
enum Change {
    Filter(Filter),
    SetMaxBytes(usize),
    TogglePause,
    Snapshot(Sender<Vec<Arc<LiveEvent>>>),
    Clear,
    Stop,
}
fn apply(change: Change, shared: &RwLock<EventStore>) -> bool {
    match change {
        Change::Filter(filter) => shared.write().expect("event store").set_filter(filter),
        Change::SetMaxBytes(max_bytes) => {
            shared
                .write()
                .expect("event store")
                .set_max_bytes(max_bytes);
        }
        Change::TogglePause => {
            let mut store = shared.write().expect("event store");
            let on = !store.paused();
            store.pause(on);
        }
        Change::Snapshot(reply) => {
            if reply
                .send(shared.read().expect("event store").snapshot())
                .is_err()
            {
                eprintln!("export receiver closed");
            }
        }
        Change::Clear => shared.write().expect("event store").clear(),
        Change::Stop => return false,
    }
    true
}
pub struct Timeline {
    pub store: Arc<RwLock<EventStore>>,
    pub journal: Feed,
    pub deep: Feed,
    ui_listening: Arc<AtomicBool>,
    tx: Sender<Change>,
    worker: Option<thread::JoinHandle<()>>,
    export: Option<thread::JoinHandle<Result<usize>>>,
}
impl Timeline {
    pub fn new(ctx: egui::Context) -> Result<Self> {
        let store = Arc::new(RwLock::new(EventStore::default()));
        let shared = store.clone();
        let ui_listening = Arc::new(AtomicBool::new(false));
        let listening = Arc::clone(&ui_listening);
        let (journal, fs) = Feed::channel();
        let (deep, io) = Feed::channel();
        let (tx, rx) = unbounded();
        let worker = thread::Builder::new()
            .name("Folira events".into())
            .spawn(move || {
                loop {
                    let mut batch = VecDeque::new();
                    let mut ui_change = false;
                    let mut cleared = false;
                    crossbeam_channel::select! {
                        recv(rx) -> change => match change {
                            Ok(change) => {
                                cleared = matches!(change, Change::Clear);
                                if !apply(change, &shared) {
                                    break;
                                }
                                if cleared {
                                    while fs.try_recv().is_ok() {}
                                    while io.try_recv().is_ok() {}
                                }
                                ui_change = true;
                            }
                            Err(_) => break,
                        },
                        recv(fs) -> rows => if let Ok(rows) = rows { batch = rows; },
                        recv(io) -> rows => if let Ok(rows) = rows { batch = rows; }
                    }
                    if !cleared {
                        for rows in fs.try_iter().take(7).chain(io.try_iter().take(7)) {
                            batch.extend(rows);
                        }
                    }
                    let ingested = !batch.is_empty();
                    if ingested {
                        let mut events = shared.write().expect("event store");
                        for event in batch {
                            events.push(event);
                        }
                    }
                    if (ui_change || (ingested && listening.load(Ordering::Relaxed)))
                        && ui_kit::macos::presentation() == ui_kit::macos::Presentation::Active
                    {
                        ctx.request_repaint_after(crate::engine::BACKGROUND_REPAINT);
                    }
                }
            })?;
        Ok(Self {
            store,
            journal,
            deep,
            ui_listening,
            tx,
            worker: Some(worker),
            export: None,
        })
    }
    pub fn set_ui_listening(&self, active: bool) {
        self.ui_listening.store(active, Ordering::Relaxed);
    }
    fn change(&self, change: Change) -> Result<()> {
        self.tx
            .send(change)
            .map_err(|_| anyhow::anyhow!("event worker disconnected"))
    }
    pub fn filter(&self, f: Filter) -> Result<()> {
        self.change(Change::Filter(f))
    }
    pub fn set_max_bytes(&self, max_bytes: usize) -> Result<()> {
        self.change(Change::SetMaxBytes(max_bytes))
    }
    pub fn pause(&self) -> Result<()> {
        self.change(Change::TogglePause)
    }
    pub fn clear(&self) -> Result<()> {
        self.change(Change::Clear)
    }
    pub fn exporting(&self) -> bool {
        self.export.is_some()
    }
    pub fn export(&mut self, path: PathBuf, format: Format, ctx: egui::Context) -> Result<()> {
        anyhow::ensure!(!self.exporting(), "export in progress");
        let (reply, rows) = bounded(1);
        self.change(Change::Snapshot(reply))?;
        self.export = Some(thread::Builder::new().name("Folira export".into()).spawn(
            move || {
                let rows = rows.recv()?;
                let result = fs_events::export(&path, format, &rows)
                    .map(|()| rows.len())
                    .map_err(Into::into);
                if ui_kit::macos::presentation() == ui_kit::macos::Presentation::Active {
                    ctx.request_repaint();
                }
                result
            },
        )?);
        Ok(())
    }
    pub fn exported(&mut self) -> Result<Option<usize>> {
        if self
            .export
            .as_ref()
            .is_some_and(thread::JoinHandle::is_finished)
        {
            return self.join_export();
        }
        Ok(None)
    }
    fn join_export(&mut self) -> Result<Option<usize>> {
        self.export
            .take()
            .map(|job| {
                job.join()
                    .map_err(|_| anyhow::anyhow!("export worker panicked"))?
            })
            .transpose()
    }
    pub fn shutdown(&mut self) -> Result<()> {
        if let Some(worker) = self.worker.take() {
            self.change(Change::Stop)?;
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("event worker panicked"))?;
        }
        self.join_export()?;
        Ok(())
    }
}
impl Drop for Timeline {
    fn drop(&mut self) {
        if let Err(e) = self.shutdown() {
            eprintln!("{e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs_events::{EventKind, Origin, Source};
    fn event(id: u64) -> LiveEvent {
        LiveEvent {
            timestamp_us: 0,
            kind: EventKind::Created,
            path: format!("/test/{id}").into(),
            origin: Origin::Journal {
                volume: 0,
                id,
                flags: 0x100,
                replay: false,
                ext_id: 0,
                before: None,
                after: Some(1),
            },
        }
    }
    #[test]
    fn full_feed_counts_drops_without_waiting() {
        let (feed, rx) = Feed::channel();
        feed.publish((0..20_000).map(event).collect(), 3);
        let accepted: usize = rx.try_iter().map(|x| x.len()).sum();
        assert_eq!(accepted as u64 + feed.dropped(), 20_003);
        assert!(feed.dropped() > 3);
    }
    #[test]
    fn export_observes_prior_filter_and_shutdown_joins_writer() -> Result<()> {
        let ctx = egui::Context::default();
        let mut timeline = Timeline::new(ctx.clone())?;
        {
            let mut store = timeline.store.write().unwrap();
            store.push(event(1));
            store.push(event(2));
        }
        timeline.filter(Filter::new(Source::Journal, 0, "/2", false, "")?)?;
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("filtered.json");
        timeline.export(path.clone(), Format::Json, ctx)?;
        timeline.clear()?;
        timeline.shutdown()?;
        let rows: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["path"], "/test/2");
        Ok(())
    }
}
