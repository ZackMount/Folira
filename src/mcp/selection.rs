use super::{
    index::{Index, entry},
    schema::Args,
    stats,
};
use crate::{browser::Selection, engine::Catalog};
use anyhow::{Context, Result, ensure};
use fs_index::{GlobalEntryId as Key, VolumeId};
use fs_query::executor::Generation;
use serde_json::Value;

const STALE: &str = "The selection or index changed. Request a new selection page.";

pub(crate) struct Selected {
    selection: Selection,
    primary: Option<Key>,
    volumes: Vec<(VolumeId, (u64, u64), u64)>,
}

impl Selected {
    pub fn capture(selection: &Selection, c: &Catalog) -> Result<Self> {
        let (volumes, frozen) = selection.freeze(c).context(STALE)?;
        let volumes = volumes
            .into_iter()
            .map(|id| {
                let v = c.volumes[&id].index();
                (id, v.revision(), v.trash_epoch())
            })
            .collect();
        Ok(Self {
            selection: frozen,
            primary: selection.primary_current(c),
            volumes,
        })
    }

    pub(super) fn page(
        &self,
        index: &Index<'_>,
        args: &Args,
        cancel: &Generation,
    ) -> Result<Value> {
        ensure!(
            index.access.folder.is_none(),
            "Selection requires access to all enabled locations."
        );
        let mut stamp = blake3::Hasher::new();
        stamp.update(&index.epoch.to_le_bytes());
        stamp.update(&self.selection.revision().to_le_bytes());
        for &(id, revision, trash) in &self.volumes {
            let v = index.loaded(id)?.index();
            ensure!(v.revision() == revision && v.trash_epoch() == trash, STALE);
            stamp.update(&id.0.to_le_bytes());
            stamp.update(&revision.0.to_le_bytes());
            stamp.update(&revision.1.to_le_bytes());
            stamp.update(&trash.to_le_bytes());
        }
        let stamp = stamp.finalize().to_hex();
        ensure!(
            args.text("snapshot").is_none_or(|s| s == stamp.as_str()),
            STALE
        );
        let describe = |key: Key| entry(index.catalog.volumes[&key.volume].index(), key.entry);
        let (mut page, range) = stats::page(args, self.selection.len());
        let mut items = Vec::with_capacity(range.len());
        if let Some(keys) = self.selection.explicit_keys() {
            items.extend(range.map(|i| describe(keys[i])));
        } else if !range.is_empty() {
            // Keep bulk selections as bitsets, including a full-volume Select All.
            let mut selected = 0;
            'roots: for &(volume, ..) in &self.volumes {
                let v = index.catalog.volumes[&volume].index();
                for id in v.ids() {
                    if id.0.is_multiple_of(4096) {
                        cancel.check(0)?;
                    }
                    let key = Key { volume, entry: id };
                    if self.selection.contains(key) {
                        if selected >= range.start {
                            items.push(describe(key));
                        }
                        selected += 1;
                        if selected == range.end {
                            break 'roots;
                        }
                    }
                }
            }
            ensure!(items.len() == range.len(), STALE);
        }
        page["items"] = Value::Array(items);
        page["snapshot"] = stamp.as_str().into();
        page["primary"] = self.primary.map_or(Value::Null, describe);
        page["incomplete"] = index.incomplete.into();
        Ok(page)
    }
}
