use super::super::{VisibleTreePass, render_visible_tree_rows};
use super::{
    Context, EntryId, Model, Monitor, RawInput, Rect, Request, Sharing, View, VolumeId, pos2,
    table_spec, theme, vec2,
};
use crate::{
    disk::{Ordering, Projection},
    engine::{Catalog, Loaded},
    i18n::EN,
};
use egui::{Id, ScrollArea, Shape};
use fs_index::Metadata;
use fs_macos::{apfs, coordinator::IndexCoordinator, scanner::ScanProgress};
use std::sync::Arc;
use ui_kit::components::show_virtual_rows;

fn tail_height(ctx: &Context, model: &Model, catalog: &Catalog, time: f64) -> Option<f32> {
    let sharing = Sharing::new();
    let monitor = Monitor::default();
    let view = View {
        catalog: Some(catalog),
        ..View::for_test(model, &sharing, &monitor, &EN)
    };
    let count = catalog.disk.tree.len();
    let row_h = theme::row_height(ctx);
    let scroll_id = Id::new("tail-scroll");
    let mut viewport = Rect::NOTHING;
    let output = ctx.run(
        RawInput {
            time: Some(time),
            screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(900., 450.))),
            ..RawInput::default()
        },
        |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    let spec = table_spec(ctx, 800., None, false);
                    let pass = VisibleTreePass {
                        scroll_id,
                        pan_id: Id::new("pan"),
                        widths: spec.widths,
                        width: spec.table_w,
                        v_height: row_h * 8.,
                        row_h,
                        total_rows: count,
                        pad_rows: 1,
                        list_active: false,
                        marquee_active: false,
                        per_row_mode: false,
                        backdrop_primary: None,
                        single_primary_key: None,
                    };
                    let scroll = ScrollArea::vertical()
                        .max_height(pass.v_height)
                        .auto_shrink([false, false]);
                    let bottom = f64::from(row_h) * (count + 1) as f64;
                    let shown = show_virtual_rows(
                        scroll,
                        ui,
                        scroll_id,
                        row_h,
                        count + 1,
                        Some(bottom),
                        |ui, range| {
                            assert!(range.start > 0);
                            assert_eq!(range.end, count + 1);
                            render_visible_tree_rows(
                                &view,
                                catalog,
                                ui,
                                range,
                                &pass,
                                &mut Vec::new(),
                            );
                        },
                    );
                    viewport = shown.inner_rect;
                    assert!((shown.offset + f64::from(viewport.height()) - bottom).abs() < 0.1);
                });
        },
    );
    // At the lower scroll limit the last live row ends one row above the
    // viewport edge. The departing wash must start here and be fully visible.
    let edge = viewport.bottom() - row_h;
    output.shapes.iter().find_map(|s| {
        let Shape::Rect(r) = &s.shape else {
            return None;
        };
        let h = r.rect.height();
        (r.rect.width() > 700.
            && (r.rect.top() - edge).abs() < 0.5
            && h > 0.5
            && h < row_h - 0.5
            && r.rect.bottom() <= viewport.bottom()
            && r.rect.bottom() <= s.clip_rect.bottom() + 0.1)
            .then_some(h)
    })
}

#[test]
fn deleting_last_row_at_scroll_limit_paints_exit_before_padding() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let registration = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
    let volume = VolumeId(3);
    let mut co =
        IndexCoordinator::rescan_volume(apfs::volume(volume, &root)?, &ScanProgress::default())?;
    drop(co.detach_watch());
    drop(registration);
    for i in 0..48 {
        co.index.insert(
            EntryId::ROOT,
            format!("source-{i:02}.rs").as_bytes(),
            Metadata {
                inode: 100 + i,
                ..Metadata::default()
            },
        )?;
    }
    let request = Request::new(&co.index);
    let mut disk = Projection::default();
    disk.build(&co.index, &request, &mut Ordering::default());
    let model = Model {
        disk: Some(request),
        ..Model::default()
    };
    let mut catalog = Catalog {
        disk: Arc::new(disk),
        ..Catalog::default()
    };
    catalog
        .volumes
        .insert(volume, Loaded::for_test(co, root.join("cache")));
    let ctx = Context::default();
    let look = theme::Look::default();
    theme::apply(&ctx, look, theme::Palette::new(true, look.accent));
    assert!(tail_height(&ctx, &model, &catalog, 1.).is_none());
    let removed = catalog.disk.tree.last().unwrap().0.id;
    let v = &mut catalog.volumes.get_mut(&volume).unwrap().coordinator.index;
    v.remove(removed);
    assert!(Projection::retire(
        &mut catalog.disk,
        v,
        &fs_query::volumes::Removed::new(&[removed]),
        &[]
    ));
    let first = tail_height(&ctx, &model, &catalog, 1.02).expect("missing tail exit");
    let second = tail_height(&ctx, &model, &catalog, 1.07).expect("tail must still be visible");
    assert!(second < first);
    assert!(tail_height(&ctx, &model, &catalog, 1.6).is_none());
    Ok(())
}
