mod geometry;
mod highlights;
mod labels;
mod lod;
mod minimap;
mod motion;
#[cfg(test)]
mod tests;
mod union;
pub(crate) mod viewport;

#[cfg(test)]
pub(crate) use geometry::mesh;
#[cfg(all(test, not(debug_assertions)))]
pub(crate) use lod::LodFrame;

use super::{
    View,
    marquee::{self, TreemapMarqueeEvent},
    tooltip::{EntryTooltip, entry_tooltip},
};
use crate::{
    app::navigation::TREEMAP_BLOCKS_KEY,
    browser::Op,
    commands::Panel,
    map::{self, Block},
};
use egui::{Rect, Sense, Ui, Vec2};
use fs_index::{GlobalEntryId as Key, VolumeIndex as Index};
use std::sync::Arc;
use ui_kit::{
    components as c,
    theme::{self, palette},
};
use viewport::{CameraInput, CameraView};

pub fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    c::surface(ui, c::SurfaceKind::Canvas, 0., |ui| canvas(view, ui, out));
}

fn canvas(view: &View, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let (rect, res) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    let disk = model.disk.as_ref().expect("published request");
    let catalog = view.catalog.expect("ready");
    let index = catalog.volumes[&disk.volume].index();
    let base_blocks = visible(ui, &catalog.disk, index, rect.size());
    let animate = highlights::canvas_size_stable(ui, rect);
    let waiting = frame_target(view, ui, index, disk, &base_blocks, rect, out);
    if base_blocks.is_empty() {
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(TREEMAP_BLOCKS_KEY), base_blocks));
        render_empty_canvas(ui, disk, rect, animate, strings);
        return;
    }

    let own_menu_open = res.context_menu_opened();
    let any_popup_open = egui::Popup::is_any_open(ui.ctx());
    let marquee_active = marquee::is_treemap_marquee_active(ui.ctx(), res.id);
    let mini_peek = minimap::peek_state(ui, rect);
    let cam_blocks = lod::latest_for_base(ui, &base_blocks);
    let cam_input = CameraInput {
        index,
        bounds: rect,
        disk,
        blocks: &cam_blocks,
        selected: model.selected.primary.filter(|_| !waiting),
        animate,
        any_popup_open,
        marquee_active,
        minimap: mini_peek,
    };
    let cam_step = viewport::step_camera(ui, &cam_input);
    let cam = cam_step.view;
    let lod_frame = resolve_lod_frame(ui, index, disk, &base_blocks, cam_step, animate);
    let blocks = &lod_frame.flat_blocks;
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(TREEMAP_BLOCKS_KEY), blocks.clone()));
    let overlay_blocking = mini_peek.pointer_over || mini_peek.captured || cam_step.pan_active();
    let hit = (!overlay_blocking)
        .then(|| canvas_pointer_pos(&res))
        .flatten()
        .and_then(|pos| {
            let (cx, cy) = cam.screen_to_canvas_f64(pos);
            map::hit_lod(&lod_frame.blocks, cx, cy).map(|lb| lb.block)
        });
    let suppress_hover = any_popup_open
        || res.secondary_clicked()
        || marquee_active
        || overlay_blocking
        || cam_step.navigating;
    let target = DrawTarget {
        layout_revision: catalog.disk.revision.expect("published projection"),
        base_blocks: &base_blocks,
        lod: &lod_frame,
        layout_size: catalog.disk.request.as_ref().map_or(disk.size, |r| r.size),
        bounds: rect,
        camera: cam,
        framing: cam_step.framing,
        frame_windows: cam_step.frame_windows,
        prev_camera: cam_step.drill_handoff,
        hovered: (!suppress_hover).then_some(hit).flatten(),
        panel_focused: view.focus.active_panel == Some(Panel::Map),
        animate,
    };
    let static_mesh = draw_blocks(ui, index, target, model);
    emit_treemap_marquee(
        view,
        ui,
        res.id,
        cam,
        (blocks, disk.volume),
        overlay_blocking || cam_step.pan_just_ended(),
        out,
    );
    let mini_input = minimap::MinimapInput {
        show: cam_step.show_minimap,
        camera: cam,
        static_mesh: &static_mesh,
        animate,
        any_popup_open,
        strings,
    };
    minimap::show(ui, &mini_input);
    let outcome = PointerOutcome {
        hit,
        own_menu_open,
        any_popup_open,
        marquee_active,
        cam_step,
    };
    finish_canvas_pointer(view, ui, index, disk, &res, outcome, out);
}

