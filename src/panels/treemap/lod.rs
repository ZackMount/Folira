use super::viewport::{CameraView, HARD_ZOOM_LIMIT};
use crate::{
    disk::{Metric, Ordering},
    map::{self, Block, LodBlock, LodGroupKey, Rect64},
};
use egui::{Rect, Ui};
use fs_index::{EntryId, VolumeId, VolumeIndex as Index};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};
use ui_kit::{
    motion::{SoftClock, SoftScalar, Spring, request_repaint_if_visible},
    theme,
};

const MAX_DEPARTING_LOD: usize = 2048;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct LodRoot {
    pub volume: VolumeId,
    pub instance: u64,
    pub root: EntryId,
}

#[derive(Clone)]
struct LodCache {
    base: Arc<Vec<Block>>,
    revision: (u64, u64),
    metric: Metric,
    tier: i32,
    covered_canvas: Rect64,
    blocks: Arc<Vec<LodBlock>>,
    flat_blocks: Arc<Vec<Block>>,
}

#[derive(Clone)]
struct GroupAnim {
    alpha: SoftScalar,
    target: f32,
    departing: Vec<LodBlock>,
}

#[derive(Clone, Default)]
struct LodTransitionState {
    root: Option<LodRoot>,
    prev_live: HashSet<LodGroupKey>,
    last_blocks: Arc<Vec<LodBlock>>,
    groups: HashMap<LodGroupKey, GroupAnim>,
}

/// Active LOD block set together with smooth enter/exit crossfade state for the current frame.
pub(crate) struct LodFrame {
    pub blocks: Arc<Vec<LodBlock>>,
    pub flat_blocks: Arc<Vec<Block>>,
    pub group_alphas: HashMap<LodGroupKey, f32>,
    pub departing: Vec<(LodBlock, f32)>,
}

impl LodFrame {
    #[must_use]
    pub(super) fn alpha_for(&self, group: Option<LodGroupKey>) -> f32 {
        group
            .and_then(|g| self.group_alphas.get(&g).copied())
            .unwrap_or(1.0)
    }
}

fn cache_key(ui: &Ui) -> egui::Id {
    ui.id().with("treemap-lod-blocks")
}

fn order_key(ui: &Ui) -> egui::Id {
    ui.id().with("treemap-lod-ordering")
}

fn ordering(ui: &Ui) -> Arc<Mutex<Ordering>> {
    ui.ctx().data_mut(|d| {
        d.get_temp_mut_or_insert_with(order_key(ui), || Arc::new(Mutex::new(Ordering::default())))
            .clone()
    })
}

pub(super) fn prepare_order(ui: &Ui, projection: &crate::disk::Projection) {
    // Reuse the worker's sorted root instead of sorting its children again
    // on the UI thread at every progressively finer zoom tier.
    projection.prepare_detail_order(&mut ordering(ui).lock().expect("treemap lod ordering lock"));
}

fn anim_key(ui: &Ui) -> egui::Id {
    ui.id().with("treemap-lod-transitions")
}

/// Latest zoom-refined `LodBlock` list matching `base` from the previous frame (or wrapped `base`
/// when unzoomed), used by camera commands and single-file zoom-cap resolution.
pub(super) fn latest_for_base(ui: &Ui, base: &Arc<Vec<Block>>) -> Arc<Vec<LodBlock>> {
    ui.ctx()
        .data(|d| d.get_temp::<LodCache>(cache_key(ui)))
        .filter(|hit| Arc::ptr_eq(&hit.base, base))
        .map_or_else(
            || Arc::new(base.iter().copied().map(LodBlock::from_base).collect()),
            |hit| hit.blocks,
        )
}

fn resolve_cached(
    ui: &Ui,
    index: &Index,
    metric: Metric,
    base: &Arc<Vec<Block>>,
    cam: CameraView,
) -> (Arc<Vec<LodBlock>>, Arc<Vec<Block>>) {
    let zoom = cam.zoom_f64();
    if zoom <= 1.02 || base.is_empty() || !cam.bounds.is_positive() {
        if let Some(hit) = ui.ctx().data(|d| d.get_temp::<LodCache>(cache_key(ui)))
            && Arc::ptr_eq(&hit.base, base)
            && hit.tier == i32::MIN
        {
            return (hit.blocks, hit.flat_blocks);
        }
        let wrapped = Arc::new(base.iter().copied().map(LodBlock::from_base).collect());
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                cache_key(ui),
                LodCache {
                    base: base.clone(),
                    revision: index.revision(),
                    metric,
                    tier: i32::MIN,
                    covered_canvas: Rect64::from_rect(Rect::NOTHING),
                    blocks: Arc::clone(&wrapped),
                    flat_blocks: base.clone(),
                },
            );
        });
        return (wrapped, base.clone());
    }
    let revision = index.revision();
    let tier = (zoom.log2() * 2.0).floor() as i32;
    let vis = cam.visible_canvas_rect64();
    if !vis.is_positive() {
        return (
            Arc::new(base.iter().copied().map(LodBlock::from_base).collect()),
            base.clone(),
        );
    }
    if let Some(hit) = ui.ctx().data(|d| d.get_temp::<LodCache>(cache_key(ui)))
        && Arc::ptr_eq(&hit.base, base)
        && hit.revision == revision
        && hit.metric == metric
        && hit.tier == tier
        && hit.covered_canvas.contains_rect(vis)
    {
        return (hit.blocks, hit.flat_blocks);
    }

    let canvas = Rect64::from_rect(Rect::from_min_size(egui::Pos2::ZERO, cam.bounds.size()));
    let covered = vis.expand_frac(0.35).intersect(canvas);
    let tier_zoom = (f64::from(tier + 1) * 0.5)
        .exp2()
        .clamp(zoom, HARD_ZOOM_LIMIT);

    let ordering = ordering(ui);
    let refined = {
        let mut guard = ordering.lock().expect("treemap lod ordering lock");
        Arc::new(map::refine_for_viewport(
            index, base, metric, covered, tier_zoom, &mut guard,
        ))
    };
    let flat: Arc<Vec<Block>> = Arc::new(refined.iter().map(|lb| lb.block).collect());

    ui.ctx().data_mut(|d| {
        d.insert_temp(
            cache_key(ui),
            LodCache {
                base: base.clone(),
                revision,
                metric,
                tier,
                covered_canvas: covered,
                blocks: refined.clone(),
                flat_blocks: flat.clone(),
            },
        );
    });
    (refined, flat)
}

