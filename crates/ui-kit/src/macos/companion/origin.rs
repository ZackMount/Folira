//! The original row stays in the parent viewport's coordinate space.
use super::geometry;
use crate::layers::{Snapshot, snapshot::Pixels};
use egui::{Context, Rect, Vec2};
use objc2::{AnyThread, Message, rc::Retained};
use objc2_app_kit::{NSBitmapImageRep, NSColor, NSDeviceRGBColorSpace, NSImage, NSView, NSWindow};
use objc2_foundation::NSSize;

pub(super) struct Origin {
    owner: Retained<NSWindow>,
    pub local: Rect,
    pub snapshot: Snapshot,
    pub image: Option<Retained<NSImage>>,
    pub revision: u64,
}

impl Origin {
    pub fn new(owner: &NSWindow, local: Rect) -> Self {
        Self {
            owner: owner.retain(),
            local,
            snapshot: Snapshot::default(),
            image: None,
            revision: 0,
        }
    }

    pub fn can_animate(&self) -> bool {
        self.image.is_some()
            && self.snapshot.ready()
            && self.owner.isVisible()
            && !self.owner.isMiniaturized()
    }

    pub fn focus(&self) {
        super::super::activate_immediately(&super::app());
        if self.owner.isMiniaturized() {
            self.owner.deminiaturize(None);
        }
        self.owner.makeKeyAndOrderFront(None);
    }

    pub fn style(&self, plate: &NSView) {
        let surface = self.snapshot.surface;
        let layer = plate.layer().expect("layer-backed card");
        layer.setCornerRadius(f64::from(surface.radius));
        layer.setBackgroundColor(Some(&device_color(surface.fill).CGColor()));
        layer.setBorderColor(Some(&device_color(surface.border.color).CGColor()));
        layer.setBorderWidth(f64::from(surface.border.width));
    }

    pub fn screen_rect(&self, top: f32) -> Rect {
        geometry::home_rect(&self.owner, top, self.local)
    }

    pub fn update(
        &mut self,
        ctx: &Context,
        gpu: &egui_wgpu::RenderState,
        rect: Rect,
        panel: &NSWindow,
    ) -> bool {
        self.local = rect * ctx.zoom_factor();
        if self.snapshot.ready() {
            if self.snapshot.is_clipped() {
                self.image = None;
            }
            return true;
        }
        match self.snapshot.advance(ctx, gpu) {
            Ok(None) => return false,
            Ok(Some(pixels)) => {
                self.image = make_image(&pixels, self.local.size());
                if self.image.is_none() {
                    eprintln!("AppKit could not allocate the source card image");
                }
            }
            Err(error) => {
                eprintln!("Could not render the source card: {error}");
                self.snapshot.cancel();
                self.image = None;
            }
        }
        match_appearance(panel, crate::tokens::palette(ctx).dark);
        self.revision += 1;
        true
    }
}

fn match_appearance(panel: &NSWindow, dark: bool) {
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    };
    // SAFETY: AppKit exports immutable appearance names with static lifetimes.
    let name = unsafe {
        if dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    if let Some(appearance) = NSAppearance::appearanceNamed(name) {
        panel.setAppearance(Some(&appearance));
    }
}

fn device_color(color: egui::Color32) -> Retained<NSColor> {
    let [r, g, b, a] = color
        .to_srgba_unmultiplied()
        .map(|channel| f64::from(channel) / 255.);
    NSColor::colorWithDeviceRed_green_blue_alpha(r, g, b, a)
}

fn make_image(pixels: &Pixels, size: Vec2) -> Option<Retained<NSImage>> {
    let [w, h] = pixels
        .size
        .map(|n| isize::try_from(n).expect("Metal texture dimension fits NSInteger"));
    // SAFETY: Null planes let AppKit own the allocation. The requested format
    // is the renderer's tightly packed, premultiplied RGBA8 in display order.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            w,
            h,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            w * 4,
            32,

        )
    }?;
    let buffer = std::ptr::NonNull::new(rep.bitmapData())?;
    // SAFETY: The new representation owns w * h * 4 writable bytes and
    // has no aliases to the source Vec. AppKit retains it via NSImage below.
    let storage =
        unsafe { std::slice::from_raw_parts_mut(buffer.as_ptr(), (w * h * 4).cast_unsigned()) };
    storage.copy_from_slice(&pixels.rgba);
    let size = NSSize::new(f64::from(size.x), f64::from(size.y));
    rep.setSize(size);
    let image = NSImage::initWithSize(NSImage::alloc(), size);
    image.addRepresentation(&rep);
    Some(image)
}
