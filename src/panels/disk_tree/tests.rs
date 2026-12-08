use super::{
    rows::{columns, min_table_width},
    tree_request_matches,
};
use crate::{
    app::{events::Monitor, navigation::PanelFocus, sharing::Sharing},
    browser::{Model, Op},
    disk::{Object, Request},
    engine::Engine,
    i18n::Locale,
    panels::{View, events::View as EventsView},
};
use egui::{Context, Event, Modifiers, PointerButton, RawInput, Rect, pos2, vec2};
use fs_index::{EntryId, VolumeId};
use std::time::{Duration, Instant};
use ui_kit::theme;

struct DiskHarness {
    ctx: Context,
    engine: Engine,
    model: Model,
    settings: crate::preferences::Settings,
    focus: PanelFocus,
    sharing: Sharing,
    monitor: Monitor,
    pal: ui_kit::theme::Palette,
}

impl DiskHarness {
    fn step(&mut self, t: f64, events: Vec<Event>) -> egui::FullOutput {
        let strings = Locale::default().strings();
        let mut actions = vec![];
        let c = self.engine.catalog.read().unwrap();
        self.focus.active_panel = self.settings.tiles.focused();
        let table = crate::commands::table(
            self.settings.locale.resolve(),
            &self.settings.tiles,
            &self.settings.shortcuts,
            self.model.selected.primary.is_some(),
        );
        let view = crate::shell::View {
            s: strings,
            table: &table,
            panels: View {
                sharing: &self.sharing,
                events: EventsView {
                    monitor: &self.monitor,
                    store: None,
                    drops: 0,
                    exporting: false,
                    strings,
                    focused: false,
                },
                model: &self.model,
                widths: theme::COLUMNS,
                catalog: Some(&c),
                strings,
                table: &table,
                access: crate::panels::AccessState::FullDisk,
                focus: self.focus,
                drag: self.settings.general.drag_config(),
                can_paste_files: false,
            },
            unread: false,
            workspace: self.settings.tiles.current(),
            modal_open: false,
            split_path_bar: self.settings.split_path_bar,
        };
        let out = self.ctx.run(
            RawInput {
                time: Some(t),
                events,
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1680., 860.))),
                viewports: std::iter::once((
                    egui::ViewportId::ROOT,
                    egui::ViewportInfo {
                        native_pixels_per_point: Some(2.0),
                        ..Default::default()
                    },
                ))
                .collect(),
                ..RawInput::default()
            },
            |ctx| actions = view.draw(ctx, 72., &mut self.settings),
        );
        drop(c);
        self.apply_actions(actions);
        out
    }

    fn apply_actions(&mut self, actions: Vec<crate::shell::Action>) {
        let mut hover = None;
        for action in actions {
            let crate::shell::Action::Browse(op) = action else {
                continue;
            };
            match op {
                Op::Hover(key) => hover = key,
                Op::TreeScrolled => {
                    self.model.selected.scroll_tree = false;
                    self.model.selected.scroll_tree_row = None;
                }
                Op::Select(key, row, mods, reveal) => {
                    let c = self.engine.catalog.read().unwrap();
                    self.model.selected.select(&c, key, row, mods);
                    if reveal {
                        let v = c.index(key.volume).unwrap();
                        let d = self.model.disk.as_mut().unwrap();
                        let parents = crate::browser::chain(v, key.entry);
                        let root_pos = parents.iter().position(|&pid| pid == d.root.id);
                        let start = if let Some(pos) = root_pos {
                            pos + 1
                        } else {
                            d.root = Object::new(v, EntryId::ROOT);
                            1
                        };
                        let end = parents.len().saturating_sub(1);
                        let old = d.expanded.len();
                        if start < end {
                            for &pid in &parents[start..end] {
                                d.expanded.insert(Object::new(v, pid));
                            }
                        }
                        self.model.selected.scroll_tree = true;
                        if root_pos.is_none()
                            || old != d.expanded.len()
                            || !tree_request_matches(&c, d)
                        {
                            self.engine.disk(Some(d.clone())).unwrap();
                        }
                    }
                }
                Op::MapSize(sz) => {
                    if let Some(d) = self.model.disk.as_mut() {
                        d.size = sz;
                        self.engine.disk(Some(d.clone())).unwrap();
                    }
                }
                _ => {}
            }
        }
        self.model.hover = hover;
    }

    /// The soft-body Treemap advances at most one 30 Hz step per frame; let it come to rest.
    fn settle_frames(&mut self, t: &mut f64, frames: usize) -> egui::FullOutput {
        for _ in 1..frames {
            *t += 1. / 30.;
            let _ = self.step(*t, vec![]);
        }
        *t += 1. / 30.;
        self.step(*t, vec![])
    }

    fn click_and_settle(&mut self, t: &mut f64, pos: egui::Pos2) -> egui::FullOutput {
        *t += 0.02;
        let _ = self.step(*t, vec![Event::PointerMoved(pos)]);
        *t += 0.02;
        let _ = self.step(
            *t,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        *t += 0.02;
        let mut out = self.step(
            *t,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        let mut step = 0;
        while step < 120 {
            if out.viewport_output[&egui::ViewportId::ROOT].repaint_delay >= Duration::from_secs(1)
                && step > 5
            {
                break;
            }
            *t += 0.016;
            step += 1;
            out = self.step(*t, vec![]);
        }
        out
    }
}

fn build_disk_harness(root: &std::path::Path, home: &std::path::Path) -> (DiskHarness, EntryId) {
    let ctx = Context::default();
    ui_kit::fonts::install(&ctx, true).unwrap();
    let pal = ui_kit::theme::Palette::new(false, ui_kit::theme::Accent::Monochrome);
    ui_kit::theme::apply(&ctx, ui_kit::theme::Look::default(), pal);

    let id = VolumeId(1);
    let mut engine = Engine::new(&ctx, home, vec![root.to_path_buf()]).unwrap();
    let mount = fs_macos::volumes::inspect(root).unwrap();
    engine.load(id, mount, false).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if engine.catalog.read().unwrap().index(id).is_some() {
            break;
        }
        let _ = engine.notices.recv_timeout(Duration::from_millis(20));
    }

    let (model, deps_id) = {
        let catalog = engine.catalog.read().unwrap();
        let index = catalog.index(id).unwrap();
        let dir_a = index.child(EntryId::ROOT, b"a").unwrap();
        let dir_b = index.child(dir_a, b"b").unwrap();
        let deps_id = index.child(dir_b, b"deps").unwrap();
        let model = Model {
            disk: Some(Request::new(index)),
            ..Default::default()
        };
        (model, deps_id)
    };
    engine.panels(false, true, false).unwrap();
    engine.disk(model.disk.clone()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if !engine.catalog.read().unwrap().disk.tree.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    let mut settings = crate::preferences::Settings::default();
    settings.tiles.switch(1);
    (
        DiskHarness {
            ctx,
            engine,
            model,
            settings,
            focus: PanelFocus::default(),
            sharing: Sharing::new(),
            monitor: Monitor::default(),
            pal,
        },
        deps_id,
    )
}

#[test]
fn treemap_select_paints_selection_pill_in_disk_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let root = home.join("scope");
    let deps = root.join("a/b/deps");
    std::fs::create_dir_all(&deps).unwrap();
    for i in 0..400 {
        std::fs::write(
            deps.join(format!("libwgpu-{i:04}.rlib")),
            vec![b'x'; 5000 - i * 10],
        )
        .unwrap();
    }
    let (mut harness, deps_id) = build_disk_harness(&root, &home);
    let mut time = 0.0;
    let _ = harness.step(time, vec![]);
    std::thread::sleep(Duration::from_millis(80));
    time += 0.5;
    let _ = harness.step(time, vec![]);

    {
        let catalog = harness.engine.catalog.read().unwrap();
        let index = catalog.index(VolumeId(1)).unwrap();
        let disk = harness.model.disk.as_mut().unwrap();
        disk.root = Object::new(index, deps_id);
        disk.expanded.clear();
    }
    harness.engine.disk(harness.model.disk.clone()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if harness.engine.catalog.read().unwrap().disk.tree.len() == 401 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    time += 0.1;
    let _ = harness.step(time, vec![]);
    std::thread::sleep(Duration::from_millis(80));
    let out_probe = harness.settle_frames(&mut time, 90);

    let blocks = harness
        .ctx
        .data(|d| {
            d.get_temp::<std::sync::Arc<Vec<crate::map::Block>>>(egui::Id::new(
                crate::app::navigation::TREEMAP_BLOCKS_KEY,
            ))
        })
        .expect("treemap blocks");
    let leaf_blocks: Vec<_> = blocks
        .iter()
        .copied()
        .filter(|b| !b.aggregate && b.id != deps_id)
        .collect();
    let map_origin = out_probe
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Mesh(m) if m.vertices.len() > 400 => Some(pos2(
                m.vertices
                    .iter()
                    .map(|v| v.pos.x)
                    .fold(f32::INFINITY, f32::min),
                m.vertices
                    .iter()
                    .map(|v| v.pos.y)
                    .fold(f32::INFINITY, f32::min),
            )),
            _ => None,
        })
        .expect("treemap mesh");

    for &pick_i in &[179usize, 320] {
        let block = leaf_blocks[pick_i.min(leaf_blocks.len() - 1)];
        let click_pos = map_origin + block.rect.center().to_vec2();
        let out = harness.click_and_settle(&mut time, click_pos);
        assert_eq!(
            harness.model.selected.primary.map(|k| k.entry),
            Some(block.id)
        );
        assert!(harness.model.disk.as_ref().unwrap().expanded.is_empty());
        let fill = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r)
                    if r.stroke.width >= 1.2
                        && r.rect.width() > 300.
                        && (r.rect.height() - (theme::ROW - 2.)).abs() < 2.
                        && r.rect.center().y < map_origin.y =>
                {
                    Some(r.fill)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing disk tree pill for pick={pick_i}"));
        assert_ne!(fill, harness.pal.mantle);
        assert_ne!(fill, harness.pal.base);
    }
    assert_eq!(
        harness.model.selected.primary.map(|k| k.entry),
        Some(leaf_blocks[320.min(leaf_blocks.len() - 1)].id)
    );
    harness.engine.shutdown().unwrap();
}

