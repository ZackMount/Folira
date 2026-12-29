use super::{
    Distribution, View,
    list_exit::{self, Key, ListExitFrame, ListExitSync, RowIcon, TrackedRow},
    search,
};
use egui::{Id, Ui};
use std::ops::Range;
use ui_kit::theme::TreemapColorTable;

pub(super) fn key(report: &Distribution<'_>, i: usize) -> Key {
    Key::Extension(Id::new(report.value(i)))
}

pub(super) fn picked_row(
    ui: &Ui,
    id: Id,
    report: &Distribution<'_>,
    value: &[u8],
) -> Option<usize> {
    let hint = id.with("picked-row");
    let previous = ui.ctx().data(|d| d.get_temp::<usize>(hint));
    let index = report.position(value, previous)?;
    if Some(index) != previous {
        ui.ctx().data_mut(|d| d.insert_temp(hint, index));
    }
    Some(index)
}

pub(super) fn sync(
    view: &View<'_>,
    ui: &Ui,
    id: Id,
    report: &Distribution<'_>,
    range: &Range<usize>,
    colors: &TreemapColorTable,
) -> ListExitFrame {
    let disk = view.model.disk.as_ref().expect("ready");
    let context = Id::new((
        view.model.insights.origin,
        disk.volume,
        disk.root,
        disk.metric,
        disk.ext_sort,
        disk.ext_order,
    ));
    let data_rev = match report {
        Distribution::Ready(rows) => Id::new(rows.as_ptr()).value(),
        Distribution::Projected(v, _) => Id::new(v.revision()).value(),
    };
    list_exit::sync(
        ui.ctx(),
        ListExitSync {
            id,
            context_hash: context.value(),
            data_rev,
            scroll_row: range.start,
            visible_len: range.len(),
            total_rows: report.len(),
        },
        || {
            range
                .clone()
                .map(|i| {
                    let value = report.value(i);
                    TrackedRow {
                        row_index: i,
                        key: key(report, i),
                        name: if value.is_empty() {
                            view.strings.no_ext_short.to_owned()
                        } else {
                            search::extension_label(value, view.strings)
                        },
                        icon: RowIcon::Swatch(colors.color_for(value)),
                        in_trash: false,
                        indent_x: 0.,
                    }
                })
                .collect()
        },
        Some(&|_| true),
    )
}
