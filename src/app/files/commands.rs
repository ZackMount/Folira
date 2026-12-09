use super::{Catalog, Command, Files, Id, Key, Object, Strings, actions, target};
use anyhow::{Context as _, Result, ensure};
use egui::Context;
use std::path::PathBuf;

impl Files {
    fn collect_quick_look_paths(&self, c: &Catalog) -> Vec<PathBuf> {
        let mut keys = Vec::new();
        if let Some(primary) = self.model.selected.primary
            && c.live(primary)
        {
            keys.push(primary);
        }
        for key in self.model.selected.collect_keys_limit(c, 64) {
            if !keys.contains(&key) && c.live(key) {
                keys.push(key);
            }
        }
        let mut paths = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some(loaded) = c.volumes.get(&key.volume) {
                let item = target(loaded, key.entry);
                if item.verify().is_ok() {
                    paths.push(item.path);
                }
            }
        }
        paths
    }

    pub(in crate::app) fn sync_quick_look(&mut self, c: &Catalog) -> Result<()> {
        if !ui_kit::macos::quicklook::is_open() {
            return Ok(());
        }
        let paths = self.collect_quick_look_paths(c);
        if !paths.is_empty() {
            ui_kit::macos::quicklook::update_if_open(&paths)?;
        }
        Ok(())
    }

    pub(in crate::app) fn drag_paths(&self, fallback: Key) -> Vec<PathBuf> {
        let Ok(c) = self.engine.catalog.try_read() else {
            return Vec::new();
        };
        let keys: Vec<Key> = if self.model.selected.contains(fallback) {
            self.model.selected.collect_keys_limit(&c, 64)
        } else {
            vec![fallback]
        };
        keys.into_iter()
            .filter_map(|k| {
                let loaded = c.volumes.get(&k.volume)?;
                c.live(k).then(|| loaded.disk_path(k.entry))
            })
            .collect()
    }

    pub fn paste_destination(&self, s: &Strings) -> Result<PathBuf> {
        let catalog = self.engine.catalog.clone();
        let c = catalog
            .try_read()
            .map_err(|_| anyhow::anyhow!(s.updating))?;
        if let Some(primary) = self.model.selected.primary
            && self.model.selected.primary_current(&c).is_some()
            && let Some(loaded) = c.volumes.get(&primary.volume)
        {
            let v = loaded.index();
            let dir = if v.is_dir(primary.entry) {
                primary.entry
            } else {
                v.parent(primary.entry)
            };
            if !crate::browser::is_in_trash(v, dir) {
                return Ok(crate::browser::path(v, dir));
            }
        }
        if let Some(disk) = &self.model.disk
            && let Some(v) = c.index(disk.volume)
            && disk.root.current(v)
            && v.is_dir(disk.root.id)
            && !crate::browser::is_in_trash(v, disk.root.id)
        {
            return Ok(crate::browser::path(v, disk.root.id));
        }
        Err(anyhow::anyhow!(s.selection))
    }

    pub fn selected_exclude_paths(&self, s: &Strings) -> Result<Vec<PathBuf>> {
        let catalog = self.engine.catalog.clone();
        let c = catalog
            .try_read()
            .map_err(|_| anyhow::anyhow!(s.updating))?;
        ensure!(self.model.selected.primary.is_some(), s.selection);
        let top =
            self.model
                .selected
                .collect_top_level_trash(&c, s.changed, s.exclude_protected)?;
        let mut paths = Vec::with_capacity(top.len());
        for (key, _) in top {
            let Some(loaded) = c.volumes.get(&key.volume) else {
                continue;
            };
            let v = loaded.index();
            if key.entry == Id::ROOT {
                continue;
            }
            let p = crate::browser::path(v, key.entry);
            if p != std::path::Path::new("/") && p != v.volume.mount {
                paths.push(p);
            }
        }
        ensure!(!paths.is_empty(), s.exclude_protected);
        Ok(paths)
    }

    pub fn command(
        &mut self,
        ctx: &Context,
        cmd: Command,
        s: &Strings,
    ) -> Result<Option<crate::notifications::Message>> {
        if cmd == Command::Rescan {
            let id = self
                .model
                .disk
                .as_ref()
                .map(|d| d.volume)
                .or_else(|| self.model.cards.keys().next().copied())
                .context(s.no_volume)?;
            self.scan(id, true)?;
            return Ok(None);
        }
        let catalog = self.engine.catalog.clone();
        let c = catalog
            .try_read()
            .map_err(|_| anyhow::anyhow!(s.updating))?;
        let primary = self.model.selected.primary.context(s.selection)?;
        if cmd == Command::Analyze {
            ensure!(self.model.selected.primary_current(&c).is_some(), s.changed);
            let v = c.volumes[&primary.volume].index();
            let target_dir = if v.is_dir(primary.entry) {
                primary.entry
            } else {
                v.parent(primary.entry)
            };
            if let Some(prev) = &self.model.disk
                && (prev.volume != primary.volume || prev.root.id != target_dir)
            {
                self.model.history.push((prev.volume, prev.root));
            }
            let next_v = c.volumes[&primary.volume].index();
            let mut next = self.model.request_for(next_v);
            next.root = Object::new(next_v, target_dir);
            self.model.disk = Some(next);
            self.model.extension = None;
            self.model.selected.scroll_tree = true;
            self.engine.disk(self.model.disk.clone())?;
            return Ok(None);
        }
        if cmd == Command::QuickLook {
            ensure!(self.model.selected.primary_current(&c).is_some(), s.changed);
            let paths = self.collect_quick_look_paths(&c);
            drop(c);
            ensure!(!paths.is_empty(), s.changed);
            ui_kit::macos::quicklook::toggle(&paths)?;
            return Ok(None);
        }
        if cmd == Command::RestoreFromTrash {
            let jobs = self.collect_restore_jobs(&c, s)?;
            drop(c);
            let Some(jobs) = jobs else {
                return Ok(None);
            };
            return Ok(Some(self.run_restore_jobs(jobs, s)?));
        }
        if cmd == Command::Trash {
            self.prepare_trash_or_delete(&c, s)?;
            return Ok(None);
        }
        let keys = self.model.selected.collect_keys(&c, s.changed)?;
        let mut selected = Vec::with_capacity(keys.len());
        for k in keys {
            let loaded = c.volumes.get(&k.volume).context(s.changed)?;
            selected.push((k, target(loaded, k.entry)));
        }
        drop(c);
        let mut paths = vec![];
        for (_, t) in &selected {
            t.verify()?;
            paths.push(t.path.clone());
        }
        match cmd {
            Command::OpenItem => {
                for p in paths {
                    actions::open_path(&p)?;
                }
            }
            Command::Reveal => actions::reveal_in_finder(&paths)?,
            Command::CopyFiles => {
                let (top, _) = actions::prune_descendant_paths(&paths);
                actions::copy_files_to_pasteboard(&top)?;
            }
            Command::CutFiles => {
                let (top, _) = actions::prune_descendant_paths(&paths);
                actions::cut_files_to_pasteboard(&top)?;
                return Ok(Some(crate::notifications::Message::Cut(top.len())));
            }
            Command::CopyPaths => ctx.copy_text(
                paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            _ => unreachable!("file action"),
        }
        Ok(None)
    }
}
