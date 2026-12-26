use super::Worker;
use fs_macos::actions::TrashedItem;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

const WRITE_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Serialize, Deserialize)]
struct StoredItem {
    original_path: PathBuf,
    trash_path: PathBuf,
    inode: u64,
    device: u64,
    created: i64,
}

fn store_path(home: &Path) -> PathBuf {
    home.join("Library/Application Support/Folira/trash_state.json")
}

pub(super) fn load(home: &Path) -> io::Result<Vec<TrashedItem>> {
    let bytes = match fs::read(store_path(home)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let items: Vec<StoredItem> = serde_json::from_slice(&bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(items
        .into_iter()
        .map(|s| TrashedItem {
            original_path: s.original_path,
            trash_path: s.trash_path,
            inode: s.inode,
            device: s.device,
            created: s.created,
        })
        .collect())
}

pub(super) fn save(home: &Path, items: Vec<TrashedItem>) -> io::Result<()> {
    let path = store_path(home);
    if items.is_empty() {
        return match fs::remove_file(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    }
    let stored: Vec<StoredItem> = items
        .into_iter()
        .map(|i| StoredItem {
            original_path: i.original_path,
            trash_path: i.trash_path,
            inode: i.inode,
            device: i.device,
            created: i.created,
        })
        .collect();
    let data = serde_json::to_vec(&stored).map_err(io::Error::other)?;
    crate::persistence::replace(&path, &data)
}

impl Worker {
    pub(super) fn save_trash_changes(&mut self) {
        if let Err(error) = self.flush_trash() {
            self.notify(super::Notice::Error(error.to_string()));
        }
    }

    pub(super) fn trash_delay(&self) -> Option<Duration> {
        self.trash_write
            .map(|t| WRITE_INTERVAL.saturating_sub(t.elapsed()))
    }

    // The deadline is measured from the first receipt so a continuous batch
    // cannot starve persistence. Shutdown flushes the last partial batch.
    pub(super) fn flush_trash(&mut self) -> io::Result<()> {
        if self.trash_write.take().is_none() {
            return Ok(());
        }
        let mut items = match load(&self.home) {
            Ok(items) => items,
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                crate::logging::warn("trash_state", &e.to_string());
                Vec::new()
            }
            Err(error) => return Err(error),
        };
        {
            let c = self.catalog.read().expect("catalog");
            // Don't discard mappings on disconnected or still-loading volumes.
            items.retain(|item| {
                !c.volumes.values().any(|v| {
                    (v.device == item.device || v.data_device == item.device)
                        && v.coordinator.covers(&item.original_path)
                })
            });
            items.extend(
                c.volumes
                    .values()
                    .flat_map(|v| v.coordinator.tracked_trashed()),
            );
        }
        save(&self.home, items)
    }
}
