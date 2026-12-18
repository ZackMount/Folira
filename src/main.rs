#![forbid(unsafe_code)]
mod app;
mod autostart;
mod browser;
mod commands;
mod disk;
mod engine;
#[path = "../shared/file_types.rs"]
mod file_types;
mod i18n;
mod logging;
mod map;
mod mcp;
mod native;
mod notifications;
mod panels;
mod persistence;
mod preferences;
mod shell;
mod timeline;
pub mod unified;
mod updater;

pub(crate) const NAME: &str = "Folira";
pub(crate) const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icon/Folira.png");
pub(crate) fn brand_texture(ctx: &egui::Context, size: f32) -> Option<egui::TextureHandle> {
    const ICON: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/folira-ui.png"));
    ui_kit::components::image_bytes_texture(ctx, "folira-brand", ICON, size)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "--mcp") {
        mcp::run(args.skip(1))?;
        return Ok(());
    }
    if args.peek().and_then(|v| v.to_str()) == Some("--deep-io-pipe") {
        let _ = args.next();
        let path = args.next().ok_or("missing socket")?;
        let pid = args
            .next()
            .and_then(|v| v.into_string().ok())
            .ok_or("missing desktop PID")?
            .parse()?;
        if args.next().is_some() {
            return Err("unexpected helper arguments".into());
        }
        fs_macos::deep_io::run_helper(std::path::Path::new(&path), pid)?;
        return Ok(());
    }
    let start_hidden = args.any(|arg| arg == "--background");
    let Some(instance) = mcp::claim_desktop(&app::resolve_data_home()?)? else {
        return Ok(());
    };
    if let Some(home) = std::env::var_os("HOME") {
        logging::init(std::path::Path::new(&home));
    }

    let mut viewport = ui_kit::macos::window()
        .with_inner_size([1680., 860.])
        .with_min_inner_size([680., 460.])
        .with_visible(!start_hidden);
    // Packaged `.app` bundles must pass an empty `IconData` so `eframe` skips its default
    // embedded `"e"` icon and lets macOS render `CFBundleIconFile` (`Folira.icns`) natively.
    // Bare dev binaries (`cargo run`) have no `.app` bundle, so supply the PNG explicitly.
    if ui_kit::macos::symbols::is_app_bundle() {
        viewport = viewport.with_icon(egui::IconData::default());
    } else if let Some(icon) = ui_kit::macos::symbols::icon_data_from_bytes(APP_ICON_PNG, 256) {
        viewport = viewport.with_icon(icon);
    }
    let mut options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        dithering: false,
        ..Default::default()
    };
    if start_hidden {
        ui_kit::macos::background_launch(&mut options);
    }
    options.wgpu_options.desired_maximum_frame_latency = Some(2);
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        setup.instance_descriptor.backends = wgpu::Backends::METAL;
        setup.power_preference = wgpu::PowerPreference::LowPower;
        setup.device_descriptor = std::sync::Arc::new(|_| wgpu::DeviceDescriptor {
            label: Some("Folira Metal device"),
            required_limits: wgpu::Limits {
                max_texture_dimension_2d: 8192,
                ..wgpu::Limits::default()
            },
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        });
    }
    let reopen = app::reopen::Reopen::default();
    let request = reopen.clone();
    if let Err(e) = eframe::run_native(
        NAME,
        options,
        Box::new(move |cc| {
            app::App::new(cc, start_hidden, request)
                .map(|a| Box::new(a) as Box<dyn eframe::App>)
                .map_err(|err| {
                    logging::record_error("startup", &err);
                    Box::<dyn std::error::Error + Send + Sync>::from(err)
                })
        }),
    ) {
        logging::record_error_detail("fatal", &format!("eframe exited with error: {e}"));
        return Err(e.into());
    }
    drop(instance);
    reopen.finish()?;
    Ok(())
}
