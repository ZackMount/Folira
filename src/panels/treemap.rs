mod geometry;
mod highlights;
mod labels;
mod motion;
#[cfg(test)]
mod tests;
mod union;

#[cfg(test)]
pub(crate) use geometry::mesh;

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
    let blocks = visible(ui, &catalog.disk, index, rect.size());
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(TREEMAP_BLOCKS_KEY), blocks.clone()));
    if blocks.is_empty() {
        let l = theme::look(ui.ctx());
        let bottom_radius = (l.rounding - l.border - 1.).max(0.);
        let animate = highlights::canvas_size_stable(ui, rect);
        highlights::forget_highlights(ui);
        if !motion::paint_empty_transition(ui, disk, rect, bottom_radius, animate) {
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                c::empty_state(ui, c::Icon::Grid, strings.map, strings.empty_disk, None);
            });
        }
        return;
    }
    let origin = rect.min.to_vec2();
    let menu_target_id = res.id.with("context-target");
    let own_menu_open = res.context_menu_opened();
    let any_popup_open = egui::Popup::is_any_open(ui.ctx());
    let marquee_active = marquee::is_treemap_marquee_active(ui.ctx(), res.id);
    let pointer_pos = if res.secondary_clicked()
        || res.clicked()
        || res.double_clicked()
        || res.middle_clicked()
        || res.drag_started()
    {
        res.interact_pointer_pos().or_else(|| res.hover_pos())
    } else {
        res.hover_pos()
    };
    let hit = pointer_pos.and_then(|pos| map::hit(&blocks, pos - origin));
    // Freeze live hover focus and tooltips while a popup/context menu or marquee is active so
    // moving the cursor never hijacks the target or pops up a competing tooltip card.
    let hovered = if any_popup_open || res.secondary_clicked() || marquee_active {
        None
    } else {
        hit
    };
    draw_blocks(
        ui,
        index,
        DrawTarget {
            blocks: &blocks,
            layout_size: catalog.disk.request.as_ref().map_or(disk.size, |r| r.size),
            bounds: rect,
            hovered,
            panel_focused: view.focus.active_panel == Some(Panel::Map),
        },
        model,
    );
    match marquee::update_treemap_marquee(ui, res.id, rect, &blocks, index, view.drag) {
        Some(TreemapMarqueeEvent::Update {
            entries,
            primary,
            additive,
            begin,
        }) => out.push(Op::SelectEntries {
            volume: disk.volume,
            entries,
            primary,
            additive,
            begin,
        }),
        Some(TreemapMarqueeEvent::End) => out.push(Op::EndMarquee),
        None => {}
    }

    let mut menu_key = if own_menu_open && !res.secondary_clicked() {
        ui.ctx().data(|d| d.get_temp::<Key>(menu_target_id))
    } else {
        None
    };
    if let Some(b) = hit {
        let key = Key {
            volume: disk.volume,
            entry: b.id,
        };
        if res.secondary_clicked() {
            if !model.selected.contains(key) {
                out.push(Op::Select(key, None, egui::Modifiers::NONE, false));
            }
            menu_key = Some(key);
            ui.ctx().data_mut(|d| d.insert_temp(menu_target_id, key));
        } else if !any_popup_open && !marquee_active {
            handle_hit(view, ui, index, disk, &res, b, out);
        }
    }
    if let Some(key) = menu_key.or_else(|| {
        (own_menu_open && !res.secondary_clicked())
            .then_some(model.selected.primary)
            .flatten()
    }) {
        view.menu(crate::commands::Panel::Map, &res, key, out);
    }
    if !res.context_menu_opened() {
        ui.ctx().data_mut(|d| d.remove::<Key>(menu_target_id));
    }
}

fn handle_hit(
    view: &View,
    ui: &Ui,
    index: &Index,
    disk: &crate::disk::Request,
    res: &egui::Response,
    b: Block,
    out: &mut Vec<Op>,
) {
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

#[derive(Clone)]
struct Visible {
    source: Arc<Vec<Block>>,
    revision: (u64, u64),
    size: Vec2,
    blocks: Arc<Vec<Block>>,
}

fn visible(ui: &Ui, disk: &crate::disk::Projection, index: &Index, size: Vec2) -> Arc<Vec<Block>> {
    let key = ui.id().with("visible-blocks");
    let revision = index.revision();
    if let Some(hit) = ui.ctx().data(|d| d.get_temp::<Visible>(key))
        && Arc::ptr_eq(&hit.source, &disk.blocks)
        && hit.revision == revision
        && hit.size == size
    {
        return hit.blocks;
    }
    let blocks = disk.visible_blocks(index, size);
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            key,
            Visible {
                source: disk.blocks.clone(),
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
    pub(crate) blocks: &'a Arc<Vec<Block>>,
    pub(crate) layout_size: Vec2,
    pub(crate) bounds: Rect,
    pub(crate) hovered: Option<Block>,
    pub(crate) panel_focused: bool,
}

pub(crate) fn draw_blocks(
    ui: &Ui,
    index: &Index,
    target: DrawTarget<'_>,
    model: &crate::browser::Model,
) {
    let DrawTarget {
        blocks,
        layout_size,
        bounds,
        hovered,
        panel_focused,
    } = target;
    let color_table = theme::treemap_color_table(ui.ctx());
    let l = theme::look(ui.ctx());
    let bottom_radius = (l.rounding - l.border - 1.).max(0.);
    let origin = bounds.min.to_vec2();
    let disk = model.disk.as_ref().expect("active disk");
    let animate = highlights::canvas_size_stable(ui, bounds);
    let ext_blend = geometry::ExtBlend::step(ui, model.extension, animate);
    let static_mesh = if ext_blend.is_animating() {
        Arc::new(geometry::mesh_blended(
            index,
            blocks,
            palette(ui.ctx()),
            &color_table,
            ext_blend,
            bounds,
            bottom_radius,
        ))
    } else {
        geometry::cached_static_mesh(
            ui,
            index,
            blocks,
            &color_table,
            model.extension,
            bounds,
            bottom_radius,
        )
    };
    let scene = motion::step_and_paint_scene(
        ui,
        &motion::SceneInput {
            index,
            disk,
            layout_size,
            blocks,
            static_mesh: &static_mesh,
            color_table: &color_table,
            ext_blend,
            bounds,
            bottom_radius,
            animate,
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
        bottom_radius,
        panel_focused,
        animate,
    };
    let trash_alpha =
        highlights::trash_overlay_alpha(ui, index, blocks, chrome, scene.labels.is_none());
    highlights::paint_treemap_trash_washes(ui, index, blocks, bounds, bottom_radius, trash_alpha);
    highlights::paint_treemap_selection_washes(
        ui,
        index,
        blocks,
        bounds,
        bottom_radius,
        model,
        &single_samples,
    );
    highlights::paint_treemap_hover_wash(ui, bounds, bottom_radius, tracked_hover);

    labels::paint_leaf_labels(
        ui,
        index,
        blocks,
        bounds,
        scene.labels,
        &color_table,
        ext_blend,
    );

    highlights::paint_treemap_trash_contours(ui, index, blocks, chrome, trash_alpha);
    highlights::paint_treemap_multi_contours(ui, index, blocks, chrome, model);
    if model.selected.len() > 1 {
        hl_rects.selected = None;
    }
    highlights::paint_treemap_highlights(ui, chrome, hl_rects, &single_samples, tracked_hover);
}