fn frame_target(
    view: &View<'_>,
    ui: &Ui,
    index: &Index,
    disk: &crate::disk::Request,
    blocks: &[Block],
    bounds: Rect,
    out: &mut Vec<Op>,
) -> bool {
    let model = view.model;
    let Some((instance, target)) = model.insights.frame_target else {
        return false;
    };
    if instance != disk.instance
        || !target.current(index)
        || model
            .selected
            .primary
            .is_none_or(|k| k.entry != target.id || k.volume != disk.volume)
    {
        out.push(crate::app::search::Action::Framed.op());
        return false;
    }
    let projection = &view.catalog.expect("published map").disk;
    // Never commit a camera flight against the stretched, pre-resize layout.
    if projection.request.as_ref().is_none_or(|r| {
        r.reveal != disk.reveal
            || r.size != disk.size
            || (r.size - bounds.size()).length_sq() > 0.25
    }) {
        return true;
    }
    // Use the published base layout, never transient zoom detail or the siblings'
    // aggregate. Zero-byte files have a tree row but no rectangle of their own.
    let tile = blocks.iter().find(|b| !b.aggregate && b.id == target.id);
    if tile.is_none() && projection.revision != Some(index.revision()) {
        return true;
    }
    if !blocks.is_empty() && bounds.is_positive() {
        let r = tile.map_or_else(
            || Rect::from_min_size(egui::Pos2::ZERO, bounds.size()),
            |b| b.rect,
        );
        let center = egui::pos2(
            r.center().x / bounds.width(),
            r.center().y / bounds.height(),
        );
        let zoom = ((bounds.area() / r.area()).sqrt() * 0.34).clamp(1., 4096.);
        viewport::push_camera_command(ui.ctx(), viewport::CameraCommand::Frame(center, zoom));
    }
    out.push(crate::app::search::Action::Framed.op());
    false
}

fn resolve_lod_frame(
    ui: &Ui,
    index: &Index,
    disk: &crate::disk::Request,
    base_blocks: &Arc<Vec<Block>>,
    step: viewport::CameraStep,
    animate: bool,
) -> lod::LodFrame {
    let root = lod::LodRoot {
        volume: disk.volume,
        instance: disk.instance,
        root: disk.root.id,
    };
    // A focused item already has a base tile. Subdivide near the destination
    // instead of sorting and refining every aggregate that flies past the camera.
    let cam = step.view;
    let detail = if let Some([from, to]) = step.frame_windows
        && from.width() >= 1.
        && !to
            .expand2(to.size() * 0.35)
            .contains_rect(cam.view_rect_norm())
    {
        CameraView::identity(cam.bounds)
    } else {
        cam
    };
    lod::resolve(ui, index, root, disk.metric, base_blocks, detail, animate)
}

#[derive(Clone, Copy)]
struct PointerOutcome {
    hit: Option<Block>,
    own_menu_open: bool,
    any_popup_open: bool,
    marquee_active: bool,
    cam_step: viewport::CameraStep,
}

fn finish_canvas_pointer(
    view: &View,
    ui: &Ui,
    index: &Index,
    disk: &crate::disk::Request,
    res: &egui::Response,
    outcome: PointerOutcome,
    out: &mut Vec<Op>,
) {
    let menu_target_id = res.id.with("context-target");
    let sec_click = res.secondary_clicked()
        && !outcome.cam_step.pan_active()
        && !outcome.cam_step.pan_just_ended();
    let mut menu_key = if outcome.own_menu_open && !sec_click {
        ui.ctx().data(|d| d.get_temp::<Key>(menu_target_id))
    } else {
        None
    };
    if let Some(b) = outcome.hit {
        let key = Key {
            volume: disk.volume,
            entry: b.id,
        };
        if sec_click {
            if !view.model.selected.contains(key) {
                out.push(Op::Select(key, None, egui::Modifiers::NONE, false));
            }
            menu_key = Some(key);
            ui.ctx().data_mut(|d| d.insert_temp(menu_target_id, key));
        } else if !outcome.any_popup_open
            && !outcome.marquee_active
            && !outcome.cam_step.pan_just_ended()
        {
            handle_hit(
                view,
                ui,
                index,
                disk,
                res,
                (b, !outcome.cam_step.navigating),
                out,
            );
        }
    }
    if let Some(key) = menu_key.or_else(|| {
        (outcome.own_menu_open && !sec_click)
            .then_some(view.model.selected.primary)
            .flatten()
    }) {
        view.menu(crate::commands::Panel::Map, res, key, out);
    }
    if !res.context_menu_opened() {
        ui.ctx().data_mut(|d| d.remove::<Key>(menu_target_id));
    }
}

