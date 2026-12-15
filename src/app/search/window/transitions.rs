use super::{Confirm, Library, Page, Window, list::Row};
use crate::unified::FilterId;
use egui::{Id, Rect, Ui, vec2};
use std::{collections::HashMap, ops::Range};
use ui_kit::{
    motion::{SoftClock, SoftScalar, Spring, request_repaint_if_visible},
    theme,
};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) enum RowKey {
    Filter(FilterId),
    Bookmark(u64),
    History(Id),
}

impl RowKey {
    pub(super) fn at(lib: &Library, page: Page, i: usize) -> Self {
        match page {
            Page::Filters => Self::Filter(lib.filters()[i].id),
            Page::Bookmarks => Self::Bookmark(lib.bookmarks()[i].id),
            Page::History => Self::History(Id::new(&lib.history()[i])),
            Page::Export => unreachable!(),
        }
    }
    fn find(self, lib: &Library) -> Option<usize> {
        match self {
            Self::Filter(id) => lib.filters().iter().position(|f| f.id == id),
            Self::Bookmark(id) => lib.bookmarks().iter().position(|b| b.id == id),
            Self::History(id) => lib.history().iter().position(|s| Id::new(s) == id),
        }
    }
}

impl Window {
    pub(super) fn selection(&self, lib: &Library) -> Option<(RowKey, u64)> {
        (self.cursor < self.rows_count(lib))
            .then(|| (RowKey::at(lib, self.page, self.cursor), lib.revision()))
    }

    pub(super) fn reconcile(&mut self, lib: &Library) -> bool {
        if let Some((key, revision)) = self.selected
            && revision != lib.revision()
        {
            if let Some(i) = key.find(lib) {
                self.cursor = i;
            }
            // A confirmation must never follow an index into a different snapshot.
            if self.confirm.take().is_some() {
                self.focus = self.primary(lib);
                self.reveal_cursor = true;
                return true;
            }
        }
        false
    }

    pub(super) fn restore_selection(&mut self, lib: &Library) {
        if let Some((key, _)) = self.selected
            && let Some(i) = key.find(lib)
        {
            self.cursor = i;
        }
        self.focus = self.primary(lib);
        self.reveal_cursor = true;
        self.confirm = None;
    }
    pub(super) fn committed(&mut self, lib: &Library, created: bool) {
        let count = self.rows_count(lib);
        if created {
            self.cursor = count.saturating_sub(1);
        } else if matches!(self.confirm, Some(Confirm::Toolbar)) {
            self.cursor = 0;
        }
        self.cursor = self.cursor.min(count.saturating_sub(1));
        self.selected = self.selection(lib);
        self.reveal_cursor = true;
        self.focus = self.primary(lib);
        self.draft = None;
        self.confirm = None;
        self.error = None;
    }
}

// Only the visible rows participate. Offscreen rows never keep widgets or
// texture references alive, and a removed row has no input handlers.
struct Cell {
    y: SoftScalar,
    opacity: SoftScalar,
    text: (String, String),
    text_width: f32,
}

#[derive(Default)]
pub(super) struct Transitions {
    revision: Option<u64>,
    dimensions: Option<egui::Vec2>,
    live: HashMap<RowKey, Cell>,
    removed: Vec<Cell>,
}

pub(super) struct Layout {
    live: HashMap<RowKey, Cell>,
    dt: Option<f32>,
    changed: bool,
    range: Range<usize>,
}

impl Layout {
    pub(super) fn moving(&self, key: RowKey, i: usize) -> bool {
        self.dt.is_some()
            && (self.changed
                || self.live.get(&key).is_some_and(|cell| {
                    (cell.y.value - i as f32).abs() > 0.001 || cell.opacity.value < 0.999
                }))
    }
}

