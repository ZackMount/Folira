use super::{
    Spec,
    geometry::native,
    input::{Regions, Target},
};
use egui::{Rect, Vec2, pos2, vec2};
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained};
use objc2_app_kit::{
    NSColor, NSFont, NSFontWeightSemibold, NSImage, NSImageScaling, NSImageView, NSTextAlignment,
    NSTextField, NSView, NSWorkspace,
};
use objc2_foundation::{NSRect, NSString};

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

pub(super) fn round(view: &NSView, radius: f32, fill: Option<&NSColor>) {
    view.setWantsLayer(true);
    let layer = view.layer().expect("layer-backed companion view");
    layer.setCornerRadius(f64::from(radius));
    layer.setMasksToBounds(true);
    if let Some(color) = fill {
        layer.setBackgroundColor(Some(&color.CGColor()));
    }
}

fn text(
    mtm: MainThreadMarker,
    value: &str,
    font: f32,
    strong: bool,
    width: f32,
) -> Retained<NSTextField> {
    let label = NSTextField::wrappingLabelWithString(&NSString::from_str(value), mtm);
    let face = if strong {
        // SAFETY: This is the immutable AppKit font weight constant.
        NSFont::systemFontOfSize_weight(f64::from(font), unsafe { NSFontWeightSemibold })
    } else {
        NSFont::systemFontOfSize(f64::from(font))
    };
    label.setFont(Some(&face));
    label.setSelectable(false);
    label.setTextColor(Some(&NSColor::labelColor()));
    label.setPreferredMaxLayoutWidth(f64::from(width));
    label
}

fn height(label: &NSTextField) -> f32 {
    label.intrinsicContentSize().height.ceil() as f32
}

const NUMBER: f32 = 23.;

fn instruction_frames(width: f32, height: f32, pad: f32) -> (Rect, Rect) {
    // The draggable tile below an instruction isn't part of its text block.
    let mid = pad + height.max(NUMBER) * 0.5;
    let circle = Rect::from_center_size(pos2(8. + NUMBER * 0.5, mid), Vec2::splat(NUMBER));
    let label = rect(41., mid - height * 0.5, width, height);
    (circle, label)
}

struct Instruction {
    label: Retained<NSTextField>,
    frame: Rect,
    text_h: f32,
    proxy: bool,
}

fn measure_rows(
    mtm: MainThreadMarker,
    spec: &Spec<'_>,
    w: f32,
    header: f32,
    max_height: f32,
) -> (Vec<Instruction>, f32, f32) {
    let mut font = spec.font;
    let body = w - 72.;
    loop {
        let mut items = Vec::with_capacity(spec.rows.len());
        let mut unpadded = header + 14.;
        for (index, line) in spec.rows.iter().enumerate() {
            let label = text(mtm, line, font, false, body);
            let text_h = height(&label);
            let proxy = spec.proxy.as_ref().is_some_and(|p| p.index == index);
            let row_h = text_h.max(NUMBER) + if proxy { 48. } else { 0. };
            items.push(Instruction {
                label,
                frame: rect(10., 0., w - 20., row_h),
                text_h,
                proxy,
            });
            unpadded += row_h + 4.;
        }
        // Each point of padding costs two points on every row. Changing
        // padding never requires reshaping the same strings.
        let available = ((max_height - unpadded) / (2. * items.len() as f32)).floor();
        if available >= 3. || font <= 11. {
            let pad = available.clamp(3., 8.);
            let mut y = header + 8.;
            for row in &mut items {
                row.frame = rect(10., y, w - 20., row.frame.height() + 2. * pad);
                y += row.frame.height() + 4.;
            }
            return (items, y + 6., pad);
        }
        font -= 1.;
    }
}

// Keep the active instruction inside the body even on a very short display.
// The header and its Back target stay fixed while rows move underneath.
fn scroll_offset(active: Rect, full_height: f32, height: f32) -> Vec2 {
    vec2(
        0.,
        (height - 10. - active.bottom())
            .min(0.)
            .max(height - full_height),
    )
}

struct Badge {
    view: Retained<NSView>,
    accent: Retained<NSView>,
    digits: [Retained<NSTextField>; 2],
}

struct Row {
    key: egui::Id,
    rect: Rect,
    view: Retained<NSView>,
    label: Retained<NSTextField>,
    badge: Badge,
    start: f32,
    origin: Option<(usize, Rect)>,
    exit_alpha: f64,
}

pub(super) struct Content {
    pub view: Retained<NSView>,
    pub size: Vec2,
    pub regions: Regions,
    pub proxy: Option<Retained<NSView>>,
    mtm: MainThreadMarker,
    rows: Vec<Row>,
    header: Option<Retained<NSView>>,
    pub(super) clipped: bool,
    limit: Option<f32>,
    pub(super) active: usize,
    highlight: Option<Retained<NSView>>,
}

