use super::*;
use crate::{
    app::{events::Monitor, navigation::SEARCH_INPUT_ID_KEY, sharing::Sharing},
    browser::Model,
    i18n::Locale,
    unified::Library,
};
use egui::{Context, Id, RawInput, Rect, vec2};

type Row = [Rect; 12];

fn bounds_id() -> Id {
    Id::new("search-toolbar-layout-test")
}

pub(super) fn capture(ui: &Ui, slot: u8, rect: Rect) {
    if slot < 12 {
        ui.data_mut(|d| {
            d.get_temp_mut_or(bounds_id(), [Rect::NOTHING; 12])[slot as usize] = rect;
        });
    }
}

fn layout(ctx: &Context, view: &View<'_>, width: f32) -> (Rect, Row, f32) {
    let mut bottom = 0.;
    drop(ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 700.))),
            ..Default::default()
        },
        |ctx| {
            ctx.data_mut(|d| d.remove::<Row>(bounds_id()));
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    toolbar(view, ui, &mut Vec::new());
                    bottom = ui.available_rect_before_wrap().top();
                });
        },
    ));
    let id = ctx
        .data(|d| d.get_temp::<Id>(Id::new(SEARCH_INPUT_ID_KEY)))
        .unwrap();
    let input = c::text_input_frame_rect(ctx, id).unwrap();
    let controls = ctx.data(|d| d.get_temp::<Row>(bounds_id())).unwrap();
    (input, controls, bottom)
}

#[test]
fn toolbar_gutters_and_right_edges_match_at_wrap_boundaries() {
    let model = Model::default();
    let sharing = Sharing::new();
    let monitor = Monitor::default();
    let library = Library::default();
    for locale in Locale::ALL {
        let view = View {
            library: Some(&library),
            ..View::for_test(&model, &sharing, &monitor, locale.strings())
        };
        for text_size in [11., 13., 18.] {
            let ctx = Context::default();
            let look = theme::Look {
                text_size,
                reduce_motion: true,
                ..Default::default()
            };
            theme::apply(&ctx, look, theme::Palette::new(false, look.accent));
            for width in [192., 264., 310., 431., 475., 622., 880., 1220.] {
                let (input, controls, bottom) = layout(&ctx, &view, width);
                let approx = |a: f32, b: f32| {
                    assert!(
                        (a - b).abs() <= 0.51,
                        "{} {text_size} pt {width} wide: {a} != {b}, input {input:?}, {controls:?}, bottom {bottom}",
                        locale.code()
                    );
                };
                let gap = theme::Space::SM;
                let right = width - gap;
                let last = if controls[11].is_positive() { 11 } else { 8 };
                approx(input.left(), gap);
                approx(input.top(), gap);
                approx(controls[4].right(), right);
                approx(controls[last].right(), right);
                approx(controls[5].left(), gap);
                let mut row = input;
                let mut previous = 0.;
                for rect in controls.into_iter().filter(Rect::is_positive) {
                    assert!(
                        rect.left() >= theme::FOCUS_RING_BLEED
                            && rect.right() <= width - theme::FOCUS_RING_BLEED
                    );
                    if rect.top() >= row.bottom() {
                        approx(row.top() - previous, gap);
                        previous = row.bottom();
                        row = rect;
                    } else {
                        approx(row.center().y, rect.center().y);
                        row |= rect;
                    }
                }
                approx(row.top() - previous, gap);
                approx(bottom - row.bottom(), gap);
            }
        }
    }
}

