mod commands;
mod index_actions;
mod trash;
use crate::{
    browser::{Card, Model, Op, bytes, chain, target},
    commands::Command,
    disk::Object,
    engine::{Catalog, Engine, IndexTarget, Notice},
    i18n::Strings,
};
use anyhow::{Context as _, Result, ensure};
use egui::Context;
use fs_index::{
    EntryId as Id, GlobalEntryId as Key, VolumeId,
    sort::{SortColumn as Col, SortOrder as Order},
};
use fs_macos::{
    actions,
    volumes::{Mount, VolumeErrorKind},
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Duration,
};
pub use trash::{Confirmation, DeleteMode};
pub struct Files {
    pub model: Model,
    pub engine: Engine,
    pub confirmation: Option<Confirmation>,
    pub(super) pending_notices: Vec<crate::notifications::Message>,
    default_hide_folders: bool,
    default_fuzzy: bool,

    next_id: u16,

    epoch: u64,
}
impl Files {
    pub fn parse_cli_roots() -> Result<Vec<PathBuf>> {
        let mut args = std::env::args_os().skip(1);
        let mut roots = vec![];
        while let Some(arg) = args.next() {
            ensure!(arg == "--root", "Expected --root <directory>");
            let root = PathBuf::from(args.next().context("missing --root path")?).canonicalize()?;
            ensure!(root.is_dir(), "Expected directory");
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        Ok(roots)
    }
    pub fn new(
        ctx: &Context,
        home: &Path,
        target: IndexTarget,
        scope: fs_macos::apfs::AccessScope,
        hide_folders: bool,
        fuzzy: bool,
    ) -> Result<Self> {
        let mut engine = Engine::with_target(ctx, home, target)?;
        engine.set_access_scope(scope);
        let mut model = Model::default();
        model.filter.options.directories = hide_folders.then_some(false);
        model.filter.options.fuzzy = fuzzy;
        engine.query(model.filter.clone())?;
        Ok(Self {
            model,
            engine,
            confirmation: None,
            pending_notices: Vec::new(),
            default_hide_folders: hide_folders,
            default_fuzzy: fuzzy,

            next_id: 0,

            epoch: 0,
        })
    }
    pub fn default_options(&self) -> fs_query::parser::Options {
        fs_query::parser::Options {
            directories: self.default_hide_folders.then_some(false),
            fuzzy: self.default_fuzzy,
            ..fs_query::parser::Options::default()
        }
    }
    pub fn set_hide_folders_default(&mut self, hide: bool) -> Result<()> {
        self.default_hide_folders = hide;
        self.model.filter.options.directories = hide.then_some(false);
        self.query()
    }
    pub fn set_fuzzy_default(&mut self, fuzzy: bool) -> Result<()> {
        self.default_fuzzy = fuzzy;
        self.model.filter.options.fuzzy = fuzzy;
        self.query()
    }
    pub fn apply_target(
        &mut self,
        target: IndexTarget,
        scope: fs_macos::apfs::AccessScope,
    ) -> Result<()> {
        let target_changed = self.engine.target() != &target;
        let scope_changed = self.engine.access_scope() != &scope;
        if !target_changed && !scope_changed {
            return Ok(());
        }
        self.engine.set_access_scope(scope);
        if matches!(target, IndexTarget::Paused) {
            let ids: Vec<VolumeId> = self.model.cards.keys().copied().collect();
            for id in ids {
                self.engine.remove(id)?;
            }
            self.model.cards.clear();
            self.model.filter.enabled.clear();
            self.model.disk = None;
            self.model.extension = None;
            self.model.selected.clear();
            self.engine.disk(None)?;
            self.engine.set_target(target)?;
            self.query()?;
            return Ok(());
        }
        if target_changed {
            self.engine.set_target(target.clone())?;
        }
        if scope_changed {
            let mut ids: Vec<VolumeId> = self
                .model
                .filter
                .enabled
                .iter()
                .copied()
                .filter(|id| {
                    self.model.cards.get(id).is_some_and(|card| match &target {
                        IndexTarget::Paused => false,
                        IndexTarget::FullDisk => true,
                        IndexTarget::Scoped(roots) => roots.contains(&card.mount.path),
                    })
                })
                .collect();
            ids.sort_by_key(|id| id.0);
            for id in ids {
                self.engine.cancel_scan(id);
                if let Some(card) = self.model.cards.get_mut(&id) {
                    card.progress = None;
                    card.failure = None;
                }
                self.scan(id, false)?;
            }
        }
        Ok(())
    }
    fn discover(&mut self, mounts: Vec<Mount>) -> Result<()> {
        let previous = self.model.filter.enabled.clone();
        let removed: Vec<_> = self
            .model
            .cards
            .iter()
            .filter(|(_, card)| {
                !mounts
                    .iter()
                    .any(|m| m.path == card.mount.path && m.device == card.mount.device)
            })
            .map(|(&id, _)| id)
            .collect();
        for id in removed {
            self.engine.remove(id)?;
            self.model.cards.remove(&id);
            self.model.filter.enabled.remove(&id);
        }
        for mount in mounts {
            if let Some(card) = self
                .model
                .cards
                .values_mut()
                .find(|c| c.mount.path == mount.path)
            {
                card.mount = mount;
                continue;
            }
            let id = VolumeId(self.next_id);
            self.next_id = self.next_id.checked_add(1).context("volume ID limit")?;
            let active = self.engine.scoped() || mount.path == Path::new("/");
            self.model.cards.insert(
                id,
                Card {
                    mount,
                    progress: None,
                    failure: None,
                },
            );
            if active {
                self.model.filter.enabled.insert(id);
                self.scan(id, false)?;
            }
        }
        if previous != self.model.filter.enabled {
            self.query()?;
        }
        Ok(())
    }
    fn scan(&mut self, id: VolumeId, fresh: bool) -> Result<()> {
        let card = self.model.cards.get_mut(&id).context("volume removed")?;
        if card.progress.is_none() {
            card.progress = Some(self.engine.load(id, card.mount.clone(), fresh)?);
            card.failure = None;
        }
        Ok(())
    }
    pub fn apply_exclusions(&mut self, paths: &[PathBuf]) -> Result<()> {
        self.engine.update_exclusions(paths)?;
        let loaded_ids: HashSet<VolumeId> = self
            .engine
            .catalog
            .read()
            .expect("catalog lock")
            .volumes
            .keys()
            .copied()
            .collect();
        let mut ids: Vec<VolumeId> = self.model.filter.enabled.iter().copied().collect();
        ids.sort_by_key(|id| id.0);
        for id in ids {
            let needs_reload = self.model.cards.get(&id).is_some_and(|card| {
                card.progress.is_some()
                    || (!loaded_ids.contains(&id)
                        && card
                            .failure
                            .as_ref()
                            .is_some_and(|f| f.kind == VolumeErrorKind::ExcludedRoot))
            });
            if needs_reload {
                self.engine.cancel_scan(id);
                if let Some(card) = self.model.cards.get_mut(&id) {
                    card.progress = None;
                    card.failure = None;
                }
                self.scan(id, false)?;
            }
        }
        Ok(())
    }
    pub fn query(&mut self) -> Result<()> {
        self.model.ticket = self.engine.query(self.model.filter.clone())?;
        self.model.reset_scroll = true;
        self.model.selected.anchor = None;
        self.model.auto_select_pending = true;
        Ok(())
    }
    pub fn tick(
        &mut self,
        ctx: &Context,
        auto_select_first: bool,
        s: &Strings,
    ) -> Result<Vec<crate::notifications::Message>> {
        let mut messages = std::mem::take(&mut self.pending_notices);

        while let Ok(event) = self.engine.notices.try_recv() {
            match event {
                Notice::Mounts(mounts) => self.discover(mounts?)?,
                Notice::Loaded(id, reason) => {
                    if let Some(card) = self.model.cards.get_mut(&id) {
                        card.progress = None;
                        if let Some(reason) = reason {
                            crate::logging::warn(
                                "volume_load",
                                &format!("{}: {reason}", card.mount.path.display()),
                            );
                        }
                    }
                }
                Notice::Failed(id, failure) => {
                    if let Some(card) = self.model.cards.get_mut(&id) {
                        card.progress = None;
                        crate::logging::record_error_detail(
                            "volume_scan",
                            &format!("{}: {}", card.mount.path.display(), failure.detail),
                        );
                        let path = card.mount.path.display().to_string();
                        let volume = card
                            .mount
                            .path
                            .file_name()
                            .map_or(path, |n| n.to_string_lossy().into_owned());
                        card.failure = Some(failure.clone());
                        messages
                            .push(crate::notifications::Message::VolumeFailed { volume, failure });
                    }
                }
                Notice::Error(raw) => {
                    let has_log = crate::logging::record_error_detail("engine", &raw).is_some();
                    messages.push(crate::notifications::Message::Error {
                        summary: s.err_index_sync.into(),
                        has_log,
                    });
                }
            }
        }
        let catalog = self.engine.catalog.clone();
        let c = match catalog.try_read() {
            Ok(c) => c,
            Err(std::sync::TryLockError::WouldBlock) => {
                if ui_kit::macos::presentation() == ui_kit::macos::Presentation::Active {
                    ctx.request_repaint_after(crate::engine::BACKGROUND_REPAINT);
                }
                return Ok(messages);
            }
            Err(std::sync::TryLockError::Poisoned(e)) => {
                return Err(anyhow::anyhow!(e.to_string()));
            }
        };
        if c.epoch != self.epoch {
            self.epoch = c.epoch;
            self.model.selected.retain(&c);
            let valid = self.model.disk.as_ref().is_some_and(|d| {
                c.index(d.volume).is_some_and(|v| {
                    v.revision().0 == d.instance && d.root.current(v) && v.is_dir(d.root.id)
                })
            });
            if !valid {
                let preferred = self
                    .model
                    .disk
                    .as_ref()
                    .and_then(|d| c.index(d.volume))
                    .or_else(|| c.volumes.values().next().map(crate::engine::Loaded::index));
                self.model.disk = preferred.map(|v| self.model.request_for(v));
                self.model.extension = None;
                self.engine.disk(self.model.disk.clone())?;
            }
            if let Some(id) = self.model.extension
                && let Some(d) = &self.model.disk
                && let Some(v) = c.index(d.volume)
                && v.extension_stats()[id as usize].files == 0
            {
                self.model.extension = None;
            }
        }
        if self.model.auto_select_pending && !c.rows_pending {
            self.model.auto_select_pending = false;
            if auto_select_first && !c.rows.is_empty() && self.model.selected.primary.is_none() {
                let first = c.at(0);
                if c.live(first) {
                    self.model
                        .selected
                        .select(&c, first, Some(0), egui::Modifiers::NONE);
                }
            }
        }
        if ui_kit::macos::presentation() == ui_kit::macos::Presentation::Active
            && self.model.cards.values().any(|c| c.progress.is_some())
        {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        Ok(messages)
    }
    fn choose(&mut self, c: &Catalog, id: VolumeId) -> Result<()> {
        if let Some(prev) = &self.model.disk
            && prev.volume != id
        {
            self.model.history.push((prev.volume, prev.root));
        }
        let v = c.index(id).context("volume removed")?;
        self.model.disk = Some(self.model.request_for(v));
        self.model.extension = None;
        Ok(())
    }
    pub(super) fn select(
        &mut self,
        c: &Catalog,
        k: Key,
        row: Option<usize>,
        mods: egui::Modifiers,
        reveal_in_tree: bool,
        strings: &Strings,
    ) -> Result<()> {
        ensure!(c.live(k), strings.changed);
        self.model.selected.select(c, k, row, mods);
        if reveal_in_tree {
            if self
                .model
                .disk
                .as_ref()
                .is_none_or(|d| d.volume != k.volume)
            {
                self.choose(c, k.volume)?;
            }
            let v = c.volumes[&k.volume].index();
            let d = self.model.disk.as_mut().expect("selected volume");
            let parents = chain(v, k.entry);
            let root_pos = parents.iter().position(|&id| id == d.root.id);
            let start = if let Some(pos) = root_pos {
                pos + 1
            } else {
                d.root = Object::new(v, Id::ROOT);
                1
            };
            let old = d.expanded.len();
            let end = parents.len().saturating_sub(1);
            if start < end {
                for &id in &parents[start..end] {
                    d.expanded.insert(Object::new(v, id));
                }
            }
            self.model.selected.scroll_tree = true;
            let tree_matches = c.disk.request.as_ref().is_some_and(|r| {
                r.volume == d.volume
                    && r.instance == d.instance
                    && r.root == d.root
                    && r.expanded == d.expanded
                    && r.tree_sort == d.tree_sort
                    && r.tree_order == d.tree_order
            });
            if root_pos.is_none() || old != d.expanded.len() || !tree_matches {
                self.engine.disk(Some(d.clone()))?;
            }
        }
        Ok(())
    }
    pub fn apply(&mut self, ctx: &Context, op: Op, s: &Strings) -> Result<Option<Command>> {
        match op {
            Op::Run(cmd) => return Ok(Some(cmd)),
            Op::Text(text) => {
                self.model.filter.text = text;
                self.query()?;
            }
            Op::Options(options) => {
                self.model.filter.options = options;
                self.query()?;
            }
            Op::Preset(text) => {
                self.model.filter.text = text.into();
                self.model.filter.options =
                    if text.contains("folder:") || text.contains("DerivedData") {
                        fs_query::parser::Options {
                            fuzzy: self.default_fuzzy,
                            ..fs_query::parser::Options::default()
                        }
                    } else {
                        self.default_options()
                    };
                self.model.filter.order = Order::Desc;
                self.model.filter.column = Col::AllocSize;
                self.query()?;
                return Ok(Some(Command::FocusSearch));
            }
            Op::Sort(col) => {
                let f = &mut self.model.filter;
                f.order = if f.column == col {
                    if f.order == Order::Asc {
                        Order::Desc
                    } else {
                        Order::Asc
                    }
                } else if matches!(col, Col::Name | Col::Path | Col::Extension) {
                    Order::Asc
                } else {
                    Order::Desc
                };
                f.column = col;
                self.query()?;
            }

            Op::ShowRecovery(on) => {
                self.model.mounts = if on {
                    crate::browser::MountVisibility::All
                } else {
                    crate::browser::MountVisibility::User
                }
            }
            Op::MapSize(size) => {
                let request = self.model.disk.as_mut().context(s.no_volume)?;
                request.size = size;
                self.engine.disk(Some(request.clone()))?;
            }
            Op::Focused | Op::InputBlurred => {
                self.model.input_focus = crate::browser::InputFocus::Idle;
            }
            Op::Scrolled => self.model.reset_scroll = false,
            Op::SearchScrolled => {
                self.model.selected.scroll_search = None;
                self.model.selected.search_horiz_delta = 0.;
            }
            Op::ExtScrolled => self.model.selected.scroll_ext = None,
            Op::Hover(key) => self.model.hover = key,
            Op::TreeScrolled => {
                self.model.selected.scroll_tree = false;
                self.model.selected.scroll_tree_row = None;
            }
            Op::ClearSelection => self.model.selected.clear(),
            Op::EndMarquee => self.model.selected.end_marquee(),
            Op::Cancel => self.confirmation = None,
            action => {
                let result = self.index_action(action, s)?;
                ctx.request_repaint();
                return Ok(result);
            }
        }
        ctx.request_repaint();
        Ok(None)
    }
}
