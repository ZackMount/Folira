use crate::{browser::fraction, disk::Projection};
use egui::{Context, Id};
use fs_index::{Totals, VolumeIndex};
use std::{
    ops::Range,
    sync::{Arc, Weak},
};

#[derive(Clone, Copy)]
pub(super) struct Values {
    pub totals: Totals,
    pub modified: i64,
    pub ratio: f32,
}

#[derive(Clone)]
struct Page {
    source: Weak<Projection>,
    range: Range<usize>,
    values: Arc<Vec<Option<Values>>>,
}

// Sample changing sizes and dates with the published row order. Keep just one
// viewport of numbers, even for a fully expanded tree with millions of entries.
pub(super) fn visible(
    ctx: &Context,
    scroll: Id,
    projection: &Arc<Projection>,
    index: &VolumeIndex,
    range: &Range<usize>,
) -> Arc<Vec<Option<Values>>> {
    let key = scroll.with("tree-values");
    let source = Arc::downgrade(projection);
    if let Some(page) = ctx.data(|d| d.get_temp::<Page>(key))
        && page.source.ptr_eq(&source)
        && page.range == *range
    {
        return page.values;
    }
    let disk = projection.request.as_ref().expect("published request");
    let values = Arc::new(
        projection.tree[range.clone()]
            .iter()
            .map(|&(object, _)| {
                if !object.current(index) {
                    return None;
                }
                let id = object.id;
                let parent = if object == disk.root {
                    id
                } else {
                    index.parent(id)
                };
                Some(Values {
                    totals: index.totals(id),
                    modified: index.modified(id),
                    ratio: fraction(
                        disk.metric.bytes(index, id),
                        disk.metric.bytes(index, parent),
                    ),
                })
            })
            .collect(),
    );
    ctx.data_mut(|d| {
        d.insert_temp(
            key,
            Page {
                source,
                range: range.clone(),
                values: Arc::clone(&values),
            },
        );
    });
    values
}
