use super::{Loaded, diag::Log, trash_store};
use anyhow::Result;
use fs_index::VolumeId;
use fs_macos::{
    apfs, coordinator::IndexCoordinator, fsevents::WakeCallback, scanner::ScanProgress,
    volumes::Mount,
};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

pub(super) struct LoadOptions<'a> {
    pub home: &'a Path,
    pub scoped: bool,
    pub fresh: bool,
    pub progress: &'a ScanProgress,
    pub wake: WakeCallback,
    pub excluded: &'a [PathBuf],
    pub scope: &'a apfs::AccessScope,
    pub log: &'a Log,
}

pub(in crate::engine) fn snapshot_cache_path(
    home: &Path,
    uuid: &str,
    mount: &Path,
    scoped: bool,
    excluded: &[PathBuf],
    scope: &apfs::AccessScope,
) -> PathBuf {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut name = uuid.to_owned();
    if scoped {
        let mut h = DefaultHasher::new();
        mount.hash(&mut h);
        name = format!("{name}-{:016x}", h.finish());
    }
    // Distinct coverage policies cannot safely share a replay cursor.
    if !excluded.is_empty() {
        let mut hash = DefaultHasher::new();
        excluded.hash(&mut hash);
        name = format!("{name}-exclude-{:016x}", hash.finish());
    }
    if !scope.approved.is_empty() || scope.include_media_libraries {
        let mut hash = DefaultHasher::new();
        scope.hash(&mut hash);
        name = format!("{name}-scope-{:016x}", hash.finish());
    }
    fs_index::snapshot::cache_path(home, &name)
}

pub(super) fn load(id: VolumeId, mount: &Mount, options: LoadOptions<'_>) -> Result<Loaded> {
    use std::os::unix::fs::MetadataExt;
    let LoadOptions {
        home,
        scoped,
        fresh,
        progress,
        wake,
        excluded,
        scope,
        log,
    } = options;
    let start = Instant::now();
    let volume = apfs::volume(id, &mount.path)?;
    anyhow::ensure!(
        volume.mount == mount.path,
        "Index root changed before scanning"
    );
    let cache = snapshot_cache_path(home, &volume.uuid, &volume.mount, scoped, excluded, scope);
    let data_device = if volume.mount == Path::new("/") {
        std::fs::metadata("/System/Volumes/Data")?.dev()
    } else {
        mount.device
    };
    let had_cache = !fresh && cache.try_exists()?;
    let mut coordinator = IndexCoordinator::configured_with_scope(
        volume,
        (!fresh).then_some(cache.as_path()),
        progress,
        Some(wake),
        excluded,
        scope,
    )?;
    let saved_trash = match trash_store::load(home) {
        Ok(items) => items,
        Err(error) => {
            crate::logging::warn("trash_state", &error.to_string());
            Vec::new()
        }
    };
    let restored_index = coordinator.reconcile_trashed(&saved_trash);
    let cold = !had_cache || coordinator.discarded.is_some() || restored_index;
    log.info(|| {
        let profile = if fresh {
            "manual"
        } else if cold {
            "initial"
        } else {
            "snapshot"
        };
        json!({
            "event":"load", "volume":id.0, "path":mount.path.display().to_string(),
            "profile":profile, "entries":coordinator.index.count(),
            "errors":coordinator.scan_errors.len(), "vanished":coordinator.vanished,
            "sample":coordinator.scan_errors.first().map(|(p,e)|format!("{}: {e}",p.display())),
            "discarded":coordinator.discarded, "elapsed_ms":start.elapsed().as_millis()
        })
    });
    Ok(Loaded {
        cold,
        coordinator,
        cache,
        device: mount.device,
        data_device,
    })
}