/// Resolve the active LOD block list and advance smooth enter/exit crossfade transitions across
/// LOD tier boundaries and viewport pans.
pub(super) fn resolve(
    ui: &Ui,
    index: &Index,
    root: LodRoot,
    metric: Metric,
    base: &Arc<Vec<Block>>,
    cam: CameraView,
    animate: bool,
) -> LodFrame {
    let ctx = ui.ctx();
    let look = theme::look(ctx);
    let allow_anim = animate && look.motion.treemap.enabled && !look.reduce_motion;
    let dt = SoftClock::tick(ctx, ui.id().with("treemap-lod-clock")).unwrap_or(0.0);

    let (blocks, flat_blocks) = resolve_cached(ui, index, metric, base, cam);
    let mut state = ctx.data_mut(|d| {
        std::mem::take(d.get_temp_mut_or_default::<LodTransitionState>(anim_key(ui)))
    });

    // The immutable block set only changes across a layout or LOD boundary.
    // Keep advancing the springs even when no groups entered or departed.
    if state.root != Some(root) || !allow_anim {
        state.root = Some(root);
        if !Arc::ptr_eq(&state.last_blocks, &blocks) {
            state.prev_live = blocks.iter().filter_map(|b| b.own_group).collect();
        }
        state.groups.clear();
    } else if !Arc::ptr_eq(&state.last_blocks, &blocks) {
        let live_groups: HashSet<LodGroupKey> = blocks.iter().filter_map(|b| b.own_group).collect();

        // Entering or reversing groups.
        for &g in &live_groups {
            if let Some(anim) = state.groups.get_mut(&g) {
                anim.target = 1.0;
                anim.departing.clear();
            } else if !state.prev_live.contains(&g) {
                state.groups.insert(
                    g,
                    GroupAnim {
                        alpha: SoftScalar::at(0.0),
                        target: 1.0,
                        departing: Vec::new(),
                    },
                );
            }
        }

        // Keep folded leaves visible while they dissolve into their parent.
        capture_departing_groups(&mut state, &live_groups, cam.visible_canvas_rect64());

        state.prev_live = live_groups;
    }

    let (group_alphas, departing, animating) = step_group_springs(&mut state, dt, look);

    if animating {
        request_repaint_if_visible(ctx);
    }
    state.last_blocks = blocks.clone();
    ctx.data_mut(|d| d.insert_temp(anim_key(ui), state));

    LodFrame {
        blocks,
        flat_blocks,
        group_alphas,
        departing,
    }
}

fn capture_departing_groups(
    state: &mut LodTransitionState,
    live_groups: &HashSet<LodGroupKey>,
    vis: Rect64,
) {
    let folded: Vec<LodGroupKey> = state
        .prev_live
        .iter()
        .copied()
        .filter(|g| !live_groups.contains(g))
        .collect();
    if folded.is_empty() {
        return;
    }
    let mut by_group: HashMap<LodGroupKey, Vec<LodBlock>> = HashMap::new();
    for &lb in state.last_blocks.iter() {
        if !lb.block.expanded
            && let Some(g) = lb.lod_group
            && !live_groups.contains(&g)
            && state.prev_live.contains(&g)
            && lb.rect64.intersects(vis)
        {
            by_group.entry(g).or_default().push(lb);
        }
    }
    for g in folded {
        let captured = by_group.remove(&g).unwrap_or_default();
        if captured.is_empty() {
            state.groups.remove(&g);
            continue;
        }
        state
            .groups
            .entry(g)
            .and_modify(|anim| {
                anim.target = 0.0;
                anim.departing.clone_from(&captured);
            })
            .or_insert_with(|| GroupAnim {
                alpha: SoftScalar::at(1.0),
                target: 0.0,
                departing: captured,
            });
    }
}

fn step_group_springs(
    state: &mut LodTransitionState,
    dt: f32,
    look: theme::Look,
) -> (HashMap<LodGroupKey, f32>, Vec<(LodBlock, f32)>, bool) {
    let mut group_alphas = HashMap::new();
    let mut departing = Vec::new();
    let mut animating = false;
    state.groups.retain(|&g, anim| {
        let spring = if anim.target > 0.5 {
            Spring::Smooth
        } else {
            Spring::Snappy
        };
        let settled = anim.alpha.step_with(anim.target, dt, spring, 0.008, look);
        let alpha = anim.alpha.value.clamp(0.0, 1.0);
        if anim.target > 0.5 {
            if settled || alpha >= 0.992 {
                return false;
            }
            group_alphas.insert(g, alpha);
            animating = true;
            true
        } else {
            if settled || alpha <= 0.008 || anim.departing.is_empty() {
                return false;
            }
            for &lb in &anim.departing {
                if departing.len() < MAX_DEPARTING_LOD {
                    departing.push((lb, alpha));
                }
            }
            animating = true;
            true
        }
    });
    (group_alphas, departing, animating)
}