impl Transitions {
    pub(super) fn begin(
        &mut self,
        ui: &Ui,
        id: Id,
        lib: &Library,
        range: Range<usize>,
        height: f32,
    ) -> Layout {
        let dimensions = vec2(ui.available_width(), height);
        let stable = self.dimensions.replace(dimensions) == Some(dimensions);
        let changed = self
            .revision
            .replace(lib.revision())
            .is_some_and(|old| old != lib.revision());
        let dt = SoftClock::tick(ui.ctx(), id.with("rows-clock"))
            .filter(|_| stable && theme::look(ui.ctx()).motion.lists.selection_glide);
        if dt.is_none() {
            self.live.clear();
            self.removed.clear();
        }
        let live = std::mem::take(&mut self.live);
        Layout {
            live,
            dt,
            changed,
            range,
        }
    }

    pub(super) fn finish(
        &mut self,
        ui: &mut Ui,
        frame: Layout,
        lib: &Library,
        top: f32,
        height: f32,
    ) {
        let Some(dt) = frame.dt else {
            return;
        };
        let look = theme::look(ui.ctx());
        if frame.changed {
            for (key, cell) in frame.live {
                if key.find(lib).is_none() {
                    self.removed.push(cell);
                }
            }
        }
        let capacity = frame.range.len();
        if self.removed.len() > capacity {
            self.removed.drain(..self.removed.len() - capacity);
        }
        self.removed.retain_mut(|cell| {
            if cell.opacity.step_with(0., dt, Spring::Snappy, 0.001, look) {
                return false;
            }
            let remaining = cell.opacity.value.clamp(0., 1.);
            let y = top + (cell.y.value - frame.range.start as f32) * height;
            let x = ui.max_rect().left() + theme::Space::XS;
            let bounds = Rect::from_min_size(egui::pos2(x, y), vec2(cell.text_width, height));
            let mut ghost = ui.new_child(egui::UiBuilder::new().max_rect(bounds));
            let mut clip = bounds;
            clip.max.y = y + height * remaining;
            ghost.set_clip_rect(clip.intersect(ui.clip_rect()));
            ghost.multiply_opacity(remaining);
            super::list::paint_text(
                &ghost,
                bounds.translate(vec2(0., -(height * 0.5) * (1. - remaining))),
                &cell.text.0,
                &cell.text.1,
            );
            request_repaint_if_visible(ui.ctx());
            true
        });
    }

    pub(super) fn place(
        &mut self,
        ui: &Ui,
        frame: &mut Layout,
        key: RowKey,
        i: usize,
        rect: Rect,
    ) -> (Rect, f32) {
        let row = i as f32;
        let look = theme::look(ui.ctx());
        let entering = frame.changed && frame.dt.is_some();
        let mut cell = frame.live.remove(&key).unwrap_or_else(|| Cell {
            y: SoftScalar::at(if entering { row + 0.2 } else { row }),
            opacity: SoftScalar::at(if entering { 0. } else { 1. }),
            text: (String::new(), String::new()),
            text_width: 0.,
        });
        if let Some(dt) = frame.dt {
            let arrived = cell.y.step_with(row, dt, Spring::Layout, 0.001, look);
            let opaque = cell.opacity.step_with(1., dt, Spring::Smooth, 0.001, look);
            if !arrived || !opaque {
                request_repaint_if_visible(ui.ctx());
            }
        }
        let result = (
            rect.translate(vec2(0., (cell.y.value - row) * rect.height())),
            cell.opacity.value.clamp(0., 1.),
        );
        self.live.insert(key, cell);
        result
    }

    pub(super) fn remember(&mut self, key: RowKey, row: Row<'_>, width: f32) {
        let cell = self.live.get_mut(&key).expect("placed row");
        cell.text = (row.title, row.detail);
        cell.text_width = width;
    }
}

#[cfg(test)]
impl Transitions {
    pub(super) fn position(&self, key: RowKey) -> Option<(f32, f32)> {
        self.live
            .get(&key)
            .map(|cell| (cell.y.value, cell.opacity.value))
    }
    pub(super) fn outgoing(&self) -> usize {
        self.removed.len()
    }
}