fn render_empty_canvas(
    ui: &mut Ui,
    disk: &crate::disk::Request,
    rect: Rect,
    animate: bool,
    strings: &crate::i18n::Strings,
) {
    let l = theme::look(ui.ctx());
    let bottom_radius = (l.rounding - l.border - 1.).max(0.);
    highlights::forget_highlights(ui);
    if !motion::paint_empty_transition(ui, disk, rect, bottom_radius, animate) {
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            c::empty_state(ui, c::Icon::Grid, strings.map, strings.empty_disk, None);
        });
    }
}

fn canvas_pointer_pos(res: &egui::Response) -> Option<egui::Pos2> {
    if res.secondary_clicked()
        || res.clicked()
        || res.double_clicked()
        || res.middle_clicked()
        || res.drag_started()
    {
        res.interact_pointer_pos().or_else(|| res.hover_pos())
    } else {
        res.hover_pos()
    }
}

fn emit_treemap_marquee(
    view: &View,
    ui: &mut Ui,
    res_id: egui::Id,
    cam: CameraView,
    target: (&[Block], fs_index::VolumeId),
    blocked: bool,
    out: &mut Vec<Op>,
) {
    let (blocks, volume) = target;
    match marquee::update_treemap_marquee(ui, res_id, cam, blocks, view.drag, blocked) {
        Some(TreemapMarqueeEvent::Update {
            entries,
            primary,
            additive,
            begin,
        }) => out.push(Op::SelectEntries {
            volume,
            entries,
            primary,
            additive,
            begin,
        }),
        Some(TreemapMarqueeEvent::End) => out.push(Op::EndMarquee),
        None => {}
    }
}

fn handle_hit(
    view: &View,
    ui: &Ui,
    index: &Index,
    disk: &crate::disk::Request,
    res: &egui::Response,
    target: (Block, bool),
    out: &mut Vec<Op>,
) {
    let (b, allow_tooltip) = target;
    let key = Key {
        volume: disk.volume,
        entry: b.id,
    };
    out.push(Op::Hover(Some(key)));
    if res.clicked() {
        out.push(Op::Select(key, None, ui.input(|i| i.modifiers), true));
    }
    if res.drag_started_by(egui::PointerButton::Primary)
        && view.drag.wants_file_drag(ui.input(|i| i.modifiers))
    {
        out.push(Op::DragFiles(key));
    }
    if res.middle_clicked() {
        if index.is_dir(b.id) {
            out.push(Op::Drill(b.id));
        } else {
            out.push(Op::MiddleClickFile(key));
        }
    }
    if res.double_clicked() {
        if ui.input(|i| i.modifiers.command) {
            out.push(Op::Context(key, crate::commands::Command::Reveal));
        } else if index.is_dir(b.id) {
            out.push(Op::Drill(b.id));
        } else {
            out.push(Op::Context(key, crate::commands::Command::OpenItem));
        }
    }
    if allow_tooltip {
        entry_tooltip(
            res.clone(),
            EntryTooltip {
                index,
                key,
                selected: &view.model.selected,
                strings: view.strings,
                metric: disk.metric,
                aggregate_weight: b.aggregate.then_some(b.weight),
            },
        );
    }
}

#[derive(Clone)]
struct Visible {
    source: Arc<Vec<Block>>,
    reveal: Option<crate::disk::Object>,
    revision: (u64, u64),
    size: Vec2,
    blocks: Arc<Vec<Block>>,
}

fn visible(ui: &Ui, disk: &crate::disk::Projection, index: &Index, size: Vec2) -> Arc<Vec<Block>> {
    let key = ui.id().with("visible-blocks");
    let revision = index.revision();
    let reveal = disk.request.as_ref().and_then(|d| d.reveal);
    if let Some(hit) = ui.ctx().data(|d| d.get_temp::<Visible>(key))
        && Arc::ptr_eq(&hit.source, &disk.blocks)
        && hit.reveal == reveal
        && hit.size == size
    {
        if hit.revision == revision {
            return hit.blocks;
        }
        if hit.blocks.len() == disk.blocks.len() && disk.identities_current(index) {
            let blocks = hit.blocks.clone();
            ui.ctx()
                .data_mut(|d| d.insert_temp(key, Visible { revision, ..hit }));
            return blocks;
        }
    }
    let blocks = disk.visible_blocks(index, size);
    lod::prepare_order(ui, disk);
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            key,
            Visible {
                source: disk.blocks.clone(),
                reveal,
                revision,
                size,
                blocks: blocks.clone(),
            },
        );
    });
    blocks
}

