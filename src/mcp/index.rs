use super::{Client, Permissions, View};
use crate::{
    browser,
    engine::{Catalog, Loaded},
    unified::{Depth, Location, Scope},
};
use anyhow::{Context, Result, ensure};
use fs_index::{EntryFlags as Flags, EntryId as Id, GlobalEntryId as Key, VolumeId, VolumeIndex};
use fs_macos::{
    coordinator::State,
    permissions::ProtectedFolder,
    volumes::{self, Mount, VolumeErrorKind},
};
use fs_query::executor::Generation;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{RwLockReadGuard, atomic::Ordering},
};

const MISSING: &str = "Path unavailable in the authorized index. Check folira_status for loaded roots and excluded_standard_folders, then use an exact indexed path.";

fn complete(loaded: &Loaded, access: &Permissions) -> bool {
    let c = &loaded.coordinator;
    if let Some(folder) = &access.folder {
        c.complete_under(folder.display_path())
    } else {
        c.complete() && c.state == State::Live
    }
}

fn live_volume(expected: &Mount) -> Result<Value, VolumeErrorKind> {
    let current = volumes::inspect(&expected.path).map_err(|e| volumes::classify_error(&e))?;
    // An ejected drive's path may now resolve to its parent or a different drive.
    if current.device != expected.device || current.path != expected.path {
        return Err(VolumeErrorKind::Unavailable);
    }
    Ok(json!({
        "filesystem": current.fs_type,
        "capacity_bytes": current.total,
        "available_bytes": current.available,
        "read_only": current.read_only
    }))
}

fn excluded_standard_folders(loaded: &Loaded, root: &Path, home: &Path) -> Vec<&'static str> {
    // Policy skips happen before traversal and never enter the permission denial ledger.
    // Return only standard categories inside the grant, without probing their contents.
    ProtectedFolder::ALL
        .into_iter()
        .filter(|folder| {
            let path = folder.path(home);
            path.starts_with(root) && !loaded.coordinator.covers(&path)
        })
        .map(ProtectedFolder::key)
        .collect()
}

pub(super) struct Index<'a> {
    pub epoch: u64,
    folder_id: Option<Id>,
    pub catalog: RwLockReadGuard<'a, Catalog>,
    pub view: View,
    pub access: &'a Permissions,
    pub enabled: Vec<VolumeId>,
    pub incomplete: bool,
}

impl Client {
    pub fn index(&self) -> Result<Index<'_>> {
        let view = self.backend.view.read().expect("MCP view").clone();
        let catalog = self.backend.catalog.read().expect("catalog");
        self.backend.validate(catalog.policy, view.revision)?;
        let mut enabled = Vec::new();
        let mut incomplete = false;
        for root in &view.roots {
            if let Some(folder) = &self.access.folder
                && folder.root.mount != root.mount.path.as_os_str().as_encoded_bytes()
            {
                continue;
            }
            let Some(loaded) = catalog.volumes.get(&root.id) else {
                incomplete = true;
                continue;
            };
            if loaded.coordinator.state == State::NeedsRescan || root.failure.is_some() {
                incomplete = true;
                continue;
            }
            incomplete |= root.progress.is_some() || !complete(loaded, &self.access);
            enabled.push(root.id);
        }
        let mut folder_id = None;
        if let Some(folder) = &self.access.folder {
            // Bookmarks follow renames. A grant stays bound to both the path and the original object.
            if let Ok(key) = folder.resolve(&catalog)
                && enabled.contains(&key.volume)
                && let v = catalog.volumes[&key.volume].index()
                && folder.display_path() == browser::path(v, key.entry)
                && !v.is_trashed(key.entry)
            {
                enabled.retain(|id| *id == key.volume);
                folder_id = Some(key.entry);
            } else {
                enabled.clear();
                incomplete = true;
            }
        }
        let index = Index {
            epoch: self.backend.epoch,
            folder_id,
            catalog,
            view,
            access: &self.access,
            enabled,
            incomplete,
        };
        Ok(index)
    }
}

