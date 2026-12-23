use super::{Chunk, Issues, ScanProgress, directory};
use crate::apfs::{self, Policy};
use fs_index::{EntryFlags, Metadata};
use std::{fs, io, os::unix::fs::MetadataExt, path::PathBuf, sync::atomic::Ordering::Relaxed};

pub(crate) enum Part {
    Begin(PathBuf, Metadata),
    Rows(Chunk),
    End(PathBuf),
    Vanished(u64),
    Missing(PathBuf),
    Failed(Option<(PathBuf, io::Error)>),
}

pub(crate) fn lower_priority() -> io::Result<()> {
    unsafe extern "C" {
        fn pthread_set_qos_class_self_np(class: u32, relative_priority: i32) -> i32;
        fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
    }
    // SAFETY: Darwin sys/qos.h declares QOS_CLASS_UTILITY as 0x11. Both
    // arguments are scalars and affect only this dedicated repair thread.
    let rc = unsafe { pthread_set_qos_class_self_np(0x11, 0) };
    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc));
    }
    // SAFETY: sys/resource.h defines DISK=0, THREAD=1 and UTILITY=4.
    if unsafe { setiopolicy_np(0, 1, 4) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
pub(crate) fn walk(
    root: PathBuf,
    policy: &Policy,
    progress: &ScanProgress,
    mut emit: impl FnMut(Part) -> io::Result<()>,
) -> io::Result<()> {
    let mut stack = vec![root];
    let mut buf = vec![0; 128 * 1024];
    while let Some(path) = stack.pop() {
        if progress.cancelled.load(Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let stat = match fs::symlink_metadata(&path) {
            Ok(m) if policy.accepts(m.dev()) => m,
            Ok(_) => {
                emit(Part::Missing(path))?;
                continue;
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                emit(Part::Vanished(1))?;
                emit(Part::Missing(path))?;
                continue;
            }
            Err(e) => {
                emit(Part::Failed(Some((path, e))))?;
                continue;
            }
        };
        let meta = apfs::metadata(&stat, policy);
        emit(Part::Begin(path.clone(), meta))?;
        if !stat.is_dir() || meta.flags.contains(EntryFlags::IS_DATALESS) {
            continue;
        }
        let mut issues = Issues::default();
        if let Err(e) = directory(
            &path,
            policy,
            progress,
            &mut buf,
            &mut issues,
            |chunk, children| {
                stack.extend(children);
                emit(Part::Rows(chunk))
            },
        ) {
            if progress.cancelled.load(Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) {
                emit(Part::Vanished(issues.vanished + 1))?;
                emit(Part::Missing(path))?;
                continue;
            }
            issues.errors.push((path.clone(), e));
        }
        if issues.vanished > 0 {
            emit(Part::Vanished(issues.vanished))?;
        }
        // Only complete enumeration can prove that unseen children disappeared.
        if issues.errors.is_empty() {
            emit(Part::End(path))?;
        } else {
            for issue in issues.errors {
                emit(Part::Failed(Some(issue)))?;
            }
        }
    }
    Ok(())
}
