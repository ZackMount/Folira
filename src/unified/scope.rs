use crate::{
    browser::{Selection, chain},
    disk::Request,
    engine::{Catalog, Filter, Loaded},
};
use fs_index::{EntryFlags, EntryId as Id, GlobalEntryId as Key, VolumeId, VolumeIndex};
use fs_macos::coordinator::State;
use fs_query::executor::Domain;
use serde::{Deserialize, Serialize};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
struct Identity {
    inode: u64,
    created: i64,
    data: bool,
    directory: bool,
}
impl Identity {
    fn at(v: &VolumeIndex, id: Id) -> Self {
        let meta = v.metadata(id);
        Self {
            inode: meta.inode,
            created: meta.created,
            data: meta.flags.contains(EntryFlags::DATA_DEVICE),
            directory: v.is_dir(id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Root {
    pub uuid: String,
    pub mount: Vec<u8>,
    identity: Identity,
}
impl Root {
    pub fn capture(v: &VolumeIndex) -> Self {
        Self {
            uuid: v.volume.uuid.clone(),
            mount: v.volume.mount.as_os_str().as_bytes().to_vec(),
            identity: Identity::at(v, Id::ROOT),
        }
    }
    /// # Errors
    /// Reports missing, replaced or inaccessible indexed objects.
    pub fn resolve(&self, c: &Catalog) -> Result<VolumeId, Unavailable> {
        let loaded = c
            .volumes
            .values()
            .find(|loaded| {
                let v = loaded.index();
                v.volume.uuid == self.uuid && v.volume.mount.as_os_str().as_bytes() == self.mount
            })
            .ok_or(Unavailable::Offline)?;
        let v = loaded.index();
        if self.identity.inode == 0 || self.identity != Identity::at(v, Id::ROOT) {
            return Err(Unavailable::Replaced);
        }
        if loaded.coordinator.state == State::NeedsRescan {
            return Err(Unavailable::NeedsRescan);
        }
        Ok(v.volume.id)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Location {
    pub root: Root,
    pub path: Vec<u8>,
    identity: Identity,
    linked: bool,
}
impl Location {
    /// # Errors
    /// Rejects an entry that has disappeared.
    pub fn capture(c: &Catalog, key: Key) -> Result<Self, Unavailable> {
        if !c.live(key) {
            return Err(Unavailable::Missing);
        }
        Ok(Self::at(c.volumes[&key.volume].index(), key.entry))
    }
    pub(crate) fn at(v: &VolumeIndex, id: Id) -> Self {
        let mut path = vec![];
        v.write_path(id, false, &mut path);
        Self {
            root: Root::capture(v),
            path,
            identity: Identity::at(v, id),
            linked: v.flags(id).contains(EntryFlags::MULTILINK),
        }
    }
    pub(crate) fn folder_for(v: &VolumeIndex, id: Id) -> Self {
        let folder = if v.is_dir(id) { id } else { v.parent(id) };
        Self::at(v, folder)
    }
    #[must_use]
    pub fn display_path(&self) -> &Path {
        Path::new(OsStr::from_bytes(&self.path))
    }
    /// # Errors
    /// Reports missing, replaced or inaccessible indexed objects.
    pub fn resolve(&self, c: &Catalog) -> Result<Key, Unavailable> {
        let volume = self.root.resolve(c)?;
        let l = &c.volumes[&volume];
        let entry = self.lookup(l)?;
        Ok(Key { volume, entry })
    }
    fn lookup(&self, l: &Loaded) -> Result<Id, Unavailable> {
        if self.identity.inode == 0 {
            return Err(Unavailable::Ambiguous);
        }
        let v = l.index();
        let path = self.display_path();
        let suffix = path
            .strip_prefix(&v.volume.mount)
            .map_err(|_| Unavailable::Missing)?;
        let direct = suffix
            .iter()
            .try_fold(Id::ROOT, |parent, name| v.child(parent, name.as_bytes()));
        let id = if let Some(id) = direct.filter(|&id| Identity::at(v, id) == self.identity) {
            id
        } else {
            // Hard links share object identity. Never substitute another path for a lost alias.
            let mut found = v
                .by_inode(self.identity.inode)
                .filter(|&id| Identity::at(v, id) == self.identity);
            if let Some(id) = found.next().filter(|_| !self.linked) {
                if found.next().is_some() || v.flags(id).contains(EntryFlags::MULTILINK) {
                    return Err(Unavailable::Ambiguous);
                }
                id
            } else if !l.coordinator.covers(path) {
                return Err(Unavailable::Excluded);
            } else if denied(l, path) {
                return Err(Unavailable::Denied);
            } else if direct.is_some() {
                return Err(Unavailable::Replaced);
            } else {
                return Err(Unavailable::Missing);
            }
        };
        let current = crate::browser::path(v, id);
        if !l.coordinator.covers(&current) {
            return Err(Unavailable::Excluded);
        }
        if denied(l, &current) {
            return Err(Unavailable::Denied);
        }
        Ok(id)
    }
}

fn denied(l: &Loaded, path: &Path) -> bool {
    l.coordinator
        .denials
        .entries()
        .iter()
        .any(|e| path.starts_with(&e.path))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Depth {
    Children,
    Recursive,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Scope {
    #[default]
    Global,
    Volumes(Vec<Root>),
    Folder(Location, Depth),
    Exact(Location),
}

impl Scope {
    pub(crate) fn from_disk_selection(c: &Catalog, disk: &Request, selected: &Selection) -> Self {
        let v = c.volumes[&disk.volume].index();
        // A shared selection can outlive a change of volume or tree root.
        let entry = selected
            .primary_current(c)
            .filter(|key| key.volume == disk.volume)
            .map(|key| key.entry)
            .filter(|&id| disk.root.id == Id::ROOT || chain(v, id).contains(&disk.root.id))
            .unwrap_or(disk.root.id);
        Self::Folder(Location::folder_for(v, entry), Depth::Recursive)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    Offline,
    Disabled,
    Missing,
    Replaced,
    Ambiguous,
    NotDirectory,
    Denied,
    Excluded,
    NeedsRescan,
    EmptyScope,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub volume: VolumeId,
    pub revision: (u64, u64),
    pub domain: Domain,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resolution {
    pub bindings: Vec<Binding>,
    pub unavailable: Option<Unavailable>,
    pub incomplete: bool,
}

impl Filter {
    pub(crate) fn resolve(&mut self, c: &Catalog) -> Resolution {
        let mut out = Resolution::default();
        if let Err(reason) = self.bind(c, &mut out) {
            out.bindings.clear();
            out.unavailable = Some(reason);
        }
        out
    }
    fn bind(&mut self, c: &Catalog, out: &mut Resolution) -> Result<(), Unavailable> {
        let mut add = |volume, domain| {
            if !self.enabled.contains(&volume) {
                return Err(Unavailable::Disabled);
            }
            let l = &c.volumes[&volume];
            out.incomplete |= !l.coordinator.complete() || l.coordinator.state != State::Live;
            if !out.bindings.iter().any(|b| b.volume == volume) {
                out.bindings.push(Binding {
                    volume,
                    revision: l.index().revision(),
                    domain,
                });
            }
            Ok(())
        };
        match &mut self.state.scope {
            Scope::Global => {
                for (&id, l) in &c.volumes {
                    if self.enabled.contains(&id) && l.coordinator.state != State::NeedsRescan {
                        add(id, Domain::Volume)?;
                    }
                }
                out.incomplete |= out.bindings.len() != self.enabled.len();
            }
            Scope::Volumes(roots) => {
                if roots.is_empty() {
                    return Err(Unavailable::EmptyScope);
                }
                for root in roots {
                    add(root.resolve(c)?, Domain::Volume)?;
                }
                out.bindings.sort_by_key(|b| b.volume);
            }
            Scope::Folder(location, depth) => {
                let key = location.resolve(c)?;
                let v = c.volumes[&key.volume].index();
                if !v.is_dir(key.entry) {
                    return Err(Unavailable::NotDirectory);
                }
                *location = Location::at(v, key.entry);
                add(
                    key.volume,
                    match depth {
                        Depth::Children => Domain::Children(key.entry),
                        Depth::Recursive => Domain::Descendants(key.entry),
                    },
                )?;
            }
            Scope::Exact(location) => {
                let key = location.resolve(c)?;
                *location = Location::at(c.volumes[&key.volume].index(), key.entry);
                add(key.volume, Domain::Exact(key.entry))?;
            }
        }
        Ok(())
    }
}
