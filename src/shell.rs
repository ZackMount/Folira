mod bar;

use crate::{
    browser::{Op, bytes, chain, grouped, name, path},
    commands::{Command, Panel, Spec},
    i18n::Strings,
    panels,
    preferences::{LayoutEdit, Settings},
};
use egui::{Align, Context, Layout, Ui, vec2};
use ui_kit::{
    components::{self as c, Icon},
    theme::{self, look},
    tiles::{Intent, Labels, Tiles},
    tokens::Tone,
};

pub enum Action {
    Browse(Op),
    Run(Command),
    Tile(Intent<Panel>),
    Workspace(LayoutEdit),
    FocusPanel(Panel),
    CopyText(String),
}

pub struct View<'a> {
    pub s: &'static Strings,
    pub table: &'a [Spec],
    pub panels: panels::View<'a>,
    pub unread: bool,
    pub workspace: usize,
    pub modal_open: bool,
    pub split_path_bar: bool,
}

fn regions(client: egui::Rect, style: theme::Look) -> (egui::Rect, egui::Rect, egui::Rect) {
    let bounds = client.shrink(style.margin);
    let (top, rest) = bounds.split_top_bottom_at_y(bounds.top() + style.bar_height());
    let (middle, bottom) = rest.split_top_bottom_at_y(bounds.bottom() - style.status_height());
    (top, middle.shrink2(vec2(0., style.gap)), bottom)
}

pub(crate) fn analysis_map_size(ctx: &Context, tiles: &mut Tiles<Panel>) -> Option<egui::Vec2> {
    if tiles.is_detached(Panel::Tree) || tiles.is_detached(Panel::Map) {
        return None;
    }
    let workspace = if tiles.is_open(Panel::Tree) {
        tiles.current()
    } else {
        tiles.space_containing(Panel::Tree)?
    };
    let (_, stage, _) = regions(ctx.content_rect(), look(ctx));
    tiles.content_size_in(ctx, stage, workspace, Panel::Map, theme::TilePadding::Flush)
}

