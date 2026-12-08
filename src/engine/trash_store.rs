use fs_macos::actions::TrashedItem;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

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

pub(super) fn load(home: &Path) -> Vec<TrashedItem> {
    let path = store_path(home);
    let Ok(bytes) = fs::read(&path) else {
        return Vec::new();
    };
    let Ok(items) = serde_json::from_slice::<Vec<StoredItem>>(&bytes) else {
        return Vec::new();
    };
    items
        .into_iter()
        .map(|s| TrashedItem {
            original_path: s.original_path,
            trash_path: s.trash_path,
            inode: s.inode,
            device: s.device,
            created: s.created,
        })
        .collect()
}

pub(super) fn save(home: &Path, items: &[TrashedItem]) {
    let path = store_path(home);
    if items.is_empty() {
        let _ = fs::remove_file(&path);
        return;
    }
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let stored: Vec<StoredItem> = items
        .iter()
        .map(|i| StoredItem {
            original_path: i.original_path.clone(),
            trash_path: i.trash_path.clone(),
            inode: i.inode,
            device: i.device,
            created: i.created,
        })
        .collect();
    let Ok(data) = serde_json::to_vec(&stored) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, &data).is_ok() && fs::rename(&tmp, &path).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}
