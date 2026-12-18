//! Centered setup sheet components shared by native onboarding surfaces.
mod details;

pub use details::{ActionPair, ActionState, Notice, divider};

use super::{Icon, icon};
use crate::{
    layers::Snapshot,
    motion::ScalarTrack,
    text,
    tokens::{self, Space, TextRole, look, mix, palette},
};
use egui::{
    Align, Color32, Context, Rect, Response, Sense, StrokeKind, TextureHandle, Ui, Vec2, pos2, vec2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State<'a> {
    Action,
    Alternative,
    Waiting(&'a str),
    Disabled,
    Done(&'a str),
}

#[derive(Clone, Copy)]
pub struct OptionRow<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub action: &'a str,
    pub texture: Option<&'a TextureHandle>,
    pub fallback: Icon,
    pub state: State<'a>,
}

fn paint_image(ui: &Ui, rect: Rect, texture: Option<&TextureHandle>, fallback: Icon) {
    if let Some(t) = texture {
        ui.painter().image(
            t.id(),
            rect,
            Rect::from_min_max(egui::Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
    } else {
        icon(ui.painter(), rect, fallback, palette(ui.ctx()).blue);
    }
}

fn balanced_width(ctx: &Context, label: &str, role: TextRole, available: f32) -> f32 {
    let full = text::measure_wrap(ctx, label, role, false, available);
    if full.lines < 2 {
        return available;
    }
    // Aim for a last line about 60% as long as its neighbours. CoreText
    // chooses the breaks, and the sheet must keep its premeasured height.
    let natural = text::measure_line(ctx, label, role, false).width_pt;
    let mut width = (natural / (full.lines as f32 - 0.4))
        .max(available * 2. / 3.)
        .ceil();
    while width < available {
        let fit = text::measure_wrap(ctx, label, role, false, width);
        if fit.lines == full.lines && fit.height_pt.ceil() <= full.height_pt.ceil() {
            return width;
        }
        width = width.midpoint(available).ceil();
    }
    available
}

fn paragraph(ui: &Ui, rect: Rect, align: Align, label: &str, role: TextRole, color: Color32) {
    let ctx = ui.ctx();
    let available = rect.width().floor().max(1.);
    let (style, size, system) = text::resolve_role(ctx, role, false);
    let key = egui::Id::new((
        "setup-wrap",
        label,
        style,
        size.to_bits(),
        system,
        available.to_bits(),
    ));
    let width = ctx
        .data(|data| data.get_temp::<f32>(key))
        .unwrap_or_else(|| {
            let width = balanced_width(ctx, label, role, available);
            ctx.data_mut(|data| data.insert_temp(key, width));
            width
        });
    let bounds =
        egui::Align2([align, Align::Min]).align_size_within_rect(vec2(width, rect.height()), rect);
    text::paint_wrapped(ui.painter(), bounds, align, label, role, false, color);
}

struct HeroLayout {
    title: Rect,
    title_size: f32,
    subtitle: Rect,
}

impl HeroLayout {
    fn measure(ctx: &Context, width: f32, headline: &str, subtitle: &str) -> Self {
        let size = look(ctx).text_size + 13.;
        let metrics = text::measure_sized(ctx, headline, size, false, true);
        let title_size = if metrics.width_pt > width {
            size * width / metrics.width_pt
        } else {
            size
        };
        // A fallback font for CJK glyphs can be taller than the display font.
        let title = Rect::from_min_size(
            pos2(0., 64. + Space::MD),
            vec2(width, (size * 1.35).max(metrics.height_pt).ceil()),
        );
        let body = text::measure_wrap(ctx, subtitle, TextRole::Body, false, width)
            .height_pt
            .ceil();
        Self {
            title,
            title_size,
            subtitle: Rect::from_min_size(pos2(0., title.bottom() + Space::SM), vec2(width, body)),
        }
    }
}

#[must_use]
pub fn hero_height(ctx: &Context, width: f32, title: &str, subtitle: &str) -> f32 {
    HeroLayout::measure(ctx, width, title, subtitle)
        .subtitle
        .bottom()
}

pub fn hero(ui: &mut Ui, texture: Option<&TextureHandle>, title: &str, subtitle: &str) {
    let p = palette(ui.ctx());
    let w = ui.available_width();
    let layout = HeroLayout::measure(ui.ctx(), w, title, subtitle);
    let (r, _) = ui.allocate_exact_size(vec2(w, layout.subtitle.bottom()), Sense::hover());
    paint_image(
        ui,
        Rect::from_center_size(pos2(r.center().x, r.top() + 32.), Vec2::splat(64.)),
        texture,
        Icon::Settings,
    );
    text::paint_line_sized(
        ui.painter(),
        layout.title.translate(r.min.to_vec2()),
        Align::Center,
        title,
        text::SizedSpec {
            size: layout.title_size,
            mono: false,
            strong: true,
            truncate_width: None,
        },
        p.text,
    );
    paragraph(
        ui,
        layout.subtitle.translate(r.min.to_vec2()),
        Align::Center,
        subtitle,
        TextRole::Body,
        p.subtext,
    );
}

fn pill_width(ctx: &Context, label: &str) -> f32 {
    text::measure_line(ctx, label, TextRole::Body, false)
        .width_pt
        .ceil()
        + 26.
}

fn pill_at(ui: &Ui, r: Rect, label: &str, response: Option<&Response>, state: State<'_>) {
    let p = palette(ui.ctx());
    let (hover, press) = response.map_or((0., 0.), |res| {
        (
            ScalarTrack::hover(ui.ctx(), res.id.with("pill"), res.hovered()),
            ScalarTrack::hover(
                ui.ctx(),
                res.id.with("pressed"),
                res.is_pointer_button_down_on(),
            ),
        )
    });
    let (bg, fg) = match state {
        State::Action => (
            mix(p.blue, p.text, press * 0.16 + hover * 0.05),
            Color32::WHITE,
        ),
        State::Alternative => (
            mix(
                p.blue.gamma_multiply(0.12),
                p.blue.gamma_multiply(0.23),
                hover,
            ),
            p.blue,
        ),
        _ => (p.text.gamma_multiply(0.065), p.text.gamma_multiply(0.32)),
    };
    ui.painter().rect_filled(r, r.height() * 0.5, bg);
    text::paint_truncated(
        ui.painter(),
        r.shrink2(vec2(6., 0.)),
        Align::Center,
        label,
        TextRole::Body,
        false,
        fg,
    );
}

pub fn button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let h = (look(ui.ctx()).text_size + 15.).max(28.);
    let (r, response) = ui.allocate_exact_size(
        vec2(pill_width(ui.ctx(), label).min(ui.available_width()), h),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    pill_at(
        ui,
        r,
        label,
        Some(&response),
        if enabled {
            State::Action
        } else {
            State::Disabled
        },
    );
    response
}

pub fn back(ui: &mut Ui, tip: &str) -> Response {
    let (r, response) = ui.allocate_exact_size(Vec2::splat(28.), Sense::click());
    let p = palette(ui.ctx());
    let hover = ScalarTrack::hover(ui.ctx(), response.id.with("hover"), response.hovered());
    ui.painter()
        .circle_filled(r.center(), 14., p.text.gamma_multiply(0.08 + 0.06 * hover));
    icon(ui.painter(), r.shrink(7.), Icon::ChevronLeft, p.text);
    super::tooltip(response, tip)
}

pub fn option_row(ui: &mut Ui, model: OptionRow<'_>) -> (Rect, Option<Response>) {
    draw_option(ui, model, None, None)
}

/// During the transfer, the original slot retains its layout but never
/// handles an action. The floating window reuses this row's actual paint.
pub fn transferring_row(
    ui: &mut Ui,
    model: OptionRow<'_>,
    snapshot: &mut Snapshot,
    vacancy: Option<&str>,
) -> Rect {
    draw_option(ui, model, Some(snapshot), vacancy).0
}

const OPTION_RADIUS: f32 = 22.;

impl OptionRow<'_> {
    #[must_use]
    pub fn height(self, ctx: &Context, width: f32) -> f32 {
        OptionLayout::measure(ctx, width, self).size.y
    }
}

struct OptionLayout {
    size: Vec2,
    title: Rect,
    description: Rect,
    button: Rect,
}

impl OptionLayout {
    fn measure(ctx: &Context, width: f32, model: OptionRow<'_>) -> Self {
        let action = if let State::Done(done) = model.state {
            done
        } else {
            model.action
        };
        let action_w = pill_width(ctx, action).min(width * 0.38);
        let body = (width - 102. - action_w).max(40.);
        let title_h = text::measure_wrap(ctx, model.title, TextRole::Title, true, body)
            .height_pt
            .ceil();
        let desc_h = text::measure_wrap(ctx, model.description, TextRole::Body, false, body)
            .height_pt
            .ceil();
        let content_h = title_h + 4. + desc_h;
        let size = vec2(width, (content_h + 26.).max(82.));
        let top = (size.y - content_h) * 0.5;
        Self {
            size,
            title: Rect::from_min_size(pos2(68., top), vec2(body, title_h)),
            description: Rect::from_min_size(pos2(68., top + title_h + 4.), vec2(body, desc_h)),
            button: Rect::from_center_size(
                pos2(width - 18. - action_w * 0.5, size.y * 0.5),
                vec2(action_w, look(ctx).text_size + 12.),
            ),
        }
    }

    fn paint(&self, ui: &Ui, model: OptionRow<'_>, r: Rect, bg: Color32, hit: Option<&Response>) {
        let p = palette(ui.ctx());
        let symbol = Rect::from_center_size(pos2(r.left() + 39., r.center().y), Vec2::splat(42.));
        paint_image(ui, symbol, model.texture, model.fallback);
        let delta = r.min.to_vec2();
        text::paint_wrapped(
            ui.painter(),
            self.title.translate(delta),
            Align::Min,
            model.title,
            TextRole::Title,
            true,
            p.text,
        );
        paragraph(
            ui,
            self.description.translate(delta),
            Align::Min,
            model.description,
            TextRole::Body,
            mix(p.text, bg, 0.38),
        );
        let button = self.button.translate(delta);
        if let State::Done(label) = model.state {
            text::paint_truncated(
                ui.painter(),
                button.shrink2(vec2(10., 0.)).translate(vec2(-7., 0.)),
                Align::Max,
                label,
                TextRole::Body,
                true,
                p.text,
            );
            icon(
                ui.painter(),
                Rect::from_center_size(
                    pos2(button.right() - 6., button.center().y),
                    Vec2::splat(14.),
                ),
                Icon::Check,
                p.text,
            );
        } else {
            pill_at(ui, button, model.action, hit, model.state);
        }
    }
}

fn draw_option(
    ui: &mut Ui,
    model: OptionRow<'_>,
    snapshot: Option<&mut Snapshot>,
    vacancy: Option<&str>,
) -> (Rect, Option<Response>) {
    let p = palette(ui.ctx());
    let layout = OptionLayout::measure(ui.ctx(), ui.available_width(), model);
    let (r, base) = ui.allocate_exact_size(layout.size, Sense::hover());
    if let State::Waiting(notice) = model.state {
        placeholder(ui, r, notice, OPTION_RADIUS);
        return (r, None);
    }

    let interactive = snapshot.is_none();
    let active = interactive && matches!(model.state, State::Action | State::Alternative);
    let hit = ui.interact(
        r,
        base.id.with("action"),
        if active {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = if interactive {
        ScalarTrack::hover(ui.ctx(), hit.id.with("hover"), active && hit.hovered())
    } else {
        0.
    };
    let ink = if p.dark { p.surface0 } else { p.base };
    let bg = mix(p.backdrop_bottom, ink, 0.18 + hover * 0.28);
    let border = egui::Stroke::new(1_f32, p.text.gamma_multiply(0.09));
    if vacancy.is_none() {
        let shadow = egui::epaint::Shadow {
            offset: [0, 3],
            blur: 21,
            spread: 0,
            color: p.shadow.gamma_multiply(0.50 + 0.25 * hover),
        };
        ui.painter().add(shadow.as_shape(r, OPTION_RADIUS));
        ui.painter()
            .rect(r, OPTION_RADIUS, bg, border, StrokeKind::Inside);
    }
    let record = snapshot.and_then(|image| {
        image.in_parent = vacancy.is_none();
        // Don't let the panel carry a cropped row beyond its scroll area.
        if !ui.clip_rect().contains_rect(r) {
            image.clipped();
            return None;
        }
        let key = egui::Id::new((
            (model.title, model.description, model.action, model.state),
            model.texture.map(TextureHandle::id),
            (
                r.width().to_bits(),
                r.height().to_bits(),
                ui.ctx().pixels_per_point().to_bits(),
            ),
            (
                look(ui.ctx()).text_size.to_bits(),
                p.text,
                p.blue,
                p.dark,
                bg,
            ),
        ));
        image.needs(key).then(|| {
            // A long visit to another app can leave hover tracks frozen in
            // their pressed state. Never replay them during the handoff.
            for suffix in ["hover", "pill", "pressed"] {
                ScalarTrack::forget(ui.ctx(), hit.id.with(suffix));
            }
            image.surface = crate::layers::snapshot::Surface {
                fill: bg,
                border: egui::Stroke::new(border.width * ui.ctx().zoom_factor(), border.color),
                radius: OPTION_RADIUS * ui.ctx().zoom_factor(),
            };
            (
                image,
                key,
                ui.ctx().graphics_mut(|g| g.entry(ui.layer_id()).next_idx()),
            )
        })
    });
    if vacancy.is_none() || record.is_some() {
        layout.paint(ui, model, r, bg, interactive.then_some(&hit));
    }
    if let Some((image, key, start)) = record {
        image.record(ui, key, r, start);
        if vacancy.is_some() {
            ui.ctx().graphics_mut(|g| {
                let list = g.entry(ui.layer_id());
                for i in start.0..list.next_idx().0 {
                    list.reset_shape(egui::layers::ShapeIdx(i));
                }
            });
        }
    }
    if let Some(notice) = vacancy {
        placeholder(ui, r, notice, OPTION_RADIUS);
    }
    (r, active.then_some(hit))
}

fn placeholder(ui: &Ui, r: Rect, notice: &str, radius: f32) {
    let p = palette(ui.ctx());
    let mut outline = tokens::outline(r.shrink(0.5), radius);
    outline.push(outline[0]);
    ui.painter().extend(egui::Shape::dashed_line(
        &outline,
        (1., p.text.gamma_multiply(0.24)),
        4.,
        5.,
    ));
    text::paint_truncated(
        ui.painter(),
        r.shrink(10.),
        Align::Center,
        notice,
        TextRole::Caption,
        true,
        p.subtext,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::{Look, Palette};
    use egui::{Context, Pos2, RawInput, epaint::ClippedShape};

    #[test]
    fn setup_headings_reserve_space_for_the_actual_fallback_font() {
        let ctx = Context::default();
        for system_font in [true, false] {
            let look = Look {
                text_size: 18.,
                system_font,
                ..Look::default()
            };
            tokens::apply(&ctx, look, Palette::new(false, look.accent));
            for title in [
                "Folira のファイルアクセス",
                "讓 Folira 取用檔案",
                "让 Folira 访问文件",
            ] {
                let layout = HeroLayout::measure(&ctx, 500., title, "Subtitle");
                let measured = text::measure_sized(&ctx, title, layout.title_size, false, true);
                assert!(layout.title.height() >= measured.height_pt);
                assert!(layout.subtitle.top() >= layout.title.bottom() + Space::SM);
            }
        }
    }

    #[test]
    fn long_paragraphs_balance_the_last_line_without_growing_the_sheet() {
        use crate::macos::text::{AlignX, WrapSpec, rasterize_wrap};
        let ctx = Context::default();
        for system_font in [true, false] {
            let look = Look {
                text_size: 18.,
                system_font,
                ..Look::default()
            };
            tokens::apply(&ctx, look, Palette::new(false, look.accent));
            for (label, role) in [
                (
                    "Save settings, stop sharing and monitoring, then recheck access.",
                    TextRole::Body,
                ),
                (
                    "Aktiviere den Festplattenvollzugriff oder wähle einzelne Ordner aus.",
                    TextRole::Caption,
                ),
                (
                    "保護されたフォルダも検索と容量の集計に含めます。",
                    TextRole::Body,
                ),
            ] {
                let single = text::measure_line(&ctx, label, role, false).width_pt.ceil() + 8.;
                assert_eq!(
                    balanced_width(&ctx, label, role, single).to_bits(),
                    single.to_bits()
                );
                let column = (single * 0.94).floor();
                let original = text::measure_wrap(&ctx, label, role, false, column);
                let width = balanced_width(&ctx, label, role, column);
                assert!(width < column, "{label}");
                let (style, size, system) = text::resolve_role(&ctx, role, false);
                let rendered = rasterize_wrap(
                    label,
                    WrapSpec {
                        style,
                        size,
                        system,
                        max_width: width,
                        align: AlignX::Left,
                        color_rgb: None,
                        scale: 2.,
                    },
                );
                assert_eq!(rendered.lines, original.lines);
                assert!(!rendered.truncated);
                assert!(rendered.height_pt - 2. * rendered.pad_pt <= original.height_pt + 1.);
                let last = rendered.line_widths.last().expect("wrapped line");
                assert!(*last > rendered.content_width_pt / 3., "{label}");
            }
        }
    }

    fn render(
        ctx: &Context,
        state: State<'_>,
        transfer: Option<(&mut Snapshot, Option<&str>)>,
    ) -> (Rect, Vec<ClippedShape>) {
        let mut bounds = Rect::NOTHING;
        let mut transfer = transfer;
        let out = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(500., 440.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let model = OptionRow {
                            title: "完全磁盘访问（推荐）",
                            description: "覆盖受保护的文件夹，让搜索结果和空间统计更完整。",
                            action: "允许",
                            texture: None,
                            fallback: Icon::HardDrive,
                            state,
                        };
                        bounds = if let Some((snapshot, vacant)) = transfer.as_mut() {
                            transferring_row(ui, model, snapshot, *vacant)
                        } else {
                            option_row(ui, model).0
                        };
                    });
            },
        );
        (bounds, out.shapes)
    }

    #[test]
    fn card_has_identical_paint_before_lifting_and_after_returning() {
        for (size, dark) in [(13., false), (18., true)] {
            let ctx = Context::default();
            let look = Look {
                text_size: size,
                ..Look::default()
            };
            tokens::apply(&ctx, look, Palette::new(dark, look.accent));
            let mut snapshot = Snapshot::default();
            for state in [State::Action, State::Done("完成")] {
                let (home, initial) = render(&ctx, state, None);
                let (lift, moving) = render(&ctx, state, Some((&mut snapshot, None)));
                assert_eq!(home, lift);
                assert!(initial == moving, "native handoff changed the source row");
                let (vacant, slot) = render(&ctx, state, Some((&mut snapshot, Some("Waiting"))));
                assert_eq!(home, vacant);
                assert_ne!(initial, slot);
                let (returning, landing) = render(&ctx, state, Some((&mut snapshot, None)));
                let (end, restored) = render(&ctx, state, None);
                assert_eq!(home, returning);
                assert_eq!(home, end);
                assert!(
                    initial == landing && landing == restored,
                    "row moved or faded a second time"
                );
            }
        }
    }
}
