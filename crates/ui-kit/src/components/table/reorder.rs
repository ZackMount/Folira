//! Reordering a virtual table only needs the previous visible positions.
//! Offscreen rows are dropped. A departing row keeps labels, never widgets.
use super::{cell_role, departing_row, table_cell};
use crate::{
    motion::{SoftClock, SoftScalar, Spring, WaveClock, request_repaint_if_visible},
    tokens::{Space, TextRole, look, palette},
};
use egui::{Id, Rect, Ui, pos2, vec2};
use rustc_hash::FxHashMap;
use std::{hash::Hash, ops::Range};

pub fn table_label(ui: &Ui, cell: Rect, title: &str, detail: &str) {
    let p = palette(ui.ctx());
    if detail.is_empty() {
        table_cell(ui, cell, title, p.text, false);
    } else {
        let (first, second) = cell
            .shrink2(vec2(0., Space::XS))
            .split_top_bottom_at_y(cell.center().y + 1.);
        table_cell(ui, first, title, p.text, false);
        cell_role(ui, second, detail, p.subtext, false, TextRole::Caption);
    }
}

struct Cell {
    y: SoftScalar,
    arrival: Option<WaveClock>,
    opacity: f32,
    text: (String, String),
    width: f32,
}

pub struct ReorderRows<K> {
    revision: Option<u64>,
    dimensions: egui::Vec2,
    live: FxHashMap<K, Cell>,
    removed: Vec<(K, Cell, WaveClock)>,
}

impl<K> Default for ReorderRows<K> {
    fn default() -> Self {
        Self {
            revision: None,
            dimensions: egui::Vec2::ZERO,
            live: FxHashMap::default(),
            removed: Vec::new(),
        }
    }
}

pub struct ReorderFrame<K> {
    previous: FxHashMap<K, Cell>,
    dt: Option<f32>,
    changed: bool,
    range: Range<usize>,
}

impl<K: Copy + Eq + Hash> ReorderFrame<K> {
    #[must_use]
    pub fn moving(&self, key: K, index: usize) -> bool {
        self.dt.is_some()
            && (self.changed
                || self.previous.get(&key).is_some_and(|cell| {
                    (cell.y.value - index as f32).abs() > 0.001 || cell.arrival.is_some()
                }))
    }
}

impl<K: Copy + Eq + Hash> ReorderRows<K> {
    pub fn begin(
        &mut self,
        ui: &Ui,
        id: Id,
        revision: u64,
        range: Range<usize>,
        height: f32,
    ) -> ReorderFrame<K> {
        let dimensions = vec2(ui.available_width(), height);
        let stable = std::mem::replace(&mut self.dimensions, dimensions) == dimensions;
        let changed = self
            .revision
            .replace(revision)
            .is_some_and(|last| last != revision);
        let dt = SoftClock::tick(ui.ctx(), id.with("rows-clock"))
            .filter(|_| stable && look(ui.ctx()).motion.lists.selection_glide);
        if dt.is_none() {
            self.live.clear();
            self.removed.clear();
        }
        ReorderFrame {
            previous: std::mem::take(&mut self.live),
            dt,
            changed,
            range,
        }
    }

    pub fn place(
        &mut self,
        ui: &mut Ui,
        frame: &mut ReorderFrame<K>,
        key: K,
        index: usize,
        rect: Rect,
    ) -> Ui {
        let row = index as f32;
        let mut cell = frame.previous.remove(&key).unwrap_or_else(|| Cell {
            y: SoftScalar::at(row),
            arrival: if frame.changed && frame.dt.is_some() {
                WaveClock::start(ui.ctx())
            } else {
                None
            },
            opacity: 1.,
            text: (String::new(), String::new()),
            width: 0.,
        });
        if let Some(dt) = frame.dt
            && !cell
                .y
                .step_with(row, dt, Spring::Layout, 0.001, look(ui.ctx()))
        {
            request_repaint_if_visible(ui.ctx());
        }
        let (opacity, dy) = cell
            .arrival
            .and_then(|clock| clock.row_arrival(ui.ctx(), 0, 6.))
            .unwrap_or((1., 0.));
        cell.opacity = opacity;
        if opacity < 1. {
            request_repaint_if_visible(ui.ctx());
        } else {
            cell.arrival = None;
        }
        let offset = (cell.y.value - row) * rect.height() + dy;
        let at = rect.translate(vec2(0., offset));
        let mut line = ui.new_child(egui::UiBuilder::new().max_rect(at).id_salt(key));
        line.multiply_opacity(opacity);
        if offset.abs() > 1. || opacity < 0.8 {
            crate::layers::freeze(&mut line);
        }
        self.live.insert(key, cell);
        line
    }

    /// # Panics
    /// The row must already have been placed in this frame.
    pub fn remember(&mut self, key: K, title: String, detail: String, width: f32) {
        let cell = self.live.get_mut(&key).expect("placed row");
        cell.text = (title, detail);
        cell.width = width;
    }

    pub fn finish(
        &mut self,
        ui: &mut Ui,
        frame: ReorderFrame<K>,
        top: f32,
        removed: impl Fn(K) -> bool,
    ) {
        if frame.dt.is_none() {
            return;
        }
        if frame.changed
            && let Some(clock) = WaveClock::start(ui.ctx())
        {
            for (key, cell) in frame.previous {
                if removed(key) {
                    self.removed.push((key, cell, clock));
                }
            }
        }
        let cap = frame.range.len();
        if self.removed.len() > cap {
            self.removed.drain(..self.removed.len() - cap);
        }
        let height = self.dimensions.y;
        self.removed.retain(|(key, cell, clock)| {
            if self.live.contains_key(key) {
                return false;
            }
            let Some(mut exit) = clock.row_departure(ui.ctx(), 0) else {
                return false;
            };
            exit.opacity *= cell.opacity;
            let y = top + (cell.y.value - frame.range.start as f32) * height;
            let x = ui.max_rect().left() + Space::XS;
            let slot = Rect::from_min_size(pos2(x, y), vec2(cell.width, height * exit.remaining));
            departing_row(ui, slot, height, exit, |ui, bounds| {
                table_label(ui, bounds, &cell.text.0, &cell.text.1);
            });
            true
        });
        if !self.removed.is_empty() {
            request_repaint_if_visible(ui.ctx());
        }
    }

    #[must_use]
    pub fn position(&self, key: K) -> Option<(f32, f32)> {
        self.live.get(&key).map(|cell| (cell.y.value, cell.opacity))
    }
    #[must_use]
    pub fn outgoing(&self) -> usize {
        self.removed.len()
    }
}
