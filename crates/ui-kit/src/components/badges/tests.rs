use super::*;
use crate::tokens::{FOCUS_RING_BLEED, Look, Palette};
use egui::{Pos2, RawInput, ViewportId};

const THREE: [BadgeItem<'static>; 4] = [
    BadgeItem::Removable("视频"),
    BadgeItem::Removable("文件大小 > 500 MB"),
    BadgeItem::Removable("修改时间 最近 7 天"),
    BadgeItem::Clear("清除"),
];
const TWO: [BadgeItem<'static>; 3] = [THREE[0], THREE[2], THREE[3]];

#[derive(Default)]
struct Render {
    items: Vec<(usize, Rect)>,
    height: f32,
    leaving: usize,
}

struct Bar {
    ctx: Context,
    time: f64,
    dt: f64,
    width: f32,
    scale: f32,
}

impl Bar {
    fn new(rate: i32, look: Look) -> Self {
        let ctx = Context::default();
        tokens::apply(&ctx, look, Palette::new(false, look.accent));
        Self {
            ctx,
            time: 0.,
            dt: 1. / f64::from(rate),
            width: 723.,
            scale: 2.,
        }
    }

    fn show(&mut self, items: &[BadgeItem<'_>]) -> Render {
        self.time += self.dt;
        let mut frame = Render::default();
        let mut data = RawInput {
            time: Some(self.time),
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(self.width + 24., 240.),
            )),
            ..Default::default()
        };
        data.viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(self.scale);
        drop(self.ctx.run(data, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let bounds = Rect::from_min_size(ui.cursor().min, vec2(self.width, 160.));
                let mut strip = ui.new_child(egui::UiBuilder::new().max_rect(bounds));
                let ui = &mut strip;
                let id = ui.make_persistent_id("strip");
                let start = ui.cursor().top();
                frame.items.clear();
                badge_strip(ui, "strip", items, true, |sub, i, r, remove| {
                    assert!(!remove && !r.clicked());
                    assert!(
                        sub.clip_rect()
                            .contains_rect(r.rect.expand(FOCUS_RING_BLEED)),
                        "control {:?} vs clip {:?}",
                        r.rect,
                        sub.clip_rect()
                    );
                    frame.items.push((i, r.rect));
                });
                frame.height = ui.cursor().top() - start;
                frame.leaving = ctx.data(|d| d.get_temp::<Strip>(id)).map_or(0, |s| {
                    s.slots.iter().filter(|slot| slot.index.is_none()).count()
                });
            });
        }));
        frame
    }
    fn settle(&mut self, items: &[BadgeItem<'_>]) -> Render {
        for _ in 0..(0.55 / self.dt) as usize {
            self.show(items);
        }
        self.show(items)
    }
}

#[test]
fn the_entire_row_shares_a_center_and_controls_fit_at_multiple_scales() {
    let wide = [
        BadgeItem::Removable("Video"),
        BadgeItem::Removable("Dateigröße größer als 500 MB"),
        BadgeItem::Removable("Änderungsdatum in den letzten sieben Tagen"),
        BadgeItem::More("+13"),
        BadgeItem::Clear("Clear"),
    ];
    for text_size in [11., 13., 18.] {
        let mut bar = Bar::new(
            120,
            Look {
                text_size,
                reduce_motion: true,
                ..Default::default()
            },
        );
        for zoom in [1., 1.25, 1.5, 2.] {
            bar.scale = zoom;
            for width in [220., 305., 409., 518., 811.] {
                bar.width = width;
                let items = if width < 400. { &wide[2..] } else { &wide[..] };
                let frame = bar.show(items);
                assert_eq!(frame.items.len(), items.len());
                let mid = frame.items[0].1.center().y;
                for (i, r) in &frame.items {
                    assert!(
                        (r.center().y - mid).abs() <= 0.5 / zoom + 0.01,
                        "{width} {text_size} {r:?}"
                    );
                    if *i > 0 {
                        assert!(r.left() > frame.items[i - 1].1.right());
                    }
                    assert!(
                        r.width() > 0. && r.right() <= frame.items[0].1.left() + width + 0.6,
                        "{width} {zoom} {text_size} {:?}",
                        frame.items
                    );
                }
            }
        }
    }
}

#[test]
fn removing_the_middle_value_only_moves_its_followers_and_then_releases_it() {
    for hz in [60, 120, 160, 300] {
        let mut bar = Bar::new(hz, Look::default());
        let start = bar.settle(&THREE);
        let origin = start.items[0].1;
        let from = start.items[2].1.left();
        let to = start.items[1].1.left();
        let mut last = from;
        let mut moved = 0;
        for _ in 0..hz / 2 {
            let next = bar.show(&TWO);
            assert_eq!(next.items.len(), 3);
            assert_eq!(next.items[0], (0, origin));
            assert_eq!(next.items[1].0, 1);
            assert!((next.height - start.height).abs() < 0.1);
            let x = next.items[1].1.left();
            assert!(x <= last + 0.01 && x >= to - 0.51);
            if x > to + 1. && x < from - 1. {
                assert_eq!(next.leaving, 1);
                moved += 1;
            }
            last = x;
        }
        assert!(moved >= 5);
        assert!((last - to).abs() < 0.51);
        assert_eq!(bar.show(&TWO).leaving, 0);
    }
}

#[test]
fn clearing_and_restoring_the_strip_interpolates_height_without_hidden_actions() {
    let mut bar = Bar::new(120, Look::default());
    let start = bar.settle(&THREE);
    let mut h = start.height;
    for _ in 0..9 {
        let next = bar.show(&[]);
        assert_eq!(next.items, []);
        assert!(next.height <= h + 0.01);
        h = next.height;
    }
    assert!(h > 0. && h < start.height);
    let reverse = bar.show(&THREE);
    assert!((reverse.height - h).abs() < 3.);
    let end = bar.settle(&THREE);
    assert_eq!(end.items, start.items);
    assert_eq!(bar.settle(&[]).height.to_bits(), 0f32.to_bits());
    let entering = bar.show(&THREE);
    assert!(entering.height < start.height);
    bar.width = 500.;
    assert_eq!(bar.show(&TWO).items.len(), 3);
}

#[test]
fn repeated_labels_remain_distinct_and_reduced_motion_snaps() {
    let mut bar = Bar::new(
        60,
        Look {
            reduce_motion: true,
            ..Default::default()
        },
    );
    let row = [THREE[0], THREE[0], THREE[3]];
    let full = bar.show(&row);
    assert_eq!(full.items.len(), 3);
    assert!(full.items[1].1.left() > full.items[0].1.right());
    let single = bar.show(&row[..1]);
    assert_eq!(single.items, [full.items[0]]);
    assert_eq!(single.leaving, 0);
    let empty = bar.show(&[]);
    assert_eq!(empty.height.to_bits(), 0f32.to_bits());
}
