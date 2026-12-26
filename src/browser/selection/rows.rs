use super::{Catalog, Key, Selection, Stamp, VolumeId};

impl Selection {
    fn stamp(c: &Catalog, key: Key) -> Option<Stamp> {
        c.live(key)
            .then(|| Stamp::new(c.volumes[&key.volume].index(), key.entry))
    }

    pub(super) fn set_search_anchor(&mut self, c: &Catalog, row: Option<usize>, key: Key) {
        self.anchor = row.map(|i| (i, key));
        self.anchor_stamp = row.and_then(|_| Self::stamp(c, key));
    }

    pub(super) fn set_tree_anchor(&mut self, c: &Catalog, row: Option<usize>, key: Key) {
        self.tree_anchor = row.map(|i| (i, key));
        self.tree_anchor_stamp = row.and_then(|_| Self::stamp(c, key));
    }

    fn search_position(c: &Catalog, key: Key, hint: usize) -> Option<usize> {
        if hint < c.rows.len() && c.at(hint) == key {
            return Some(hint);
        }
        c.rows.position(key)
    }

    fn tree_position(c: &Catalog, key: Key, hint: Option<usize>, stamp: Stamp) -> Option<usize> {
        if let Some(row) = hint
            && c.disk.tree.get(row).is_some_and(|r| r.0 == stamp.object)
        {
            return Some(row);
        }
        if c.disk
            .request
            .as_ref()
            .is_some_and(|r| r.volume != key.volume)
        {
            return None;
        }
        c.disk.tree.iter().position(|r| r.0 == stamp.object)
    }

    pub(super) fn search_anchor_row(&mut self, c: &Catalog) -> Option<usize> {
        let (hint, key) = self.anchor?;
        if !self.anchor_stamp?.current(c.index(key.volume)?) {
            return None;
        }
        let row = Self::search_position(c, key, hint)?;
        self.anchor = Some((row, key));
        Some(row)
    }

    pub(super) fn tree_anchor_row(&mut self, c: &Catalog, volume: VolumeId) -> Option<usize> {
        let (hint, key) = self.tree_anchor?;
        let stamp = self.tree_anchor_stamp?;
        if key.volume != volume || !stamp.current(c.index(volume)?) {
            return None;
        }
        let row = Self::tree_position(c, key, Some(hint), stamp)?;
        self.tree_anchor = Some((row, key));
        Some(row)
    }

    pub fn current_search_row(&self, c: &Catalog) -> Option<usize> {
        let hint = self.search_cursor?;
        Self::search_position(c, self.primary_current(c)?, hint)
    }

    pub fn current_tree_row(&self, c: &Catalog, volume: VolumeId) -> Option<usize> {
        let key = self.primary_current(c).filter(|k| k.volume == volume)?;
        Self::tree_position(c, key, self.tree_cursor, self.primary_stamp?)
    }

    /// A removed cursor marks a gap between rows, never an implicit selection.
    pub fn vacated_row(&self, c: &Catalog, tree: bool) -> Option<usize> {
        if self.primary.is_some() {
            return None;
        }
        let ((_, key), stamp, row) = if tree {
            (
                self.tree_anchor?,
                self.tree_anchor_stamp?,
                self.tree_cursor?,
            )
        } else {
            (self.anchor?, self.anchor_stamp?, self.search_cursor?)
        };
        (!stamp.current(c.index(key.volume)?)).then_some(row)
    }
}
