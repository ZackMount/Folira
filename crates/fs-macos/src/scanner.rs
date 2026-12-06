use crate::{
    apfs::{self, Policy},
    bulk,
};
use crossbeam_deque::{Steal, Stealer, Worker};
use fs_index::{EntryFlags as F, EntryId, Metadata, Volume, VolumeIndex};
use std::{
    ffi::OsStr,
    fs, io,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
    thread,
};
pub(crate) mod background;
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
pub(crate) const PAGE: usize = 256;
// Only directories need child job IDs. Keeping them separately leaves a 48-byte
// row with the full Darwin timestamps and sizes, including sparse files.
struct Row {
    inode: u64,
    logical: u64,
    allocated: u64,
    modified: i64,
    created: i64,
    offset: u32,
    len: u16,
    flags: F,
}
#[derive(Default)]
pub(crate) struct Chunk {
    names: Vec<u8>,
    rows: Vec<Row>,
}
impl Chunk {
    fn push(&mut self, name: &[u8], m: Metadata) -> io::Result<()> {
        let len = u16::try_from(name.len()).map_err(io::Error::other)?;
        self.rows.push(Row {
            inode: m.inode,
            logical: m.logical,
            allocated: m.allocated,
            modified: m.modified,
            created: m.created,
            offset: self.names.len() as u32,
            len,
            flags: m.flags,
        });
        self.names.extend_from_slice(name);
        Ok(())
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn get(&self, i: usize) -> (&[u8], Metadata) {
        let r = &self.rows[i];
        let start = r.offset as usize;
        (
            &self.names[start..start + r.len as usize],
            Metadata {
                inode: r.inode,
                logical: r.logical,
                allocated: r.allocated,
                modified: r.modified,
                created: r.created,
                flags: r.flags,
            },
        )
    }
}
#[derive(Default)]
struct Issues {
    errors: Vec<(PathBuf, io::Error)>,
    vanished: u64,
    excluded: u64,
}
impl Issues {
    fn record(&mut self, path: PathBuf, e: io::Error, progress: &ScanProgress) {
        match e.kind() {
            io::ErrorKind::NotFound => {
                self.vanished += 1;
                return;
            }
            io::ErrorKind::PermissionDenied => {
                progress.permission_denied_count.fetch_add(1, Relaxed);
            }
            _ => (),
        }
        self.errors.push((path, e));
    }
}
fn directory(
    path: &Path,
    policy: &Policy,
    progress: &ScanProgress,
    buf: &mut [u8],
    issues: &mut Issues,
    mut emit: impl FnMut(Chunk, Vec<PathBuf>) -> io::Result<()>,
) -> io::Result<()> {
    let dir = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC)
        .open(path)?;
    let mut chunk = Chunk::default();
    let mut children = Vec::new();
    let check_firmlinks = policy.may_have_firmlink_children(path);
    let result = bulk::read(&dir, buf, &progress.cancelled, |name, result| {
        let component = OsStr::from_bytes(name);
        let (dev, mut meta) = match result {
            Ok(x) => x,
            Err(e) => {
                issues.record(path.join(component), e, progress);
                return Ok(());
            }
        };
        if !policy.accepts(dev) || policy.excludes_child(path, component) {
            issues.excluded += 1;
            return Ok(());
        }
        meta.flags |= policy.device(dev);
        if meta.flags.contains(F::IS_DIR) {
            let sub = path.join(component);
            if policy.excluded(&sub) {
                issues.excluded += 1;
                return Ok(());
            }
            if check_firmlinks && policy.needs_lstat(path, &sub) {
                match fs::symlink_metadata(&sub) {
                    Ok(stat) if policy.accepts(stat.dev()) => {
                        meta = apfs::metadata(&stat, policy);
                    }
                    Ok(_) => {
                        issues.excluded += 1;
                        return Ok(());
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        issues.vanished += 1;
                        return Ok(());
                    }
                    Err(e) => {
                        issues.record(sub, e, progress);
                        return Ok(());
                    }
                }
            }
            if meta.flags.contains(F::IS_DIR) {
                progress.dirs_scanned.fetch_add(1, Relaxed);
                if !meta.flags.contains(F::IS_DATALESS) {
                    children.push(sub);
                }
            } else {
                progress.files_scanned.fetch_add(1, Relaxed);
                progress.bytes_scanned.fetch_add(meta.logical, Relaxed);
            }
        } else {
            progress.files_scanned.fetch_add(1, Relaxed);
            progress.bytes_scanned.fetch_add(meta.logical, Relaxed);
        }
        chunk.push(name, meta)?;
        if chunk.len() == PAGE {
            emit(std::mem::take(&mut chunk), std::mem::take(&mut children))?;
        }
        Ok(())
    });
    if chunk.len() > 0 && !progress.cancelled.load(Relaxed) {
        emit(chunk, children)?;
    }
    result
}
struct Job {
    path: PathBuf,
    dir: usize,
}
struct Page {
    parent: usize,
    first_child: usize,
    chunk: Chunk,
}
struct Pool<'a> {
    progress: &'a ScanProgress,
    policy: &'a Policy,
    peers: Vec<Stealer<Job>>,
    aborted: AtomicBool,
    pending: AtomicUsize,
    next: AtomicUsize,
    send: crossbeam_channel::Sender<bool>,
    recv: crossbeam_channel::Receiver<bool>,
}
impl Pool<'_> {
    fn run(&self, local: &Worker<Job>, pages: &crossbeam_channel::Sender<Page>) -> Issues {
        let mut issues = Issues::default();
        let mut buf = vec![0; 128 * 1024];
        while self.recv.recv().expect("pool owns sender") {
            // A token owns one job even when a concurrent steal invalidates the deque snapshot.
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

            if !self.aborted.load(Relaxed)
                && !self.progress.cancelled.load(Relaxed)
                && let Err(e) = directory(
                    &job.path,
                    self.policy,
                    self.progress,
                    &mut buf,
                    &mut issues,
                    |chunk, children| {
                        let first_child = self.next.fetch_add(children.len(), Relaxed);
                        // Publish the parent page before making descendants stealable.
                        // FIFO order then guarantees their parent IDs exist at merge time.
                        pages
                            .send(Page {
                                parent: job.dir,
                                first_child,
                                chunk,
                            })
                            .map_err(|_| io::ErrorKind::Interrupted)?;
                        self.pending.fetch_add(children.len(), Relaxed);
                        for (dir, path) in (first_child..).zip(children) {
                            local.push(Job { path, dir });
                            self.send.send(true).expect("pool owns receiver");
                        }
                        Ok(())
                    },
                )
            {
                issues.record(job.path, e, self.progress);
            }
            if self.pending.fetch_sub(1, Relaxed) == 1 {
                for _ in &self.peers {
                    self.send.send(false).expect("pool owns receiver");
                }
            }
        }
        issues
    }
}
/// # Errors
/// Reports root access, cancellation and index failures.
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
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let root = apfs::metadata(&m, policy);
    let workers: Vec<_> = (0..thread::available_parallelism()?.get().min(8))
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
        aborted: AtomicBool::new(false),
        pending: AtomicUsize::new(1),
        next: AtomicUsize::new(1),
        send,
        recv,
    };
    let mut index = VolumeIndex::new(volume, root)?;
    let mut issues = Issues::default();
    thread::scope(|scope| -> io::Result<()> {
        let (tx, rx) = crossbeam_channel::bounded(32);
        let jobs: Vec<_> = workers
            .into_iter()
            .map(|worker| {
                let pool = &pool;
                let tx = tx.clone();
                scope.spawn(move || pool.run(&worker, &tx))
            })
            .collect();
        drop(tx);
        let mut parents = vec![EntryId::ROOT];
        for Page {
            parent,
            first_child,
            chunk,
        } in rx
        {
            let mut child = first_child;
            for i in 0..chunk.len() {
                let (name, meta) = chunk.get(i);
                let id = index
                    .append_scanned(parents[parent], name, meta)
                    .inspect_err(|_| pool.aborted.store(true, Relaxed))?;
                if meta.flags.contains(F::IS_DIR) && !meta.flags.contains(F::IS_DATALESS) {
                    if parents.len() <= child {
                        parents.resize(child + 1, EntryId::ROOT);
                    }
                    parents[child] = id;
                    child += 1;
                }
            }
        }
        for job in jobs {
            let batch = job.join().expect("scan worker");
            issues.errors.extend(batch.errors);
            issues.vanished += batch.vanished;
            issues.excluded += batch.excluded;
        }
        Ok(())
    })?;
    if progress.cancelled.load(Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    index.finish_build();
    Ok(Scan {
        index,
        errors: issues.errors,
        vanished: issues.vanished,
        excluded: issues.excluded,
    })
}