impl Content {
    fn new(mtm: MainThreadMarker, size: Vec2) -> Self {
        let view = NSView::initWithFrame(
            NSView::alloc(mtm),
            native(size.y, Rect::from_min_size(egui::Pos2::ZERO, size)),
        );
        view.setWantsLayer(true);
        view.setAutoresizesSubviews(false);
        view.setClipsToBounds(false);
        Self {
            view,
            size,
            regions: Regions::default(),
            proxy: None,
            rows: Vec::new(),
            header: None,
            clipped: false,
            limit: None,
            active: 0,
            highlight: None,
            mtm,
        }
    }

    fn place(&self, view: &NSView, r: Rect) {
        view.setFrame(native(self.size.y, r));
        self.view.addSubview(view);
    }

    fn fill(&self, r: Rect, radius: f32, color: &NSColor) {
        let view = NSView::initWithFrame(NSView::alloc(self.mtm), NSRect::default());
        round(&view, radius, Some(color));
        self.place(&view, r);
    }

    fn centered(&self, r: Rect, label: &NSTextField) {
        let size = label.intrinsicContentSize();
        label.setAlignment(NSTextAlignment::Center);
        self.place(
            label,
            Rect::from_center_size(r.center(), vec2(r.width(), size.height.ceil() as f32)),
        );
    }

    fn image(&self, r: Rect, icon: &NSImage) {
        let v = NSImageView::initWithFrame(NSImageView::alloc(self.mtm), NSRect::default());
        v.setImage(Some(icon));
        v.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        self.place(&v, r);
    }

    fn add_proxy(&mut self, spec: &Spec<'_>, r: Rect) {
        let Some(proxy) = &spec.proxy else {
            return;
        };
        self.fill(
            r,
            7.,
            &NSColor::controlBackgroundColor().colorWithAlphaComponent(0.84),
        );
        let tile = Self::new(self.mtm, r.size());
        let label = text(self.mtm, proxy.label, 13., false, r.width() - 46.);
        label.setMaximumNumberOfLines(1);
        let width = (label.intrinsicContentSize().width.ceil() as f32 + 6.).min(r.width() - 46.);
        let x = (r.width() - width - 30.) * 0.5;
        let icon = NSWorkspace::sharedWorkspace()
            .iconForFile(&NSString::from_str(&proxy.path.to_string_lossy()));
        tile.image(rect(x, 7., 26., 26.), &icon);
        tile.place(
            &label,
            rect(x + 30., (40. - height(&label)) * 0.5, width, height(&label)),
        );
        self.place(&tile.view, r);
        self.regions.buttons.push((r, Target::Proxy));
        self.regions.path = Some(proxy.path.to_owned());
        self.proxy = Some(tile.view);
    }

    fn badge(&self, circle: Rect, number: &str, muted: &NSColor, blue: &NSColor) -> Badge {
        let area = rect(0., 0., circle.width(), circle.height());
        let base = Self::new(self.mtm, area.size());
        let accent = Self::new(self.mtm, area.size());
        let digit = text(self.mtm, number, 12., true, 21.);
        let bright = text(self.mtm, number, 12., true, 21.);
        bright.setTextColor(Some(&NSColor::whiteColor()));
        round(&base.view, NUMBER * 0.5, Some(muted));
        round(&accent.view, NUMBER * 0.5, Some(blue));
        base.centered(area, &digit);
        accent.centered(area, &bright);
        base.place(&accent.view, area);
        Badge {
            view: base.view,
            accent: accent.view,
            digits: [digit, bright],
        }
    }

    pub(super) fn fits(&self, max_height: f32) -> bool {
        self.rows.is_empty()
            || self.limit.map_or(self.size.y <= max_height, |limit| {
                limit.to_bits() == max_height.to_bits()
            })
    }

