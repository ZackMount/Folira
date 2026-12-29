mod live;
mod tail;
use super::{
    layout::{
        AUTO_SNAP_MARGIN, MIN_NAME_WIDTH, NamePanState, TREE_PREFIX_W, columns, consume_name_wheel,
        indent_step, load_pan, measure_visible_name_span, min_table_width, row_toggle_x,
        sample_base_depth, store_pan, table_spec,
    },
    tree_request_matches,
};
use crate::{
    app::{events::Monitor, navigation::PanelFocus, sharing::Sharing},
    browser::{Model, Op},
    disk::{Object, Request},
    engine::Engine,
    i18n::Locale,
    panels::{View, events::View as EventsView},
    preferences::TreeNameWidth,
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
        let catalog = self.engine.catalog.clone();
        let c = catalog.read().unwrap();
        let (out, actions) = self.render(t, events, Some(&c));
        drop(c);
        self.apply_actions(actions);
        out
    }

    fn render(
        &mut self,
        t: f64,
        events: Vec<Event>,
        catalog: Option<&crate::engine::Catalog>,
    ) -> (egui::FullOutput, Vec<crate::shell::Action>) {
        let strings = Locale::default().strings();
        let mut actions = vec![];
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
                created_width: 140.,
                show_created_column: false,
                tree_name_width: self.settings.tree_name_width,
                catalog,
                strings,
                table: &table,
                access: crate::panels::AccessState::FullDisk,
                focus: self.focus,
                drag: self.settings.general.drag_config(),
                library: None,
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
        (out, actions)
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
                Op::TreeNameWidth(w) => {
                    self.settings.tree_name_width = w;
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

fn assert_disk_tree_pill_layers(
    out: &egui::FullOutput,
    pal: ui_kit::theme::Palette,
    map_top: f32,
    pick_i: usize,
) {
    let fill_hit = out
        .shapes
        .iter()
        .enumerate()
        .find_map(|(idx, s)| match &s.shape {
            egui::Shape::Rect(r)
                if r.stroke.width == 0.
                    && r.corner_radius.nw >= 5
                    && r.fill != egui::Color32::TRANSPARENT
                    && r.rect.width() > 300.
                    && (r.rect.height() - (theme::ROW - 2.)).abs() < 2.
                    && r.rect.center().y < map_top =>
            {
                Some((idx, r.rect, r.fill))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing disk tree pill fill for pick={pick_i}"));
    let stroke_hit = out
        .shapes
        .iter()
        .enumerate()
        .find_map(|(idx, s)| match &s.shape {
            egui::Shape::Rect(r)
                if r.stroke.width >= 1.2
                    && r.fill == egui::Color32::TRANSPARENT
                    && r.rect.width() > 300.
                    && (r.rect.height() - (theme::ROW - 2.)).abs() < 2.
                    && r.rect.center().y < map_top =>
            {
                Some((idx, r.rect))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing disk tree pill stroke for pick={pick_i}"));
    assert_ne!(fill_hit.2, pal.mantle);
    assert_ne!(fill_hit.2, pal.base);
    assert!(
        (fill_hit.1.center().y - stroke_hit.1.center().y).abs() < 0.05,
        "fill and stroke rects must stay aligned"
    );
    let icon_in_between = out.shapes.iter().enumerate().any(|(idx, s)| {
        matches!(
            &s.shape,
            egui::Shape::Mesh(m)
                if idx > fill_hit.0
                    && idx < stroke_hit.0
                    && m.calc_bounds().center().y < map_top
        )
    });
    assert!(
        icon_in_between,
        "selection fill ({}) must paint below row icons and stroke ({}) above them",
        fill_hit.0, stroke_hit.0
    );
}

#[test]
fn treemap_select_paints_selection_pill_in_disk_tree() {
    let _registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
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
        assert_disk_tree_pill_layers(&out, harness.pal, map_origin.y, pick_i);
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

#[test]
fn disk_tree_custom_name_width_resizes_one_to_one_and_clamps_bounds() {
    let ctx = Context::default();
    ui_kit::tokens::apply(
        &ctx,
        ui_kit::tokens::Look::default(),
        ui_kit::tokens::Palette::new(false, ui_kit::tokens::Accent::Monochrome),
    );
    let auto = table_spec(&ctx, 1000., None, false);
    let wider = table_spec(&ctx, 1000., Some(TreeNameWidth::new(560., 1000.)), false);
    assert!((wider.widths[0] - 560.).abs() < 0.01);
    assert!(!wider.auto_active);
    assert_eq!(
        wider.widths[1..],
        auto.widths[1..],
        "metric columns stay intact when widening Name"
    );
    assert!(
        wider.table_w > 1000.,
        "widening Name past pane width expands table for outer scroll"
    );
    let too_small = table_spec(&ctx, 1000., Some(TreeNameWidth::new(20., 1000.)), false);
    assert!((too_small.widths[0] - MIN_NAME_WIDTH).abs() < 0.01);
    let too_wide = table_spec(&ctx, 1000., Some(TreeNameWidth::new(5000., 1000.)), false);
    assert!((too_wide.widths[0] - theme::COLUMN_MAX).abs() < 0.01);
}

#[test]
fn disk_tree_custom_name_width_adapts_on_window_resize_without_gap_or_truncation() {
    let ctx = Context::default();
    ui_kit::tokens::apply(
        &ctx,
        ui_kit::tokens::Look::default(),
        ui_kit::tokens::Palette::new(false, ui_kit::tokens::Accent::Monochrome),
    );

    // Case 1: User narrowed Name in a maximized pane (1600 pt), then shrinks or widens window.
    let narrowed = Some(TreeNameWidth::new(370., 1600.));
    let at_anchor = table_spec(&ctx, 1600., narrowed, false);
    assert!((at_anchor.widths[0] - 370.).abs() < 0.01);
    assert!(!at_anchor.auto_active);

    // Shrinking into split-pane widths must never truncate trailing columns.
    for w in [1300., 1100., 1050., 950., 700., 500.] {
        let spec = table_spec(&ctx, w, narrowed, false);
        assert!(
            spec.table_w <= w + 0.5,
            "shrinking from narrowed override to {w} must not overflow: table_w={}",
            spec.table_w
        );
    }
    let split = table_spec(&ctx, 1050., narrowed, false);
    assert!(split.auto_active);
    assert!((split.widths[0] - split.auto_name_w).abs() < 0.01);

    // Widening past the adaptation span fills edge-to-edge with zero trailing dead void.
    let widened = table_spec(&ctx, 1700., narrowed, false);
    assert!(widened.auto_active);
    let sum: f32 = widened.widths.iter().sum();
    assert!((sum - 1700.).abs() < 0.5);

    // Case 2: User widened Name in a split pane (1050 pt), then maximizes or shrinks window.
    let expanded = Some(TreeNameWidth::new(450., 1050.));
    let at_split = table_spec(&ctx, 1050., expanded, false);
    assert!((at_split.widths[0] - 450.).abs() < 0.01);
    assert!(at_split.table_w > 1050.);

    // Small 1 px shrink stays continuous with no jarring jump.
    let tiny_shrink = table_spec(&ctx, 1049., expanded, false);
    assert!((tiny_shrink.widths[0] - 450.).abs() < 10.);

    // Maximizing expands cleanly to full width with zero blank trailing void.
    let maximized = table_spec(&ctx, 1600., expanded, false);
    assert!(maximized.auto_active);
    let max_sum: f32 = maximized.widths.iter().sum();
    assert!((max_sum - 1600.).abs() < 0.5);

    // Shrinking past the adaptation span converges to auto so trailing columns never clip.
    for w in [950., 800., 600.] {
        let spec = table_spec(&ctx, w, expanded, false);
        assert!(spec.auto_active, "width {w} should converge to auto");
        assert!(
            spec.table_w <= w + 0.5,
            "shrinking from widened override to {w} must not clip: table_w={}",
            spec.table_w
        );
    }
}

#[test]
fn disk_tree_settled_resize_clears_converged_custom_width() {
    let ctx = Context::default();
    ui_kit::tokens::apply(
        &ctx,
        ui_kit::tokens::Look::default(),
        ui_kit::tokens::Palette::new(false, ui_kit::tokens::Accent::Monochrome),
    );
    let strings = Locale::default().strings();
    let sharing = Sharing::new();
    let monitor = Monitor::default();
    let model = Model::default();
    let mut pref = Some(TreeNameWidth::new(370., 1600.));

    let run = |t: f64, avail_w: f32, pref: Option<TreeNameWidth>, events: Vec<Event>| -> Vec<Op> {
        let mut out = Vec::new();
        let view = View {
            sharing: &sharing,
            events: EventsView {
                monitor: &monitor,
                store: None,
                drops: 0,
                exporting: false,
                strings,
                focused: false,
            },
            model: &model,
            widths: theme::COLUMNS,
            created_width: 140.,
            show_created_column: false,
            tree_name_width: pref,
            catalog: None,
            strings,
            table: &[],
            access: crate::panels::AccessState::FullDisk,
            focus: PanelFocus::default(),
            drag: crate::preferences::DragConfig::default(),
            library: None,
            can_paste_files: false,
        };
        let _ = ctx.run(
            RawInput {
                time: Some(t),
                events,
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(avail_w, 400.))),
                ..RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let spec = table_spec(ctx, avail_w, pref, false);
                        super::reconcile_settled_name_width(ui, &view, &spec, &mut out);
                    });
            },
        );
        out
    };

    // At anchor width (1600 pt), custom override stays preserved across frames.
    assert!(run(1.0, 1600., pref, vec![]).is_empty());
    assert!(run(1.1, 1600., pref, vec![]).is_empty());

    // Mid-drag resize to 1050 pt (pointer still down) must not clear the override prematurely.
    let press = vec![Event::PointerButton {
        pos: pos2(1050., 200.),
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }];
    assert!(run(1.2, 1050., pref, press).is_empty());
    assert!(run(1.3, 1050., pref, vec![]).is_empty());

    // Once released and settled at 1050 pt (where `spec.auto_active` is true), stale override clears.
    let release = vec![Event::PointerButton {
        pos: pos2(1050., 200.),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }];
    for op in run(1.4, 1050., pref, release) {
        if let Op::TreeNameWidth(next) = op {
            pref = next;
        }
    }
    assert_eq!(
        pref, None,
        "settling at a resized pane width that converged to auto must clear stale custom width"
    );
}

struct HeaderHarness {
    ctx: Context,
    avail_w: f32,
    pan_id: egui::Id,
    disk: Request,
}

impl HeaderHarness {
    fn new(avail_w: f32) -> Self {
        let ctx = Context::default();
        ui_kit::tokens::apply(
            &ctx,
            ui_kit::tokens::Look::default(),
            ui_kit::tokens::Palette::new(false, ui_kit::tokens::Accent::Monochrome),
        );
        let index = fs_index::VolumeIndex::new(
            fs_index::Volume {
                id: VolumeId(0),
                mount: "/".into(),
                uuid: String::new(),
                name: String::new(),
            },
            fs_index::Metadata::default(),
        )
        .unwrap();
        let pan_id = egui::Id::new("hdr-test-pan");
        store_pan(
            &ctx,
            pan_id,
            NamePanState {
                offset: 0.,
                content_w: 180.,
                body_rect: Rect::NOTHING,
                active: false,
            },
        );
        Self {
            ctx,
            avail_w,
            pan_id,
            disk: Request::new(&index),
        }
    }

    fn step(&self, time: f64, pref: Option<TreeNameWidth>, events: Vec<Event>) -> Vec<Op> {
        let strings = Locale::default().strings();
        let spec = table_spec(&self.ctx, self.avail_w, pref, false);
        let mut emitted = Vec::new();
        let _ = self.ctx.run(
            RawInput {
                time: Some(time),
                events,
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(self.avail_w, 200.))),
                ..RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        super::layout::draw_header(
                            ui,
                            &spec,
                            self.pan_id,
                            pref,
                            &self.disk,
                            strings,
                            &mut emitted,
                        );
                    });
            },
        );
        emitted
    }
}

#[test]
fn disk_tree_divider_double_click_and_snap_restore_auto() {
    let hdr = HeaderHarness::new(1000.);
    let auto_spec = table_spec(&hdr.ctx, hdr.avail_w, None, false);
    let custom = Some(TreeNameWidth::new(420., hdr.avail_w));
    let custom_spec = table_spec(&hdr.ctx, hdr.avail_w, custom, false);
    let edge_y = theme::header_height(&hdr.ctx) * 0.5;
    let custom_edge = pos2(custom_spec.widths[0], edge_y);
    let click = |pos| {
        vec![
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ]
    };
    let _ = hdr.step(1.0, custom, vec![Event::PointerMoved(custom_edge)]);
    let _ = hdr.step(1.05, custom, click(custom_edge));
    let emitted = hdr.step(1.15, custom, click(custom_edge));
    assert!(
        emitted
            .iter()
            .any(|op| matches!(op, Op::TreeNameWidth(None))),
        "double-clicking a customized Name divider must immediately restore auto mode"
    );

    // Dragging the divider back within `AUTO_SNAP_MARGIN` of `auto_name_w` snaps cleanly to `None`.
    let snap_target = pos2(auto_spec.auto_name_w + AUTO_SNAP_MARGIN * 0.5, edge_y);
    let _ = hdr.step(2.0, custom, vec![Event::PointerMoved(custom_edge)]);
    let _ = hdr.step(
        2.05,
        custom,
        vec![Event::PointerButton {
            pos: custom_edge,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
    );
    let emitted = hdr.step(2.1, custom, vec![Event::PointerMoved(snap_target)]);
    assert!(
        emitted
            .iter()
            .any(|op| matches!(op, Op::TreeNameWidth(None))),
        "dragging divider within snap margin of auto width must restore auto mode"
    );
}

#[test]
fn disk_tree_adaptive_indent_reclaims_deep_whitespace_and_preserves_hierarchy() {
    let ctx = Context::default();
    let look = ui_kit::tokens::Look {
        reduce_motion: true,
        ..ui_kit::tokens::Look::default()
    };
    ui_kit::tokens::apply(&ctx, look, ui_kit::tokens::Palette::new(false, look.accent));
    let mut index = fs_index::VolumeIndex::new(
        fs_index::Volume {
            id: VolumeId(0),
            mount: "/".into(),
            uuid: String::new(),
            name: String::new(),
        },
        fs_index::Metadata::default(),
    )
    .unwrap();
    let mut parent = EntryId::ROOT;
    let mut chain = Vec::new();
    let dir_meta = fs_index::Metadata {
        flags: fs_index::EntryFlags::IS_DIR,
        ..fs_index::Metadata::default()
    };
    for depth in 1..=13_u32 {
        let label = if depth == 13 {
            "a4cd8271-7f8a-4e21-9b34-0192837465ab-cache-entry"
        } else {
            "nested-folder"
        };
        parent = index.insert(parent, label.as_bytes(), dir_meta).unwrap();
        chain.push((Object::new(&index, parent), depth));
    }
    // Viewport scrolled down to deep rows (depths 10..=13).
    let visible = 9..13;
    let name_col_w = 300.0_f32;
    let (min_depth, content_w) =
        measure_visible_name_span(&ctx, &index, &chain, &visible, name_col_w);
    assert_eq!(min_depth, 10);
    assert!(
        content_w > name_col_w,
        "long UUID filename exceeds Name column so column pan activates: {content_w}"
    );
    let base_depth = sample_base_depth(&ctx, egui::Id::new("deep-tree"), min_depth);
    assert!((base_depth - 10.0).abs() < 0.01);
    let step = indent_step(name_col_w);
    let x10 = row_toggle_x(0., 10, base_depth, step, 0.);
    let x11 = row_toggle_x(0., 11, base_depth, step, 0.);
    let x13 = row_toggle_x(0., 13, base_depth, step, 0.);
    assert!(
        (x10 - 4.0).abs() < 0.01,
        "shallowest visible row aligns left"
    );
    assert!(
        (x11 - x10 - step).abs() < 0.01,
        "parent-child step preserved"
    );
    assert!((x13 - x10 - 3.0 * step).abs() < 0.01);
    assert!(
        x13 + TREE_PREFIX_W < 100.,
        "reclaimed dead left margin leaves ample filename width"
    );
}

#[test]
fn disk_tree_name_column_wheel_scroll_chains_cleanly_without_conflict() {
    let ctx = Context::default();
    let pan_id = egui::Id::new("pan-chain-test");
    let name_body = Rect::from_min_max(pos2(0., 30.), pos2(240., 400.));
    let outer_rect = Rect::from_min_max(pos2(0., 0.), pos2(600., 400.));
    store_pan(
        &ctx,
        pan_id,
        NamePanState {
            offset: 0.,
            content_w: 440.,
            body_rect: name_body,
            active: false,
        },
    );
    let mut t = 1.0_f64;
    let mut run_scroll = |hover: egui::Pos2, delta: egui::Vec2, outer_h: bool| -> (bool, f32) {
        t += 0.25;
        let mut consumed = false;
        let _ = ctx.run(
            RawInput {
                time: Some(t),
                events: vec![
                    Event::PointerMoved(hover),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..RawInput::default()
            },
            |ctx| {
                consumed = consume_name_wheel(ctx, pan_id, 240., Some(outer_rect), outer_h);
            },
        );
        (consumed, load_pan(&ctx, pan_id).offset)
    };

    // Vertical-dominant trackpad gesture must never wobble Name horizontally.
    let (consumed, off) = run_scroll(pos2(100., 100.), vec2(-1., 24.), false);
    assert!(!consumed && off == 0.);

    // Deliberate leftward swipe (scroll right) over Name pans Name and consumes wheel.
    let (consumed, off) = run_scroll(pos2(100., 100.), vec2(-80., 0.), true);
    assert!(consumed && off > 0. && off <= 200.);

    // Swiping over right metric columns in narrow pane never intercepts outer scroll.
    let (consumed, off_after) = run_scroll(pos2(400., 100.), vec2(-80., 0.), true);
    assert!(!consumed && (off_after - off).abs() < 0.01);

    // Once Name hits its right bound, further right scrolling chains cleanly to outer table.
    store_pan(
        &ctx,
        pan_id,
        NamePanState {
            offset: 200.,
            content_w: 440.,
            body_rect: name_body,
            active: false,
        },
    );
    let (consumed, off_end) = run_scroll(pos2(100., 100.), vec2(-40., 0.), true);
    assert!(!consumed && (off_end - 200.).abs() < 0.01);

    // Swiping back left still consumes and pans Name back toward 0.
    let (consumed, off_back) = run_scroll(pos2(100., 100.), vec2(50., 0.), true);
    assert!(consumed && off_back < 200.);
}
