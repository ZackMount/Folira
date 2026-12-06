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
use std::{
    ffi::{CStr, OsStr, c_char, c_void},
    io,
    os::unix::ffi::OsStrExt,
    path::Path,
    ptr,
    sync::Arc,
    thread,
    time::Duration,
};
type Stream = *mut c_void;
type Batch = Vec<RawFsEvent>;
pub type WakeCallback = Arc<dyn Fn() + Send + Sync>;

struct Sink {
    tx: Sender<Batch>,
    wake: Option<WakeCallback>,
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
    // SAFETY: Without UseCFTypes Darwin supplies count NUL-terminated C paths
    // and parallel flag/id arrays for this callback. The run-loop stack owns
    // `Sink` until invalidation. All path bytes are copied before return.
    let (sink, batch) = unsafe {
        let sink = &*info.cast::<Sink>();
        let batch = (0..count)
            .map(|i| {
                let raw = CStr::from_ptr(*paths.cast::<*const c_char>().add(i));
                RawFsEvent {
                    id: *ids.add(i),
                    flags: *flags.add(i),
                    path: OsStr::from_bytes(raw.to_bytes()).into(),
                }
            })
            .collect();
        (sink, batch)
    };
    if sink.tx.send(batch).is_err() {
        CFRunLoop::get_current().stop();
    } else if let Some(wake) = &sink.wake {
        wake();
    }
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
    pub(crate) batches: Receiver<Batch>,
    run_loop: CFRunLoop,
    worker: Option<thread::JoinHandle<()>>,
}
impl Watch {
    /// # Errors
    /// Distinguishes timeout from stream disconnection.
    pub fn receive(&self, timeout: Duration) -> Result<Batch, crossbeam_channel::RecvTimeoutError> {
        self.batches.recv_timeout(timeout)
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
        let (tx, batches) = bounded(128);
        let (ready, started) = bounded(1);
        let worker = thread::Builder::new()
            .name("FSEvents".into())
            .spawn(move || run(&path, since, &Sink { tx, wake }, &ready))?;
        let run_loop = started.recv().map_err(io::Error::other)??;
        Ok(Self {
            batches,
            run_loop,
            worker: Some(worker),
        })
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.batches = crossbeam_channel::never();
        self.run_loop.stop();
        if let Some(h) = self.worker.take()
            && h.join().is_err()
        {
            eprintln!("FSEvents worker panicked");
        }
    }
}
fn run(path: &str, since: u64, sink: &Sink, ready: &Sender<io::Result<CFRunLoop>>) {
    let paths = CFArray::from_CFTypes(&[CFString::new(path)]);
    let mut context = Context {
        version: 0,
        info: ptr::from_ref(sink).cast_mut().cast(),
        retain: None,
        release: None,
        describe: None,
    };
    let run_loop = CFRunLoop::get_current();
    // SAFETY: The context borrows `sink` on this thread through invalidation. The
    // create-rule reference is released exactly once on the scheduling thread.
    // NoDefer | WatchRoot | FileEvents requests the C path-array callback ABI.
    unsafe {
        let stream = FSEventStreamCreate(
            ptr::null(),
            callback,
            &raw mut context,
            paths.as_concrete_TypeRef(),
            since,
            0.05,
            0x16,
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