impl View<'_> {
    fn status(&self, ui: &mut Ui, tiles: &Tiles<Panel>, out: &mut Vec<Action>) {
        let s = self.s;
        ui.add_space(theme::PAD);
        if let Some(job) = &self.panels.model.insights.export {
            if crate::app::search::progress(ui, job, s) {
                out.push(Action::Browse(crate::app::search::Action::StopExport.op()));
            }
        } else {
            self.status_left(ui, tiles, out);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(theme::PAD);
            match self.panels.access {
                panels::AccessState::FullDisk => {}
                panels::AccessState::ScopedActive(n) => {
                    let label = s.perm_status_scoped_tpl.replace("{count}", &n.to_string());
                    let chip = c::status_chip(ui, Some(Tone::Info), &label, Tone::Neutral, false);
                    if c::tooltip(chip, s.fda_status_tip).clicked() {
                        out.push(Action::Run(Command::PermissionGuide));
                    }
                }
                panels::AccessState::PausedNeedsSetup => {
                    let chip = c::status_chip(
                        ui,
                        Some(Tone::Warning),
                        s.perm_configure_action,
                        Tone::Warning,
                        false,
                    );
                    if c::tooltip(chip, s.fda_status_tip).clicked() {
                        out.push(Action::Run(Command::PermissionGuide));
                    }
                }
                panels::AccessState::PausedUpdateReauth => {
                    let chip = c::status_chip(
                        ui,
                        Some(Tone::Warning),
                        s.perm_reauth_chip,
                        Tone::Warning,
                        false,
                    );
                    if c::tooltip(chip, s.perm_updated_body).clicked() {
                        out.push(Action::Run(Command::PermissionGuide));
                    }
                }
            }
            let events = &self.panels.events;
            if events.monitor.active() {
                let label = if events.monitor.running() {
                    s.io_on
                } else if events.monitor.stopping {
                    s.stopping
                } else {
                    s.authorizing
                };
                if c::status_chip(ui, Some(Tone::Warning), label, Tone::Warning, false).clicked() {
                    out.push(Action::FocusPanel(Panel::Events));
                }
            }
        });
    }

    fn status_left(&self, ui: &mut Ui, tiles: &Tiles<Panel>, out: &mut Vec<Action>) {
        let s = self.s;
        let model = self.panels.model;
        if model.selected.is_empty() && tiles.is_open(Panel::Search) {
            return;
        }
        let Some(catalog) = self.panels.catalog else {
            c::caption(ui, s.updating, false);
            return;
        };
        if model.selected.len() == 1
            && let Some(key) = model.selected.primary
            && let Some(index) = catalog.index(key.volume)
            && catalog.live(key)
        {
            self.selected_path_bar(ui, index, key, out);
            return;
        }
        if !model.selected.is_empty() {
            let cap = c::caption(
                ui,
                format!(
                    "{} {} · {}",
                    grouped(model.selected.len()),
                    s.selected,
                    bytes(model.selected.allocated_bytes())
                ),
                true,
            );
            c::tooltip(cap, s.allocated_estimate_tip);
            return;
        }
        if let Some(disk) = &model.disk
            && disk.root.id != fs_index::EntryId::ROOT
            && let Some(index) = catalog.index(disk.volume)
            && disk.root.current(index)
        {
            self.selected_path_bar(
                ui,
                index,
                fs_index::GlobalEntryId {
                    volume: disk.volume,
                    entry: disk.root.id,
                },
                out,
            );
        } else {
            let indexed: usize = catalog.volumes.values().map(|v| v.index().count()).sum();
            let summary = if let Some(disk) = &model.disk
                && let Some(index) = catalog.index(disk.volume)
            {
                format!(
                    "{} {} · {}",
                    grouped(indexed),
                    s.indexed_items,
                    bytes(index.allocated(fs_index::EntryId::ROOT))
                )
            } else {
                format!("{} {}", grouped(indexed), s.indexed_items)
            };
            c::caption(ui, summary, true);
        }
    }

    fn selected_path_bar(
        &self,
        ui: &mut Ui,
        index: &fs_index::VolumeIndex,
        key: fs_index::GlobalEntryId,
        out: &mut Vec<Action>,
    ) {
        let s = self.s;
        let fda_w = match self.panels.access {
            panels::AccessState::FullDisk => 0.,
            panels::AccessState::ScopedActive(n) => {
                let label = s.perm_status_scoped_tpl.replace("{count}", &n.to_string());
                ui_kit::text::measure_line(
                    ui.ctx(),
                    &label,
                    ui_kit::tokens::TextRole::Caption,
                    false,
                )
                .width_pt
                .ceil()
                    + 38.
            }
            panels::AccessState::PausedNeedsSetup | panels::AccessState::PausedUpdateReauth => {
                ui_kit::text::measure_line(
                    ui.ctx(),
                    s.perm_configure_action,
                    ui_kit::tokens::TextRole::Caption,
                    false,
                )
                .width_pt
                .ceil()
                    + 38.
            }
        };
        let size_w = ui_kit::text::measure_line(
            ui.ctx(),
            &format!("· {}", bytes(index.allocated(key.entry))),
            ui_kit::tokens::TextRole::MonoSmall,
            false,
        )
        .width_pt
        .ceil()
            + 26.;
        let right_reserve = (fda_w + size_w + theme::PAD).max(110.);
        let max_w = (ui.available_width() - right_reserve).max(120.);
        if self.split_path_bar {
            let ancestors = chain(index, key.entry);
            let labels: Vec<(String, bool)> = ancestors
                .iter()
                .enumerate()
                .map(|(idx, &id)| {
                    let label = if idx == 0 {
                        index.volume.mount.display().to_string()
                    } else {
                        name(index, id).into_owned()
                    };
                    (label, index.is_dir(id))
                })
                .collect();
            let refs: Vec<(&str, bool)> = labels
                .iter()
                .map(|(label, is_dir)| (label.as_str(), *is_dir))
                .collect();
            if let Some(clicked) = c::path_breadcrumbs(ui, &refs, max_w, s.jump_folder_tip) {
                out.push(Action::Browse(Op::JumpFolder(
                    key.volume,
                    ancestors[clicked],
                )));
            }
        } else {
            let full = path(index, key.entry).display().to_string();
            let kind = if index.is_dir(key.entry) {
                Icon::Folder
            } else {
                Icon::File
            };
            let btn = c::status_path_button(ui, kind, &full, max_w);
            if c::tooltip(btn, format!("{full}\n{}", s.copy_path_tip)).clicked() {
                out.push(Action::CopyText(full));
            }
        }
        c::status_trailing_mono(ui, format!("· {}", bytes(index.allocated(key.entry))));
    }

    pub fn draw(&self, ctx: &Context, inset: f32, state: &mut Settings) -> Vec<Action> {
        let l = look(ctx);
        let s = self.s;
        let mut out = vec![];
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                ui_kit::layers::backdrop(ui);
                let (top, r, bottom) = regions(ui.max_rect(), l);
                if !r.is_positive() {
                    return;
                }
                let mut tiles = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(r)
                        .layout(Layout::top_down(Align::Min)),
                );
                if self.modal_open {
                    ui_kit::layers::freeze(&mut tiles);
                }
                let labels = Labels {
                    application: crate::NAME,
                    maximize: s.maximize,
                    restore: s.restore,
                    detach: s.detach,
                    dock: s.dock,
                    close: s.close,
                    empty: s.empty,
                };
                let intents = state.tiles.show(
                    &mut tiles,
                    labels,
                    |panel| panel.describe(s),
                    |panel| match panel {
                        Panel::Volumes | Panel::Inspector | Panel::Server => {
                            ui_kit::tokens::TilePadding::Panel
                        }
                        _ => ui_kit::tokens::TilePadding::Flush,
                    },
                    |panel, ui| {
                        if ui.ctx().viewport_id() != egui::ViewportId::ROOT {
                            out.extend(
                                crate::commands::pressed(ui.ctx(), self.table, false)
                                    .into_iter()
                                    .map(Action::Run),
                            );
                        }
                        let mut actions = vec![];
                        self.panels.show(panel, ui, &mut actions);
                        out.extend(actions.into_iter().map(Action::Browse));
                    },
                );
                out.extend(intents.into_iter().map(Action::Tile));
                for (id, r) in [("top", top), ("bottom", bottom)] {
                    ui_kit::layers::chrome(ctx, egui::Id::new(id), r, |ui| {
                        let mut strip = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt(id)
                                .max_rect(r)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        strip.set_clip_rect(r);
                        if self.modal_open {
                            ui_kit::layers::freeze(&mut strip);
                        }
                        if id == "top" {
                            self.bar(
                                &mut strip,
                                (inset - l.margin + theme::PAD).max(0.),
                                &state.tiles,
                                &mut out,
                            );
                        } else {
                            ui_kit::layers::retained(
                                &mut strip,
                                "status",
                                self.panels.catalog.is_some(),
                                |ui| self.status(ui, &state.tiles, &mut out),
                            );
                        }
                    });
                }
            });
        if state.tiles.len() > 1 && !self.modal_open {
            prepare_navigation(ctx, s);
        }
        out
    }
}