impl Index<'_> {
    pub fn loaded(&self, id: VolumeId) -> Result<&Loaded> {
        ensure!(self.enabled.contains(&id), MISSING);
        Ok(&self.catalog.volumes[&id])
    }

    pub fn require_ready(&self) -> Result<()> {
        ensure!(
            !self.view.paused,
            "Folira indexing is paused. Open Folira and grant disk access or select authorized folders."
        );
        ensure!(
            !self.enabled.is_empty(),
            "No authorized index is ready. Check folira_status."
        );
        Ok(())
    }

    pub fn scope(&self) -> Scope {
        match &self.access.folder {
            Some(folder) => Scope::Folder(folder.clone(), Depth::Recursive),
            None => Scope::Global,
        }
    }

    pub fn allows(&self, path: &Path) -> bool {
        self.access
            .folder
            .as_ref()
            .is_none_or(|loc| path.starts_with(loc.display_path()))
            && self
                .enabled
                .iter()
                .any(|id| self.catalog.volumes[id].coordinator.covers(path))
    }

    pub fn key(&self, path: &str) -> Result<Key> {
        let path = Path::new(path);
        ensure!(self.allows(path), MISSING);
        find(&self.catalog, self.enabled.iter().copied(), path)
    }

    pub fn status(self, cancel: &Generation) -> Result<Value> {
        let home = std::env::home_dir();
        let snapshots = self
            .view
            .roots
            .iter()
            .filter_map(|root| {
                let path = if let Some(folder) = &self.access.folder {
                    if folder.root.mount != root.mount.path.as_os_str().as_encoded_bytes() {
                        return None;
                    }
                    folder.display_path()
                } else {
                    &root.mount.path
                };
                let mut result =
                    json!({"path":path.to_string_lossy(),"ready":self.enabled.contains(&root.id)});
                if let Some(progress) = &root.progress {
                    result["state"] = "scanning".into();
                    if self.access.folder.is_none() {
                        result["files_scanned"] =
                            progress.files_scanned.load(Ordering::Relaxed).into();
                        result["folders_scanned"] =
                            progress.dirs_scanned.load(Ordering::Relaxed).into();
                    }
                } else if self.access.folder.is_some() && self.folder_id.is_none() {
                    result["state"] = "unavailable".into();
                } else if let Some(reason) = &root.failure {
                    result["state"] = "failed".into();
                    result["error"] = reason.as_str().into();
                } else if let Some(loaded) = self.catalog.volumes.get(&root.id) {
                    let v = loaded.index();
                    let c = &loaded.coordinator;
                    if let Some(home) = &home {
                        let skipped = excluded_standard_folders(loaded, path, home);
                        if !skipped.is_empty() {
                            result["excluded_standard_folders"] = json!(skipped);
                        }
                    }
                    result["state"] = match c.state {
                        State::CatchingUp => "catching_up",
                        State::Live => "live",
                        State::NeedsRescan => "needs_rescan",
                    }
                    .into();
                    let id = if let Some(id) = self.folder_id {
                        id
                    } else {
                        result["permission_denials"] = c.denials.unique_count().into();
                        result["scan_errors"] = c.scan_errors.len().into();
                        Id::ROOT
                    };
                    result["coverage_known"] = c.coverage_known.into();
                    result["index_instance"] = v.revision().0.to_string().into();
                    let totals = v.totals(id);
                    result["files"] = totals.files.into();
                    result["folders"] = totals.dirs.into();
                    result["logical_bytes"] = totals.logical.into();
                    result["allocated_bytes"] = totals.allocated.into();
                    result["complete"] = complete(loaded, self.access).into();
                } else {
                    result["state"] = "waiting".into();
                }
                Some((result, &root.mount))
            })
            .collect::<Vec<_>>();
        // The UI stops polling while hidden. Sample on demand after releasing
        // the catalog so a slow volume never blocks index updates.
        drop(self.catalog);
        let mut incomplete = self.incomplete || self.enabled.is_empty();
        let mut roots = Vec::with_capacity(snapshots.len());
        for (mut root, mount) in snapshots {
            if self.access.folder.is_none() {
                cancel.check(0)?;
                root["volume"] = match live_volume(mount) {
                    Ok(volume) => volume,
                    Err(reason) => {
                        incomplete = true;
                        json!({"capacity_bytes":null,"available_bytes":null,"error":format!("{reason:?}")})
                    }
                };
            }
            roots.push(root);
        }
        if roots.is_empty()
            && let Some(folder) = &self.access.folder
        {
            roots.push(json!({"path":folder.display_path().to_string_lossy(),"ready":false,"state":"unavailable"}));
        }
        Ok(json!({
            "version":super::VERSION,
            "mode":"desktop","desktop_pid":std::process::id(),
            "ready":!self.enabled.is_empty(), "incomplete":incomplete,
            "roots":roots,
            "permissions":{"content":self.access.content, "events":self.access.events,
                "library":self.access.desktop.library, "show_search":self.access.desktop.show, "save_bookmarks":self.access.desktop.save}
        }))
    }
}

