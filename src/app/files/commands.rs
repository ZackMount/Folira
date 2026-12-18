use super::{Catalog, Command, Files, Id, Key, Object, Strings, actions, target};
use anyhow::{Context as _, Result, ensure};
use egui::Context;
use std::path::PathBuf;
use ui_kit::macos::{pasteboard, workspace};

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

    fn analyze(&mut self, c: &Catalog, primary: Key, s: &Strings) -> Result<()> {
        ensure!(self.model.selected.primary_current(c).is_some(), s.changed);
        let v = c.volumes[&primary.volume].index();
        let location = crate::unified::Location::at(v, primary.entry);
        let target = location
            .disk_target(c, self.model.disk.as_ref())
            .map_err(|e| anyhow::anyhow!(crate::app::search::error_text(&e, s)))?;
        let mut next = target.request;
        let visible = c.disk.matches(v, &next)
            && c.disk.revision == Some(v.revision())
            && c.disk
                .blocks
                .iter()
                .any(|b| b.id == primary.entry && !b.aggregate);
        if !visible && primary.entry != Id::ROOT {
            next.root = Object::new(v, v.parent(primary.entry));
            next.expanded.clear();
        }
        if let Some(prev) = &self.model.disk
            && (prev.volume != next.volume || prev.root != next.root)
        {
            self.model.history.push((prev.volume, prev.root));
        }
        self.model.insights.frame_target = Some((next.instance, Object::new(v, primary.entry)));
        self.model.disk = Some(next);
        self.model.insights.reset_pick();
        self.model.extension = None;
        self.model.selected.scroll_tree = true;
        self.engine.disk(self.model.disk.clone())?;
        Ok(())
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
            self.analyze(&c, primary, s)?;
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
            selected.push(target(loaded, k.entry));
        }
        drop(c);
        if matches!(cmd, Command::CopyFiles | Command::CutFiles) {
            let (items, _) = actions::top_level_targets(&selected);
            let mut paths = Vec::with_capacity(items.len());
            for item in &items {
                item.verify()?;
                paths.push(item.path.clone());
            }
            if cmd == Command::CutFiles {
                let marker = super::cut::encode(&items)?;
                pasteboard::write_files(&paths, Some((crate::app::CUT_MARKER, &marker)))?;
                return Ok(Some(crate::notifications::Message::Cut(paths.len())));
            }
            pasteboard::write_files(&paths, None)?;
            return Ok(None);
        }
        let mut paths = Vec::with_capacity(selected.len());
        for item in selected {
            item.verify()?;
            paths.push(item.path);
        }
        match cmd {
            Command::OpenItem => {
                for p in paths {
                    workspace::open_path(&p)?;
                }
            }
            Command::Reveal => workspace::reveal_in_finder(&paths)?,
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