#[derive(Clone, Copy)]
pub(crate) struct DrawTarget<'a> {
    pub(crate) framing: bool,
    pub(crate) frame_windows: Option<[Rect; 2]>,
    pub(crate) base_blocks: &'a Arc<Vec<Block>>,
    pub(crate) lod: &'a lod::LodFrame,
    pub(crate) layout_size: Vec2,
    pub(crate) layout_revision: (u64, u64),
    pub(crate) bounds: Rect,
    pub(crate) camera: CameraView,
    pub(crate) prev_camera: Option<CameraView>,
    pub(crate) hovered: Option<Block>,
    pub(crate) panel_focused: bool,
    pub(crate) animate: bool,
}

fn resolve_static_mesh(
    ui: &Ui,
    index: &Index,
    target: &DrawTarget<'_>,
    color_table: &Arc<theme::TreemapColorTable>,
    extension: Option<u32>,
    ext_blend: geometry::ExtBlend,
    bottom_radius: f32,
) -> Arc<egui::Mesh> {
    if ext_blend.is_animating() {
        Arc::new(geometry::mesh_blended(
            index,
            target.base_blocks,
            palette(ui.ctx()),
            color_table,
            ext_blend,
            target.bounds,
            bottom_radius,
        ))
    } else {
        geometry::cached_static_mesh(
            ui,
            index,
            target.base_blocks,
            color_table,
            extension,
            target.bounds,
            bottom_radius,
        )
    }
}

pub(crate) fn draw_blocks(
    ui: &Ui,
    index: &Index,
    target: DrawTarget<'_>,
    model: &crate::browser::Model,
) -> Arc<egui::Mesh> {
    let color_table = theme::treemap_color_table(ui.ctx());
    let l = theme::look(ui.ctx());
    let bottom_radius = (l.rounding - l.border - 1.).max(0.);
    let extension = model.insights.picked_extension(index);
    let ext_blend =
        geometry::ExtBlend::step(ui, geometry::dictionary(index), extension, target.animate);
    let static_mesh = resolve_static_mesh(
        ui,
        index,
        &target,
        &color_table,
        extension,
        ext_blend,
        bottom_radius,
    );
    let DrawTarget {
        base_blocks,
        lod,
        bounds,
        camera,
        hovered,
        panel_focused,
        animate,
        ..
    } = target;
    let blocks = &lod.flat_blocks;
    let origin = bounds.min.to_vec2();
    let disk = model.disk.as_ref().expect("active disk");
    let scene = motion::step_and_paint_scene(
        ui,
        &motion::SceneInput {
            index,
            disk,
            layout_size: target.layout_size,
            layout_revision: target.layout_revision,
            blocks: base_blocks,
            lod: Some(lod),
            static_mesh: &static_mesh,
            color_table: &color_table,
            ext_blend,
            bounds,
            bottom_radius,
            // The frame flight owns the transform, including the first and last sample.
            // A simultaneous drill/refit paints the same blocks in a second coordinate space.
            animate: animate && !target.framing,
            camera,
            prev_camera: target.prev_camera,
        },
    );
    if scene.root_changed {
        highlights::forget_highlights(ui);
    }

    let mut hl_rects =
        highlights::resolve_highlight_rects(blocks, disk.volume, origin, model, hovered);
    let tracked_hover = highlights::track_treemap_hover(ui, bounds, hl_rects, animate);
    let single_selected = (model.selected.len() <= 1)
        .then_some(hl_rects.selected)
        .flatten();
    let single_samples = highlights::step_single_selection(ui, bounds, single_selected, animate);

    let chrome = highlights::CanvasChrome {
        bounds,
        camera,
        bottom_radius,
        panel_focused,
        animate,
    };
    let trash_alpha =
        highlights::trash_overlay_alpha(ui, index, blocks, chrome, scene.labels.is_none());
    highlights::paint_treemap_trash_washes(ui, index, blocks, camera, bottom_radius, trash_alpha);
    highlights::paint_treemap_selection_washes(
        ui,
        blocks,
        camera,
        bottom_radius,
        model,
        &single_samples,
    );
    highlights::paint_treemap_hover_wash(ui, camera, bottom_radius, tracked_hover);

    labels::paint_leaf_labels(
        ui,
        labels::LabelPass {
            index,
            base_blocks,
            lod,
            cam: camera,
            frame_windows: target.frame_windows,
            animated: scene.labels,
            color_table: &color_table,
            ext_blend,
        },
    );

    highlights::paint_treemap_trash_contours(ui, index, blocks, chrome, trash_alpha);
    highlights::paint_treemap_multi_contours(ui, index, blocks, chrome, model);
    if model.selected.len() > 1 {
        hl_rects.selected = None;
    }
    highlights::paint_treemap_highlights(ui, chrome, hl_rects, &single_samples, tracked_hover);
    static_mesh
}