    pub fn rows(mtm: MainThreadMarker, spec: &Spec<'_>, w: f32, max_height: f32) -> Self {
        let title = text(mtm, spec.title, 15., true, w - 66.);
        let header = (height(&title) + 26.).max(52.);
        let body = w - 72.;
        let (items, natural, pad) = measure_rows(mtm, spec, w, header, max_height);
        let total = natural.min(max_height.max(header + 8.));
        let offset = scroll_offset(items[spec.active].frame, natural, total);
        let mut out = Self::new(mtm, vec2(w, total));
        let blue = NSColor::systemBlueColor();
        let muted = NSColor::labelColor().colorWithAlphaComponent(0.09);
        out.active = spec.active;
        out.clipped = natural > total;
        out.limit = (pad < 8.).then_some(max_height);
        let chrome = Self::new(mtm, vec2(w, header));
        let back = rect(12., (header - 27.) * 0.5, 27., 27.);
        chrome.fill(back, 13.5, &muted);
        out.regions.buttons.push((back.expand(5.), Target::Back));
        if let Some(icon) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str("chevron.left"),
            Some(&NSString::from_str(spec.back)),
        ) {
            chrome.image(back.shrink(6.), &icon);
        }
        chrome.place(
            &title,
            rect(
                50.,
                (header - height(&title)) * 0.5,
                w - 60.,
                height(&title),
            ),
        );
        chrome.fill(
            rect(0., header - 0.5, w, 0.5),
            0.,
            &NSColor::separatorColor(),
        );
        out.place(&chrome.view, rect(0., 0., w, header));
        out.header = Some(chrome.view);
        let visible = rect(0., header, w, total - header);
        let list = NSView::initWithFrame(NSView::alloc(mtm), native(total, visible));
        list.setWantsLayer(true);
        // During contraction the panel is still taller than the incoming
        // list. Its mask owns the bottom edge until reflow finishes.
        list.setClipsToBounds(out.clipped);
        list.setAutoresizesSubviews(false);
        out.view.addSubview(&list);
        let selected_rect = items[spec.active].frame.translate(offset);
        let highlight = NSView::initWithFrame(NSView::alloc(mtm), NSRect::default());
        round(&highlight, 9., Some(&blue.colorWithAlphaComponent(0.13)));
        highlight.setFrame(native(total, selected_rect));
        list.addSubview(&highlight);
        out.highlight = Some(highlight);
        for (
            i,
            Instruction {
                label,
                frame,
                text_h,
                proxy,
            },
        ) in items.into_iter().enumerate()
        {
            let r = frame.translate(offset);
            let selected = spec.active == i;
            let mut row = Self::new(mtm, r.size());
            round(&row.view, 9., None);
            if r.intersects(visible) {
                out.regions
                    .buttons
                    .push((r.intersect(visible), Target::Step(i)));
            }
            let (circle, caption) = instruction_frames(body, text_h, pad);
            let badge = out.badge(circle, &(i + 1).to_string(), &muted, &blue);
            badge.accent.setAlphaValue(f64::from(selected));
            row.place(&badge.view, circle);
            row.place(&label, caption);
            if proxy {
                row.add_proxy(spec, rect(41., r.height() - pad - 40., body, 40.));
                out.regions.path = row.regions.path;
                out.proxy = row.proxy;
                out.regions
                    .buttons
                    .extend(row.regions.buttons.into_iter().filter_map(|(hit, button)| {
                        let hit = hit.translate(r.min.to_vec2());
                        hit.intersects(visible)
                            .then(|| (hit.intersect(visible), button))
                    }));
            }
            row.view.setFrame(native(total, r));
            list.addSubview(&row.view);
            out.rows.push(Row {
                key: egui::Id::new(spec.rows[i]),
                rect: r,
                view: row.view,
                label,
                badge,
                start: f32::from(selected),
                origin: None,
                exit_alpha: 1.,
            });
        }
        out
    }

    pub(super) fn is_card(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn card(mtm: MainThreadMarker, image: Option<&NSImage>, size: Vec2) -> Self {
        let out = Self::new(mtm, size);
        if let Some(image) = image {
            out.image(Rect::from_min_size(egui::Pos2::ZERO, size), image);
        }
        out
    }
}

mod transition;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_displays_reveal_the_active_step_below_the_fixed_header() {
        let mut prior = 0.;
        for i in 0..8 {
            let r = rect(10., 60. + i as f32 * 74., 300., 70.);
            let delta = scroll_offset(r, 658., 330.);
            let shown = r.translate(delta);
            assert!(shown.top() >= 52. && shown.bottom() <= 320.);
            assert!(delta.y <= prior);
            prior = delta.y;
            assert_eq!(scroll_offset(r, 658., 658.), Vec2::ZERO);
        }
        assert!(prior < -300.);
    }

    #[test]
    fn the_number_centers_on_the_entire_label_excluding_the_drag_target() {
        for width in [224., 288., 342.] {
            for pad in [3., 8.] {
                for h in [13., 17., 23., 34., 51., 76., 108.] {
                    let (number, text) = instruction_frames(width, h, pad);
                    assert!((number.center().y - text.center().y).abs() < 0.01);
                    assert!(number.max.x < text.min.x);
                    assert!((number.center().x - 19.5).abs() < 0.01);
                    let bottom = pad + h.max(NUMBER);
                    assert!(number.min.y >= pad && number.max.y <= bottom);
                    assert!(text.min.y >= pad && text.max.y <= bottom);
                    let zone = rect(0., 0., width + 52., bottom + pad);
                    for view in [number, text] {
                        let screen = native(zone.height() + 48., view);
                        assert!(
                            (screen.origin.y + screen.size.height * 0.5
                                - 48.
                                - f64::from(zone.height() * 0.5))
                            .abs()
                                < 0.01
                        );
                    }
                }
            }
        }
    }
}