#[test]
fn active_selectors_keep_their_clear_buttons_and_avoid_repeating_a_single_category() {
    use crate::unified::{FilterId, Root, Scope};
    use fs_index::{Metadata, Volume, VolumeId, VolumeIndex};
    let sharing = Sharing::new();
    let monitor = Monitor::default();
    let lib = Library::default();
    let volume = VolumeIndex::new(
        Volume {
            id: VolumeId(1),
            mount: "/Volumes/Long folder for the selected project".into(),
            uuid: "A".into(),
            name: "Work".into(),
        },
        Metadata {
            inode: 38,
            ..Metadata::default()
        },
    )
    .unwrap();
    let mut model = Model::default();
    model.filter.state.scope = Scope::Volumes(vec![Root::capture(&volume)]);
    lib.activate(&mut model.filter.state, FilterId::Documents)
        .unwrap();
    for locale in Locale::ALL {
        let ctx = Context::default();
        let look = theme::Look {
            text_size: 18.,
            reduce_motion: true,
            ..theme::Look::default()
        };
        theme::apply(&ctx, look, theme::Palette::new(true, look.accent));
        let view = View {
            library: Some(&lib),
            ..View::for_test(&model, &sharing, &monitor, locale.strings())
        };
        let gap = theme::Space::SM;
        let paired = theme::BUTTON + 2. * theme::Space::XS;
        for width in [
            152., 175.5, 212., 241., 264., 315.5, 397., 443.5, 517., 723.5, 899., 1140.,
        ] {
            let (_, bounds, bottom) = layout(&ctx, &view, width);
            let last = usize::from(last_filter_slot(&ctx));
            let check = |delta: f32| {
                assert!(
                    delta.abs() <= 0.51,
                    "{} {width} delta {delta} {bounds:?}",
                    locale.code()
                );
            };
            assert!(
                matches!(last, 8 | 11),
                "category was repeated as an extra condition"
            );
            check(bounds[5].center().y - bounds[6].center().y);
            check(bounds[6].left() - bounds[5].right() - paired);
            assert!(bounds[6].right() + theme::BUTTON + theme::Space::XS <= width - gap + 0.51);
            if bounds[7].top() >= bounds[6].bottom() {
                check(bounds[7].left() - gap);
            } else {
                check(bounds[7].left() - bounds[6].right() - paired);
            }
            check(bounds[4].center().x - bounds[last].center().x);
            check(bounds[last].right() - width + gap);
            check(bounds[last].center().y - bounds[7].center().y);
            check(
                bottom
                    - bounds[5]
                        .bottom()
                        .max(bounds[7].bottom())
                        .max(bounds[last].bottom())
                    - gap,
            );
        }
    }
}

#[test]
fn clipped_search_and_tree_dates_reappear_on_widening() -> anyhow::Result<()> {
    use crate::{
        commands::Panel,
        disk::{Ordering, Projection, Request},
        engine::Loaded,
        i18n::EN,
    };
    use fs_index::{
        EntryId, Metadata, VolumeId,
        sort::{SortColumn, SortOrder},
    };
    use fs_macos::{apfs, coordinator::IndexCoordinator, scanner::ScanProgress};
    use std::sync::Arc;
    let home = tempfile::tempdir()?;
    let root = home.path().canonicalize()?;
    let volume = VolumeId(1);
    let guard = crate::engine::DISK_FIXTURE.lock().expect("native fixtures");
    let mut co =
        IndexCoordinator::rescan_volume(apfs::volume(volume, &root)?, &ScanProgress::default())?;
    drop(co.detach_watch());
    drop(guard);
    let file = Metadata {
        inode: 21,
        created: 1_650_000_000,
        modified: 1_720_000_000,
        ..Metadata::default()
    };
    co.index.insert(EntryId::ROOT, b"decoder.rs", file)?;
    let request = Request::new(&co.index);
    let mut projection = Projection::default();
    projection.build(&co.index, &request, &mut Ordering::default());
    let g = fs_query::executor::Generation::default();
    let rows = fs_query::volumes::VolumeSearch::default().prepare(
        [&co.index],
        &fs_query::parser::parse("ext:rs")?,
        SortColumn::Name,
        SortOrder::Asc,
        &g,
        g.next(),
    )?;
    let mut catalog = Catalog {
        disk: Arc::new(projection),
        rows,
        ..Catalog::default()
    };
    catalog
        .volumes
        .insert(volume, Loaded::for_test(co, root.join("index")));
    let model = Model {
        disk: Some(request),
        ..Model::default()
    };
    let monitor = Monitor::default();
    let sharing = Sharing::new();
    let view = View {
        catalog: Some(&catalog),
        show_created_column: true,
        ..View::for_test(&model, &sharing, &monitor, &EN)
    };
    let dates = [
        crate::browser::date(file.created),
        crate::browser::date(file.modified),
    ];
    for panel in [Panel::Search, Panel::Tree] {
        let ctx = Context::default();
        let look = theme::Look {
            reduce_motion: true,
            ..Default::default()
        };
        theme::apply(&ctx, look, theme::Palette::new(true, look.accent));
        for width in [440., 1440., 440.] {
            ui_kit::text::begin_capture(&ctx);
            drop(ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 640.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| view.show(panel, ui, &mut Vec::new()));
                },
            ));
            let captured = ui_kit::text::take_captured(&ctx);
            assert!(
                captured.iter().any(|cell| cell == "decoder.rs"),
                "{panel:?} {width} {captured:?}"
            );
            for date in &dates {
                assert_eq!(
                    captured.contains(date),
                    width > 1000.,
                    "{panel:?} {width} {captured:?}"
                );
            }
        }
    }
    Ok(())
}
