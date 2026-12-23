use core_foundation::{
    array::{CFArray, CFArrayRef},
    base::TCFType,
    runloop::{
        CFRunLoop, CFRunLoopRef, CFRunLoopTimer, CFRunLoopTimerContext, CFRunLoopTimerRef,
        kCFRunLoopDefaultMode,
    },
    string::{CFString, CFStringRef},
};
use crossbeam_channel::{Receiver, Sender, bounded};
use fs_events::RawFsEvent;
/// Live events can identify the writer. Historical replay has no such bit.
pub const OWN_EVENT: u32 = 0x0008_0000;
const MARK_SELF: u32 = 0x20;
use std::{
    ffi::{CStr, OsStr, c_char, c_void},
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
type Stream = *mut c_void;
type Batch = Vec<RawFsEvent>;
pub type WakeCallback = Arc<dyn Fn() + Send + Sync>;

const CAPACITY: usize = 512;
const MAX_BYTES: usize = 64 * 1024;
#[derive(Default)]
struct Counters {
    overflow: AtomicU64,
    batches: AtomicU64,
    max_us: AtomicU64,
}
#[derive(Debug, Clone, Copy)]
pub struct QueueStats {
    pub overflows: u64,
    pub callbacks: u64,
    pub longest_us: u64,
}
enum Delivery {
    Events(Batch),
    Gap(Receiver<Summary>),
}
#[derive(Default)]
struct Summary {
    id: u64,
    flags: u32,
}
impl Summary {
    fn absorb(&mut self, batch: &Batch) {
        for e in batch {
            self.id = self.id.max(e.id);
            self.flags |= e.flags & (8 | 16 | 32);
        }
    }
    fn events(self, root: &Path) -> Batch {
        let mut events = vec![RawFsEvent {
            id: self.id,
            path: root.to_owned(),
            flags: 1 | (self.flags & (8 | 32)),
        }];
        if self.flags & 16 != 0 {
            events.push(RawFsEvent {
                id: self.id,
                path: root.to_owned(),
                flags: 16,
            });
        }
        events
    }
}
struct Sink {
    tx: Sender<Delivery>,
    wake: Option<WakeCallback>,
    counters: Arc<Counters>,
    overflow: Option<(Sender<Summary>, Receiver<Summary>)>,
}
impl Sink {
    // One producer reserves the last FIFO position for a recovery marker. While the
    // consumer has not taken its summary, later callbacks fold into that same slot.
    fn offer(&mut self, batch: Batch) -> bool {
        if let Some((tx, rx)) = &self.overflow {
            if let Ok(mut summary) = rx.try_recv() {
                summary.absorb(&batch);
                self.counters.overflow.fetch_add(1, Ordering::Relaxed);
                return tx.try_send(summary).is_ok();
            }
            self.overflow = None;
        }
        if self.tx.len() < CAPACITY {
            return self.tx.try_send(Delivery::Events(batch)).is_ok();
        }
        let mut summary = Summary::default();
        summary.absorb(&batch);
        let (tx, rx) = bounded(1);
        self.counters.overflow.fetch_add(1, Ordering::Relaxed);
        tx.try_send(summary).expect("fresh recovery slot");
        self.overflow = Some((tx, rx.clone()));
        self.tx.try_send(Delivery::Gap(rx)).is_ok()
    }
}
#[derive(Clone)]
pub struct Inbox {
    batches: Receiver<Delivery>,
    root: PathBuf,
    counters: Arc<Counters>,
}
impl Inbox {
    #[must_use]
    pub fn pending(&self) -> bool {
        !self.batches.is_empty()
    }
    #[must_use]
    pub fn stats(&self) -> QueueStats {
        QueueStats {
            overflows: self.counters.overflow.load(Ordering::Relaxed),
            callbacks: self.counters.batches.load(Ordering::Relaxed),
            longest_us: self.counters.max_us.load(Ordering::Relaxed),
        }
    }
    fn decode(&self, item: Delivery) -> Result<Batch, crossbeam_channel::RecvError> {
        match item {
            Delivery::Events(batch) => Ok(batch),
            Delivery::Gap(rx) => Ok(rx.recv()?.events(&self.root)),
        }
    }
    /// # Errors
    /// Reports timeout or a closed stream.
    pub fn receive(&self, timeout: Duration) -> Result<Batch, crossbeam_channel::RecvTimeoutError> {
        self.decode(self.batches.recv_timeout(timeout)?)
            .map_err(|_| crossbeam_channel::RecvTimeoutError::Disconnected)
    }
    pub(crate) fn select(&self, stop: &Receiver<()>) -> io::Result<Option<Batch>> {
        crossbeam_channel::select! {recv(stop)->_=>Ok(None),recv(self.batches)->msg=>self.decode(msg.map_err(io::Error::other)?).map(Some).map_err(io::Error::other)}
    }
}
fn channel(root: PathBuf, wake: Option<WakeCallback>) -> (Sink, Inbox) {
    let (tx, batches) = bounded(CAPACITY + 1);
    let counters = Arc::new(Counters::default());
    (
        Sink {
            tx,
            wake,
            counters: counters.clone(),
            overflow: None,
        },
        Inbox {
            batches,
            root,
            counters,
        },
    )
}
#[repr(C)]
struct Context {
    version: isize,
    info: *mut c_void,
    retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<extern "C" fn(*const c_void)>,
    describe: Option<extern "C" fn(*const c_void) -> CFStringRef>,
}
type Callback = extern "C" fn(Stream, *mut c_void, usize, *mut c_void, *const u32, *const u64);
#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventsGetCurrentEventId() -> u64;
    fn FSEventStreamCreate(
        allocator: *const c_void,
        callback: Callback,
        context: *mut Context,
        paths: CFArrayRef,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> Stream;
    fn FSEventStreamScheduleWithRunLoop(stream: Stream, run_loop: CFRunLoopRef, mode: CFStringRef);
    fn FSEventStreamStart(stream: Stream) -> u8;
    fn FSEventStreamStop(stream: Stream);
    fn FSEventStreamInvalidate(stream: Stream);
    fn FSEventStreamRelease(stream: Stream);
}
#[must_use]
pub fn current_id() -> u64 {
    // SAFETY: This process-wide CoreServices getter has no arguments or ownership transfer.
    unsafe { FSEventsGetCurrentEventId() }
}
extern "C" fn callback(
    _: Stream,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const u32,
    ids: *const u64,
) {
    let start = Instant::now();
    // SAFETY: The stream is scheduled on one run loop. Its stack-owned sink is
    // exclusively borrowed during this callback and outlives stream invalidation.
    let sink = unsafe { &mut *info.cast::<Sink>() };
    let mut batch = Vec::new();
    let mut bytes = 0;
    for i in 0..count {
        // SAFETY: Without UseCFTypes Darwin provides count NUL-terminated paths
        // and matching flag/id arrays, valid until this callback returns.
        let event = unsafe {
            RawFsEvent {
                id: *ids.add(i),
                flags: *flags.add(i),
                path: OsStr::from_bytes(
                    CStr::from_ptr(*paths.cast::<*const c_char>().add(i)).to_bytes(),
                )
                .into(),
            }
        };
        bytes += event.path.as_os_str().len() + size_of::<RawFsEvent>();
        batch.push(event);
        if bytes >= MAX_BYTES || batch.len() >= 256 {
            if !sink.offer(std::mem::take(&mut batch)) {
                CFRunLoop::get_current().stop();
                return;
            }
            bytes = 0;
        }
    }
    if !batch.is_empty() && !sink.offer(batch) {
        CFRunLoop::get_current().stop();
        return;
    }
    if let Some(wake) = &sink.wake {
        wake();
    }
    sink.counters.batches.fetch_add(1, Ordering::Relaxed);
    sink.counters
        .max_us
        .fetch_max(start.elapsed().as_micros() as u64, Ordering::Relaxed);
}
extern "C" fn signal_ready(_timer: CFRunLoopTimerRef, info: *mut c_void) {
    // SAFETY: `info` borrows `Sender<io::Result<CFRunLoop>>` on the run-loop stack until
    // `CFRunLoop::run_current()` returns, and this one-shot timer fires once inside that loop.
    let ready = unsafe { &*info.cast::<Sender<io::Result<CFRunLoop>>>() };
    ready
        .send(Ok(CFRunLoop::get_current()))
        .expect("startup receiver");
}
pub struct Watch {
    pub(crate) inbox: Inbox,
    running: Option<Running>,
}
pub struct Running {
    run_loop: CFRunLoop,
    worker: Option<thread::JoinHandle<()>>,
}
impl Watch {
    pub(crate) fn detach(&mut self) -> Option<Running> {
        self.running.take()
    }
    /// # Errors
    /// Distinguishes timeout from stream disconnection.
    pub fn receive(&self, timeout: Duration) -> Result<Batch, crossbeam_channel::RecvTimeoutError> {
        self.inbox.receive(timeout)
    }
    /// # Errors
    /// Reports unsupported path encoding and stream creation or startup failure.
    pub fn start(path: &Path, since: u64) -> io::Result<Self> {
        Self::start_with_wake(path, since, None)
    }
    /// Start watching `path` and invoke `wake` after each incoming `FSEvents` batch is queued.
    /// # Errors
    /// Reports unsupported path encoding and stream creation or startup failure.
    pub fn start_with_wake(
        path: &Path,
        since: u64,
        wake: Option<WakeCallback>,
    ) -> io::Result<Self> {
        let path = path
            .to_str()
            .ok_or_else(|| io::Error::other("watch root requires UTF-8"))?
            .to_owned();
        let (mut sink, inbox) = channel(path.clone().into(), wake);
        let (ready, started) = bounded(1);
        let worker = thread::Builder::new()
            .name("FSEvents".into())
            .spawn(move || run(&path, since, &mut sink, &ready))?;
        let run_loop = started.recv().map_err(io::Error::other)??;
        Ok(Self {
            inbox,
            running: Some(Running {
                run_loop,
                worker: Some(worker),
            }),
        })
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        self.run_loop.stop();
        if let Some(h) = self.worker.take()
            && h.join().is_err()
        {
            eprintln!("FSEvents worker panicked");
        }
    }
}
fn run(path: &str, since: u64, sink: &mut Sink, ready: &Sender<io::Result<CFRunLoop>>) {
    let paths = CFArray::from_CFTypes(&[CFString::new(path)]);
    let mut context = Context {
        version: 0,
        info: ptr::from_mut(sink).cast(),
        retain: None,
        release: None,
        describe: None,
    };
    let run_loop = CFRunLoop::get_current();
    // SAFETY: The context borrows `sink` on this thread through invalidation. The
    // create-rule reference is released exactly once on the scheduling thread.
    // WatchRoot | FileEvents uses C path arrays. MarkSelf preserves user
    // file operations and only tags the writer, unlike IgnoreSelf.
    unsafe {
        let stream = FSEventStreamCreate(
            ptr::null(),
            callback,
            &raw mut context,
            paths.as_concrete_TypeRef(),
            since,
            0.16,
            0x14 | MARK_SELF,
        );
        if stream.is_null() {
            ready
                .send(Err(io::Error::other("FSEventStreamCreate failed")))
                .expect("startup receiver");
            return;
        }
        FSEventStreamScheduleWithRunLoop(
            stream,
            run_loop.as_concrete_TypeRef(),
            kCFRunLoopDefaultMode,
        );
        if FSEventStreamStart(stream) == 0 {
            ready
                .send(Err(io::Error::other("FSEventStreamStart failed")))
                .expect("startup receiver");
        } else {
            // Deliver the run-loop handle from inside `CFRunLoopRun` so `Watch::drop`'s
            // `CFRunLoopStop` can never race ahead of entering the blocking run loop.
            let mut timer_ctx = CFRunLoopTimerContext {
                version: 0,
                info: ptr::from_ref(ready).cast_mut().cast(),
                retain: None,
                release: None,
                copyDescription: None,
            };
            let timer = CFRunLoopTimer::new(0.0, 0.0, 0, 0, signal_ready, &raw mut timer_ctx);
            run_loop.add_timer(&timer, kCFRunLoopDefaultMode);
            CFRunLoop::run_current();
            run_loop.remove_timer(&timer, kCFRunLoopDefaultMode);
            FSEventStreamStop(stream);
        }
        FSEventStreamInvalidate(stream);
        FSEventStreamRelease(stream);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stalled_consumer_collapses_to_ordered_gap() {
        let (mut sink, inbox) = channel("/root".into(), None);
        let (done, wait) = bounded(1);
        let producer = thread::spawn(move || {
            let mut path = c"/root/file".as_ptr();
            let start = Instant::now();
            for id in 1..=100_000u64 {
                let flags = if id == 800 { 16u32 } else { 0x1000 };
                callback(
                    ptr::null_mut(),
                    ptr::from_mut(&mut sink).cast(),
                    1,
                    ptr::from_mut(&mut path).cast(),
                    &raw const flags,
                    &raw const id,
                );
            }
            done.send(start.elapsed()).unwrap();
        });
        let elapsed = wait
            .recv_timeout(Duration::from_secs(10))
            .expect("producer must finish without a reader");
        producer.join().unwrap();
        println!(
            "100000 callbacks {elapsed:?}, max {} us",
            inbox.stats().longest_us
        );
        assert_eq!(inbox.batches.len(), CAPACITY + 1);
        for id in 1..=CAPACITY {
            assert_eq!(inbox.receive(Duration::ZERO).unwrap()[0].id, id as u64);
        }
        let recovery = inbox.receive(Duration::ZERO).unwrap();
        assert_eq!(recovery[0].path, Path::new("/root"));
        assert_eq!(recovery[0].flags, 1);
        assert_eq!(recovery[0].id, 100_000);
        assert_eq!(recovery[1].flags, 16);
        assert_eq!(inbox.stats().overflows, 100_000 - CAPACITY as u64);
    }
}