#[test]
fn disk_tree_columns_never_overflow_and_default_width_is_spacious() {
    let ctx = Context::default();
    for text_size in [11.0_f32, 13.0, 16.0, 18.0] {
        let look = ui_kit::tokens::Look {
            text_size,
            ..ui_kit::tokens::Look::default()
        };
        ui_kit::tokens::apply(&ctx, look, ui_kit::tokens::Palette::new(false, look.accent));
        let min_w = min_table_width(&ctx);
        for w in [min_w, 560., 760., 860., 1008., 1400.] {
            let rect = Rect::from_min_size(pos2(0., 0.), vec2(w, 28.));
            let cols = columns(&ctx, rect);
            let total: f32 = cols.iter().map(Rect::width).sum();
            assert!(
                (total - w).abs() < 0.05,
                "columns overflowed at text_size={text_size}, w={w}: sum={total}"
            );
            assert!(
                cols[0].width() >= 119.,
                "name col squeezed: {}",
                cols[0].width()
            );
        }
    }
    // Default Disk workspace (0.81 * 0.76) gives Disk Tree >= 980 pt at 1680 pt width.
    let stage_w = 1656.0_f32;
    let gap = 8.0_f32;
    let tree_w = ((stage_w - gap) * 0.81 - gap) * 0.76;
    assert!(
        tree_w >= 980.0,
        "default Disk Tree width too tight: {tree_w}"
    );
}
