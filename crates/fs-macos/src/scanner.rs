use crate::{
    apfs::{self, Policy},
    bulk,
};
use crossbeam_deque::{Steal, Stealer, Worker};
use fs_index::{EntryFlags as F, EntryId, Metadata, Volume, VolumeIndex};
use std::{
    ffi::OsStr,
    fs, io,
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
    thread,
};
#[derive(Default)]
pub struct ScanProgress {
    pub files_scanned: AtomicU64,
    pub dirs_scanned: AtomicU64,
    pub bytes_scanned: AtomicU64,
    pub permission_denied_count: AtomicU64,
    pub cancelled: AtomicBool,
}
pub struct Scan {
    pub index: VolumeIndex,
    pub errors: Vec<(PathBuf, io::Error)>,
    pub vanished: u64,
    pub excluded: u64,
}
struct Job {
    path: PathBuf,
    dir: usize,
}
struct Row {
    span: std::ops::Range<usize>,
    meta: Metadata,
    child: Option<usize>,
}
#[derive(Default)]
struct Batch {
    names: Vec<u8>,
    rows: Vec<Row>,
    ranges: Vec<(usize, std::ops::Range<usize>)>,
    errors: Vec<(PathBuf, io::Error)>,
    vanished: u64,
    excluded: u64,
}
struct Pool<'a> {
    progress: &'a ScanProgress,
    policy: &'a Policy,
    peers: Vec<Stealer<Job>>,
    pending: AtomicUsize,
    next: AtomicUsize,
    send: crossbeam_channel::Sender<bool>,
    recv: crossbeam_channel::Receiver<bool>,
}
impl Pool<'_> {
    fn issue(&self, b: &mut Batch, path: PathBuf, e: io::Error) {
        match e.kind() {
            io::ErrorKind::NotFound => {
                b.vanished += 1;
                return;
            }
            io::ErrorKind::PermissionDenied => {
                self.progress.permission_denied_count.fetch_add(1, Relaxed);
            }
            _ => (),
        }
        b.errors.push((path, e));
    }
    fn directory(
        &self,
        job: &Job,
        local: &Worker<Job>,
        b: &mut Batch,
        buf: &mut [u8],
    ) -> io::Result<()> {
        let dir = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC)
            .open(&job.path)?;
        bulk::read(&dir, buf, &self.progress.cancelled, |name, result| {
            let path = || job.path.join(OsStr::from_bytes(name));
            let (dev, mut meta) = match result {
                Ok(x) => x,
                Err(e) => {
                    self.issue(b, path(), e);
                    return;
                }
            };
            if !self.policy.accepts(dev) {
                b.excluded += 1;
                return;
            }
            meta.flags |= self.policy.device(dev);
            let child = if meta.flags.contains(F::IS_DIR) {
                let path = path();
                if self.policy.excluded(&path) {
                    b.excluded += 1;
                    return;
                }
                self.progress.dirs_scanned.fetch_add(1, Relaxed);
                if meta.flags.contains(F::IS_DATALESS) {
                    None
                } else {
                    let dir = self.next.fetch_add(1, Relaxed);
                    self.pending.fetch_add(1, Relaxed);
                    local.push(Job { path, dir });
                    self.send.send(true).expect("pool owns receiver");
                    Some(dir)
                }
            } else {
                self.progress.files_scanned.fetch_add(1, Relaxed);
                self.progress.bytes_scanned.fetch_add(meta.logical, Relaxed);
                None
            };
            let start = b.names.len();
            b.names.extend_from_slice(name);
            b.rows.push(Row {
                span: start..b.names.len(),
                meta,
                child,
            });
        })
    }
    fn run(&self, local: &Worker<Job>) -> Batch {
        let mut b = Batch::default();
        let mut buf = vec![0; 128 * 1024];
        while self.recv.recv().expect("pool owns sender") {
            // One token represents one published job. A concurrent steal can invalidate
            // a deque snapshot, in which case the outstanding token still owns work.
            let job = loop {
                if let Some(j) = local.pop() {
                    break j;
                }
                if let Some(j) = self.peers.iter().find_map(|p| match p.steal() {
                    Steal::Success(j) => Some(j),
                    Steal::Retry | Steal::Empty => None,
                }) {
                    break j;
                }
            };
            let start = b.rows.len();
            if !self.progress.cancelled.load(Relaxed)
                && let Err(e) = self.directory(&job, local, &mut b, &mut buf)
            {
                self.issue(&mut b, job.path, e);
            }
            b.ranges.push((job.dir, start..b.rows.len()));
            if self.pending.fetch_sub(1, Relaxed) == 1 {
                for _ in &self.peers {
                    self.send.send(false).expect("pool owns receiver");
                }
            }
        }
        b
    }
}
/// # Errors
/// Reports root access, cancellation and index failures. Partial traversal
/// errors remain attached to the returned scan.
pub fn scan(volume: Volume, progress: &ScanProgress) -> io::Result<Scan> {
    let policy = Policy::new(&volume.mount)?;
    scan_with(volume, progress, &policy)
}
pub(crate) fn scan_with(
    volume: Volume,
    progress: &ScanProgress,
    policy: &Policy,
) -> io::Result<Scan> {
    let m = fs::symlink_metadata(&volume.mount)?;
    if !m.is_dir() {
        return Err(io::Error::from(io::ErrorKind::NotADirectory));
    }
    let root = apfs::metadata(&m, policy);
    let workers: Vec<_> = (0..thread::available_parallelism()?.get().min(12))
        .map(|_| Worker::new_lifo())
        .collect();
    workers[0].push(Job {
        path: volume.mount.clone(),
        dir: 0,
    });
    let (send, recv) = crossbeam_channel::unbounded();
    send.send(true).map_err(io::Error::other)?;
    let pool = Pool {
        progress,
        policy,
        peers: workers.iter().map(Worker::stealer).collect(),
        pending: AtomicUsize::new(1),
        next: AtomicUsize::new(1),
        send,
        recv,
    };
    let batches = thread::scope(|s| {
        workers
            .into_iter()
            .map(|w| {
                let pool = &pool;
                s.spawn(move || pool.run(&w))
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().expect("scan worker"))
            .collect::<Vec<_>>()
    });
    if progress.cancelled.load(Relaxed) {
        return Err(io::Error::from(io::ErrorKind::Interrupted));
    }
    merge(volume, root, pool.next.load(Relaxed), batches)
}
fn merge(volume: Volume, root: Metadata, count: usize, batches: Vec<Batch>) -> io::Result<Scan> {
    let mut ranges = vec![(0, 0..0); count];
    for (i, b) in batches.iter().enumerate() {
        for (dir, range) in &b.ranges {
            ranges[*dir] = (i, range.clone());
        }
    }
    let mut parents = vec![EntryId::ROOT; count];
    let entries: usize = batches.iter().map(|b| b.rows.len()).sum();
    if entries >= u32::MAX as usize {
        return Err(io::Error::other("volume exceeds entry limit"));
    }
    let bytes = batches.iter().map(|b| b.names.len()).sum();
    let mut next = 0u32;
    let rows = ranges
        .into_iter()
        .enumerate()
        .flat_map(|(dir, (i, r))| {
            let b = &batches[i];
            b.rows[r].iter().map(move |row| (dir, b, row))
        })
        .map(|(dir, b, row)| {
            next += 1;
            if let Some(child) = row.child {
                parents[child] = EntryId(next);
            }
            (parents[dir], &b.names[row.span.clone()], row.meta)
        });
    let index = VolumeIndex::build(volume, root, (entries, bytes), rows)?;
    let mut scan = Scan {
        index,
        errors: vec![],
        vanished: 0,
        excluded: 0,
    };
    for b in batches {
        scan.errors.extend(b.errors);
        scan.vanished += b.vanished;
        scan.excluded += b.excluded;
    }
    Ok(scan)
}