fn prepare_navigation(ctx: &Context, s: &Strings) {
    let icons = [Icon::ChevronLeft, Icon::ChevronRight]
        .into_iter()
        .chain(Panel::ALL.into_iter().map(|panel| panel.describe(s).1));
    let captions = [
        (s.tree, true),
        (s.extensions, true),
        (s.map, true),
        (s.allocated, true),
        (s.logical, false),
        (s.source_volume, true),
        (s.source_folder, false),
        (s.source_results, false),
    ];
    c::prepare_navigation(ctx, icons, captions.into_iter());
}

#[cfg(test)]
mod perf_tests {
    use super::*;
    use crate::{
        app::{events::Monitor, navigation::PanelFocus, sharing::Sharing},
        browser::Model,
        disk::Request,
        engine::{Engine, Filter, Notice},
        preferences::{DragConfig, Settings},
    };
    use fs_index::VolumeId;
    use std::time::{Duration, Instant};

    fn wait_catalog(engine: &Engine, done: impl Fn(&crate::engine::Catalog) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            if done(&engine.catalog.read().expect("catalog")) {
                return;
            }
            assert!(Instant::now() < deadline, "catalog wait timed out");
            match engine.notices.recv_timeout(Duration::from_millis(20)) {
                Ok(Notice::Failed(_, e)) => panic!("load failed: {}", e.detail),
                Ok(Notice::Error(e)) => panic!("engine error: {e}"),
                Ok(Notice::Loaded(..) | Notice::Mounts(_))
                | Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                    panic!("worker stopped")
                }
            }
        }
    }

    struct BenchEnv<'a> {
        strings: &'static Strings,
        table: &'a [Spec],
        sharing: &'a Sharing,
        monitor: &'a Monitor,
        model: &'a Model,
        catalog: &'a crate::engine::Catalog,
    }

    fn run_frame(
        ctx: &Context,
        screen: egui::Rect,
        t: f64,
        env: &BenchEnv<'_>,
        settings: &mut Settings,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(t),
            predicted_dt: 1.0 / 60.0,
            focused: true,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            let view = View {
                s: env.strings,
                table: env.table,
                panels: panels::View {
                    sharing: env.sharing,
                    events: panels::events::View {
                        monitor: env.monitor,
                        store: None,
                        drops: 0,
                        exporting: false,
                        strings: env.strings,
                        focused: false,
                    },
                    model: env.model,
                    widths: settings.widths,
                    created_width: settings.created_width,
                    show_created_column: settings.general.search.columns.show_created_column,
                    tree_name_width: settings.tree_name_width,
                    catalog: Some(env.catalog),
                    strings: env.strings,
                    table: env.table,
                    access: panels::AccessState::FullDisk,
                    focus: PanelFocus::default(),
                    drag: DragConfig::default(),
                    library: None,
                    can_paste_files: false,
                },
                unread: false,
                workspace: settings.tiles.current(),
                modal_open: false,
                split_path_bar: settings.split_path_bar,
            };
            let _ = view.draw(ctx, 78., settings);
        })
    }

    fn build_bench_fixture(ctx: &Context) -> (tempfile::TempDir, Engine, Filter, Request) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().canonicalize().expect("canonicalize");
        let root = home.join("bench_scope");
        std::fs::create_dir(&root).expect("create root");
        let exts = ["rs", "mp4", "png", "pdf", "zip", "json", "md", "wav"];
        for d in 0..20 {
            let dir = root.join(format!("folder_{d:02}"));
            std::fs::create_dir(&dir).expect("create dir");
            for f in 0..25 {
                let ext = exts[(d * 25 + f) % exts.len()];
                let p = dir.join(format!("item_{d:02}_{f:02}.{ext}"));
                std::fs::write(&p, vec![b'a'; (d + 1) * 512 + f * 128]).expect("write file");
            }
        }
        let vol = VolumeId(1);
        let mut engine = Engine::new(ctx, &home, vec![root.clone()]).expect("engine");
        let mount = fs_macos::volumes::inspect(&root).expect("inspect");
        engine.load(vol, mount, false).expect("load");
        let mut filter = Filter::default();
        filter.enabled.insert(vol);
        let ticket = engine.query(filter.clone()).expect("query");
        wait_catalog(&engine, |c| c.ticket == ticket && c.rows.len() > 400);
        let disk_req = {
            let cat = engine.catalog.read().expect("catalog");
            let idx = cat.index(vol).expect("index");
            let mut req = Request::new(idx);
            req.size = vec2(960., 520.);
            req
        };
        engine.disk(Some(disk_req.clone())).expect("disk");
        wait_catalog(&engine, |c| !c.disk.tree.is_empty());
        (tmp, engine, filter, disk_req)
    }

    #[test]
    fn search_status_leaves_totals_to_inspector_and_keeps_selection_details() -> anyhow::Result<()>
    {
        let _registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
        let ctx = Context::default();
        let look = theme::Look::default();
        theme::apply(&ctx, look, theme::Palette::new(false, look.accent));
        let (_tmp, mut engine, filter, disk) = build_bench_fixture(&ctx);
        let mut model = Model {
            ticket: engine.catalog.read().expect("catalog").ticket,
            filter,
            disk: Some(disk),
            ..Model::default()
        };
        model.insights.origin = crate::unified::Origin::Results;
        let mut settings = Settings::default();
        let strings = &crate::i18n::EN;
        let sharing = Sharing::new();
        let monitor = Monitor::default();
        let table = crate::commands::table(
            crate::i18n::Locale::EN,
            &settings.tiles,
            &settings.shortcuts,
            false,
        );
        let mut time = 0.;
        let mut render = |model: &Model, width| {
            let c = engine.catalog.read().expect("catalog");
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 740.));
            let env = BenchEnv {
                strings,
                table: &table,
                sharing: &sharing,
                monitor: &monitor,
                model,
                catalog: &c,
            };
            time += 0.5;
            ui_kit::text::begin_capture(&ctx);
            drop(run_frame(&ctx, screen, time, &env, &mut settings));
            let words = ui_kit::text::take_captured(&ctx);
            let count = format!("{} {}", grouped(c.rows.len()), strings.results);
            assert!(!words.iter().any(|w| w.starts_with(&count)), "{count}");
            words
        };
        render(&model, 720.);
        let tick = crossbeam_channel::tick(Duration::from_millis(10));
        let deadline = Instant::now() + Duration::from_secs(8);
        while model.insights.results().is_none() {
            tick.recv_deadline(deadline)?;
            crate::app::search::poll_disk_insights(&ctx, &engine, &mut model);
        }
        render(&model, 1680.);
        let ready = render(&model, 1680.);
        assert!(ready.iter().any(|w| w == strings.matched_files));
        {
            let c = engine.catalog.read().expect("catalog");
            model
                .selected
                .select(&c, c.at(0), Some(0), egui::Modifiers::NONE);
            model
                .selected
                .select(&c, c.at(1), Some(1), egui::Modifiers::COMMAND);
        }
        let words = render(&model, 1680.);
        let selection = format!("2 {} · ", strings.selected);
        assert!(words.iter().any(|s| s.starts_with(&selection)));
        engine.shutdown()
    }

    #[test]
    fn measure_gpu_draw_calls_and_idle_fps() {
        let ctx = egui::Context::default();
        ui_kit::theme::apply(
            &ctx,
            ui_kit::theme::Look::default(),
            ui_kit::theme::Palette::new(true, ui_kit::tokens::Accent::default()),
        );
        let (_tmp, mut engine, filter, disk_req) = build_bench_fixture(&ctx);
        let mut settings = Settings::default();
        let mut model = Model {
            filter,
            disk: Some(disk_req),
            ..Model::default()
        };
        let sharing = Sharing::new();
        let monitor = Monitor::default();
        let strings = settings.locale.strings();
        let catalog_guard = engine.catalog.read().expect("catalog");
        if !catalog_guard.rows.is_empty() {
            let first = catalog_guard.at(0);
            model
                .selected
                .select(&catalog_guard, first, Some(0), egui::Modifiers::NONE);
        }

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1680., 860.));
        let mut t = 1.0_f64;
        for (ws_idx, ws_name) in [
            (0usize, "Search"),
            (1, "Disk+Treemap"),
            (2, "Events"),
            (3, "Server"),
        ] {
            settings.tiles.switch(ws_idx);
            let table = crate::commands::table(
                settings.locale.resolve(),
                &settings.tiles,
                &settings.shortcuts,
                model.selected.primary.is_some(),
            );
            let env = BenchEnv {
                strings,
                table: &table,
                sharing: &sharing,
                monitor: &monitor,
                model: &model,
                catalog: &catalog_guard,
            };
            for _ in 0..90 {
                t += 1.0 / 60.0;
                let _ = run_frame(&ctx, screen, t, &env, &mut settings);
            }
            let (mut total_us, mut shapes, mut draw_calls, mut verts, mut tris) = (0, 0, 0, 0, 0);
            let mut last_delay = Duration::ZERO;
            for _ in 0..10 {
                t += 1.0 / 60.0;
                let start = Instant::now();
                let out = run_frame(&ctx, screen, t, &env, &mut settings);
                shapes = out.shapes.len();
                let prims = ctx.tessellate(out.shapes, 2.0);
                total_us += start.elapsed().as_micros();
                draw_calls = prims.len();
                verts = prims
                    .iter()
                    .map(|p| match &p.primitive {
                        egui::epaint::Primitive::Mesh(m) => m.vertices.len(),
                        egui::epaint::Primitive::Callback(_) => 0,
                    })
                    .sum();
                tris = prims
                    .iter()
                    .map(|p| match &p.primitive {
                        egui::epaint::Primitive::Mesh(m) => m.indices.len() / 3,
                        egui::epaint::Primitive::Callback(_) => 0,
                    })
                    .sum();
                last_delay = out
                    .viewport_output
                    .get(&egui::ViewportId::ROOT)
                    .map_or(Duration::MAX, |v| v.repaint_delay);
            }
            assert_eq!(last_delay, Duration::MAX, "{ws_name} leaked idle repaint");
            assert!(
                draw_calls < 140,
                "{ws_name} draw-call regression: {draw_calls}"
            );
            eprintln!(
                "[PERF] {ws_name:<12} | draw_calls={draw_calls:>4} | shapes={shapes:>4} | verts={verts:>6} | tris={tris:>6} | avg_ms={:.3} | idle_repaint_delay={last_delay:?}",
                (total_us as f64) / 10_000.0
            );
        }

        drop(catalog_guard);
        engine.shutdown().expect("shutdown");
    }
}