fn find(c: &Catalog, enabled: impl Iterator<Item = VolumeId>, path: &Path) -> Result<Key> {
    let loaded = enabled
        .filter_map(|id| c.volumes.get(&id))
        .filter(|l| l.coordinator.state != State::NeedsRescan && l.coordinator.covers(path))
        .max_by_key(|l| l.index().volume.mount.as_os_str().len())
        .context(MISSING)?;
    let v = loaded.index();
    let suffix = path.strip_prefix(&v.volume.mount)?;
    let entry = suffix
        .iter()
        .try_fold(Id::ROOT, |parent, name| {
            v.child(parent, name.as_encoded_bytes())
        })
        .context(MISSING)?;
    Ok(Key {
        volume: v.volume.id,
        entry,
    })
}

pub(crate) fn authorize_folder(
    c: &Catalog,
    enabled: impl Iterator<Item = VolumeId>,
    path: &Path,
) -> Result<Location> {
    let key = find(c, enabled, path)?;
    let v = c.volumes[&key.volume].index();
    ensure!(v.is_dir(key.entry) && !v.is_trashed(key.entry), MISSING);
    let location = Location::at(v, key.entry);
    location.resolve(c).map_err(|_| anyhow::anyhow!(MISSING))?;
    Ok(location)
}

pub(super) fn entry(v: &VolumeIndex, id: Id) -> Value {
    let flags = v.flags(id);
    let mut result = json!({
        "type":if v.is_dir(id) { "folder" } else if flags.contains(Flags::IS_SYMLINK) {"symlink"} else {"file"},
        "logical_bytes":v.logical(id), "allocated_bytes":v.allocated(id),
        "modified_unix":v.modified(id), "created_unix":v.created(id)
    });
    if v.is_dir(id) {
        let totals = v.totals(id);
        result["files"] = totals.files.into();
        result["folders"] = totals.dirs.into();
        result["children"] = v.child_count(id).into();
    }
    for (flag, name) in [
        (Flags::IS_HIDDEN, "hidden"),
        (Flags::IS_DATALESS, "dataless"),
        (Flags::IS_PACKAGE, "package"),
        (Flags::MULTILINK, "hard_link"),
        (Flags::IS_HARDLINK_DUP, "allocation_counted_elsewhere"),
        (Flags::TRASHED, "trashed"),
    ] {
        if flags.contains(flag) {
            result[name] = true.into();
        }
    }
    // Move the path buffer into the response. Most paths fit the initial
    // reservation, and only invalid UTF-8 needs a replacement string.
    let mut bytes = Vec::with_capacity(128);
    v.write_path(id, false, &mut bytes);
    let path = match String::from_utf8(bytes) {
        Ok(path) => path,
        Err(error) => {
            result["lossy_path"] = true.into();
            String::from_utf8_lossy(error.as_bytes()).into_owned()
        }
    };
    result["path"] = Value::String(path);
    result
}

#[test]
fn response_paths_preserve_long_unicode_and_mark_only_invalid_bytes() -> anyhow::Result<()> {
    use fs_index::{Metadata, Volume};
    let mut v = VolumeIndex::new(
        Volume {
            id: VolumeId(0),
            name: "Test".into(),
            mount: "/".into(),
            uuid: "test".into(),
        },
        Metadata::default(),
    )?;
    let mut parent = Id::ROOT;
    let mut path = String::new();
    for i in 0..20 {
        let name = format!("归档目录-{i}");
        parent = v.insert(
            parent,
            name.as_bytes(),
            Metadata {
                inode: i + 2,
                flags: Flags::IS_DIR,
                ..Metadata::default()
            },
        )?;
        path.push('/');
        path.push_str(&name);
    }
    let good = v.insert(parent, "Résumé.rs".as_bytes(), Metadata::default())?;
    let bad = v.insert(parent, b"non-\xff.txt", Metadata::default())?;
    let item = entry(&v, good);
    assert_eq!(item["path"], format!("{path}/Résumé.rs"));
    assert!(item.get("lossy_path").is_none());
    let other = entry(&v, bad);
    assert_eq!(other["path"], format!("{path}/non-�.txt"));
    assert_eq!(other["lossy_path"], true);
    assert_eq!(entry(&v, Id::ROOT)["path"], "/");
    Ok(())
}
