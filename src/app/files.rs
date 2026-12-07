mod index_actions;
use crate::{
    browser::{Card, Model, Op, bytes, chain, target},
    commands::Command,
    disk::Object,
    engine::{Catalog, Engine, Notice},
    i18n::Strings,
};
use anyhow::{Context as _, Result, ensure};
use egui::Context;
use fs_index::{
    EntryId as Id, GlobalEntryId as Key, VolumeId,
    sort::{SortColumn as Col, SortOrder as Order},
};
use fs_macos::{
    actions::{self, QuickLook, Target},
    volumes::Mount,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
pub struct Confirmation {
    pub targets: Vec<Target>,
    pub allocated: u64,
}
pub struct Files {
    pub model: Model,
    pub engine: Engine,
    pub confirmation: Option<Confirmation>,
    quick: QuickLook,

    next_id: u16,

    epoch: u64,
}
impl Files {
    pub fn new(ctx: &Context, home: &Path) -> Result<Self> {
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
        let engine = Engine::new(ctx, home, roots)?;
        Ok(Self {
            model: Model::default(),
            engine,
            confirmation: None,
            quick: QuickLook::default(),

            next_id: 0,

            epoch: 0,
        })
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
        self.engine.set_exclusions(paths);
        let mut ids: Vec<VolumeId> = self.model.filter.enabled.iter().copied().collect();
        ids.sort_by_key(|id| id.0);
        for id in ids {
            self.engine.cancel_scan(id);
            if let Some(card) = self.model.cards.get_mut(&id) {
                card.progress = None;
                card.failure = None;
            }
            self.scan(id, false)?;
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
    pub fn tick(&mut self, ctx: &Context, auto_select_first: bool) -> Result<Vec<String>> {
        self.quick.reap()?;
        let mut errors = vec![];

        while let Ok(event) = self.engine.notices.try_recv() {
            match event {
                Notice::Mounts(mounts) => self.discover(mounts?)?,
                Notice::Loaded(id, reason) => {
                    if let Some(card) = self.model.cards.get_mut(&id) {
                        card.progress = None;
                        if let Some(reason) = reason {
                            eprintln!("{}: {reason}", card.mount.path.display());
                        }
                    }
                }
                Notice::Failed(id, error) => {
                    if let Some(card) = self.model.cards.get_mut(&id) {
                        card.progress = None;
                        card.failure = Some(error.clone());
                        errors.push(error);
                    }
                }
                Notice::Error(e) => errors.push(e),
            }
        }
        let catalog = self.engine.catalog.clone();
        let c = match catalog.try_read() {
            Ok(c) => c,
            Err(std::sync::TryLockError::WouldBlock) => {
                if ui_kit::macos::presentation() != ui_kit::macos::Presentation::Occluded {
                    ctx.request_repaint_after(crate::engine::BACKGROUND_REPAINT);
                }
                return Ok(errors);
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
        if ui_kit::macos::presentation() != ui_kit::macos::Presentation::Occluded {
            if self.model.cards.values().any(|c| c.progress.is_some()) {
                ctx.request_repaint_after(Duration::from_millis(100));
            } else if self.quick.is_active() {
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        }
        Ok(errors)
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
    pub(super) fn sync_quick_look(&mut self, c: &Catalog) -> Result<()> {
        if !self.quick.is_active() {
            return Ok(());
        }
        if let Some(primary) = self.model.selected.primary
            && c.live(primary)
            && let Some(loaded) = c.volumes.get(&primary.volume)
        {
            let target = target(loaded, primary.entry);
            if target.verify().is_ok() {
                self.quick.quick_look(&target.path)?;
            }
        }
        Ok(())
    }
    pub(super) fn drag_paths(&self, fallback: Key) -> Vec<PathBuf> {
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
                c.live(k)
                    .then(|| crate::browser::path(loaded.index(), k.entry))
            })
            .collect()
    }
    pub(super) fn select(
        &mut self,
        c: &Catalog,
        k: Key,
        row: Option<usize>,
        mods: egui::Modifiers,
        reveal_in_tree: bool,
    ) -> Result<()> {
        ensure!(c.live(k), "entry removed");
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
                self.model.filter.options = fs_query::parser::Options::default();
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
            Op::HideFda => self.model.fda_dismissed = true,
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
    pub fn command(&mut self, ctx: &Context, cmd: Command, s: &Strings) -> Result<()> {
        if cmd == Command::Rescan {
            let id = self
                .model
                .disk
                .as_ref()
                .map(|d| d.volume)
                .or_else(|| self.model.cards.keys().next().copied())
                .context(s.no_volume)?;
            return self.scan(id, true);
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
            return Ok(());
        }
        if cmd == Command::QuickLook {
            ensure!(self.model.selected.primary_current(&c).is_some(), s.changed);
            let loaded = c.volumes.get(&primary.volume).context(s.changed)?;
            let primary_target = target(loaded, primary.entry);
            drop(c);
            primary_target.verify()?;
            self.quick.quick_look(&primary_target.path)?;
            return Ok(());
        }
        if cmd == Command::Trash {
            let entries =
                self.model
                    .selected
                    .collect_top_level_trash(&c, s.changed, s.protected)?;
            let mut targets = Vec::with_capacity(entries.len());
            let mut allocated = 0u64;
            for (k, bytes) in entries {
                let loaded = c.volumes.get(&k.volume).context(s.changed)?;
                allocated = allocated
                    .checked_add(bytes)
                    .context("allocation overflow")?;
                targets.push(target(loaded, k.entry));
            }
            self.confirmation = Some(Confirmation { targets, allocated });
            return Ok(());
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
            Command::CopyFiles => actions::copy_files_to_pasteboard(&paths)?,
            Command::CopyPaths => ctx.copy_text(
                paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            _ => unreachable!("file action"),
        }
        Ok(())
    }
    pub fn confirm(&mut self, ui: &mut egui::Ui, s: &Strings) -> Option<Op> {
        let pending = self.confirmation.as_ref()?;
        let p = ui_kit::tokens::palette(ui.ctx());
        ui.set_width(420.);
        ui.set_max_width(420.);

        ui_kit::components::label(
            ui,
            format!(
                "{} {} · {} {}",
                crate::browser::grouped(pending.targets.len()),
                s.items,
                s.allocated,
                bytes(pending.allocated)
            ),
        );
        ui_kit::components::surface(
            ui,
            ui_kit::components::SurfaceKind::Inset,
            ui_kit::tokens::Space::MD,
            |ui| {
                egui::ScrollArea::vertical().max_height(180.).show_rows(
                    ui,
                    ui_kit::theme::ROW,
                    pending.targets.len(),
                    |ui, range| {
                        for i in range {
                            let text = pending.targets[i].path.display().to_string();
                            ui_kit::components::tooltip(
                                ui_kit::components::truncate_label(ui, &text, p.text),
                                text,
                            );
                        }
                    },
                );
            },
        );
        ui_kit::components::wrap_caption(ui, s.trash_note, p.subtext);
        ui_kit::components::confirm_buttons(ui, s.cancel, s.trash, true)
            .map(|yes| if yes { Op::Confirm } else { Op::Cancel })
    }
}
