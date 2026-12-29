use super::Worker;
use fs_macos::{actions::TrashedItem, coordinator::TrashEdit};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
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

#[derive(Default)]
pub(super) struct Pending {
    first: Option<Instant>,
    // The coordinator can disappear before a failed write is retried. Keep
    // only changed paths, grouped by device even for overlapping scopes.
    edits: BTreeMap<u64, BTreeMap<PathBuf, Change>>,
}

enum Change {
    // A new assignment supersedes the stored value even if it is subsequently cleared.
    Replace(Option<TrashedItem>),
    // Overlapping scopes can deliver an old removal after another object took its place.
    ForgetIf(TrashedItem),
}

impl Pending {
    pub(super) fn record(&mut self, edits: Vec<TrashEdit>) {
        for edit in edits {
            match edit {
                TrashEdit::Store(item) => {
                    self.edits
                        .entry(item.device)
                        .or_default()
                        .insert(item.original_path.clone(), Change::Replace(Some(item)));
                }
                TrashEdit::Forget(item) => {
                    let entries = self.edits.entry(item.device).or_default();
                    match entries.get_mut(&item.original_path) {
                        Some(Change::Replace(current)) if current.as_ref() == Some(&item) => {
                            *current = None;
                        }
                        Some(_) => (),
                        None => {
                            entries.insert(item.original_path.clone(), Change::ForgetIf(item));
                        }
                    }
                }
            }
        }
    }

    pub(super) fn schedule(&mut self) {
        self.first.get_or_insert_with(Instant::now);
    }

    fn merge(&self, mut items: Vec<TrashedItem>) -> Vec<TrashedItem> {
        items.retain(|item| {
            match self
                .edits
                .get(&item.device)
                .and_then(|by_path| by_path.get(&item.original_path))
            {
                Some(Change::Replace(_)) => false,
                Some(Change::ForgetIf(old)) => old != item,
                None => true,
            }
        });
        items.extend(self.edits.values().flat_map(|m| m.values()).filter_map(
            |change| match change {
                Change::Replace(item) => item.clone(),
                Change::ForgetIf(_) => None,
            },
        ));
        items
    }
}

impl Worker {
    pub(super) fn save_trash_changes(&mut self) {
        if let Err(error) = self.flush_trash() {
            self.notify(super::Notice::Error(error.to_string()));
        }
    }

    pub(super) fn trash_delay(&self) -> Option<Duration> {
        self.trash_write
            .first
            .map(|start| WRITE_INTERVAL.saturating_sub(start.elapsed()))
    }

    pub(super) fn flush_trash(&mut self) -> io::Result<()> {
        if self.trash_write.edits.is_empty() {
            return Ok(());
        }
        // Disarm the timer, but retain the edits on error. A new receipt, a
        // volume transition or shutdown retries without a busy loop.
        self.trash_write.first = None;
        let items = match load(&self.home) {
            Ok(items) => items,
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                crate::logging::warn("trash_state", &e.to_string());
                Vec::new()
            }
            Err(error) => return Err(error),
        };
        save(&self.home, self.trash_write.merge(items))?;
        self.trash_write.edits.clear();
        Ok(())
    }
}

#[test]
fn pending_edits_follow_the_device_path_and_exact_assignment() {
    let original = TrashedItem {
        original_path: "/project".into(),
        trash_path: "/staging/one".into(),
        device: 7,
        inode: 21,
        created: 3,
    };
    let other_volume = TrashedItem {
        device: 8,
        ..original.clone()
    };
    let child = TrashedItem {
        original_path: "/project/sub".into(),
        inode: 22,
        ..original.clone()
    };
    let replacement = TrashedItem {
        trash_path: "/staging/two".into(),
        inode: 50,
        ..original.clone()
    };
    let stored = vec![other_volume.clone(), child.clone(), original.clone()];
    let mut dirty = Pending::default();
    dirty.record(vec![TrashEdit::Forget(original.clone())]);
    assert_eq!(
        dirty.merge(vec![replacement.clone()]),
        std::slice::from_ref(&replacement)
    );
    assert_eq!(
        dirty.merge(stored.clone()),
        [other_volume.clone(), child.clone()]
    );

    dirty.record(vec![
        TrashEdit::Store(replacement.clone()),
        TrashEdit::Forget(original),
    ]);
    assert_eq!(
        dirty.merge(stored.clone()),
        [other_volume.clone(), child.clone(), replacement.clone()]
    );
    dirty.record(vec![
        TrashEdit::Forget(replacement),
        TrashEdit::Forget(child),
    ]);
    assert_eq!(dirty.merge(stored), [other_volume]);
}
