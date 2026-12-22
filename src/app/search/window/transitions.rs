use super::{Confirm, Library, Page, Window};
use crate::unified::FilterId;
use egui::Id;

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
    pub(super) fn find(self, lib: &Library) -> Option<usize> {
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
