#![forbid(unsafe_code)]
mod app;
mod browser;
mod commands;
mod disk;
mod engine;
mod i18n;
mod map;
mod native;
mod notifications;
mod panels;
mod preferences;
mod shell;
mod timeline;
mod updater;

pub(crate) const NAME: &str = "Folira";
pub(crate) const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icon/Folira.png");
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(std::ffi::OsStr::new("--deep-io-pipe")) {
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

    let mut viewport = ui_kit::macos::window()
        .with_inner_size([1680., 860.])
        .with_min_inner_size([680., 460.]);
    if let Some(icon) = ui_kit::macos::symbols::icon_data_from_bytes(APP_ICON_PNG, 256) {
        viewport = viewport.with_icon(icon);
    }
    let mut options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        setup.instance_descriptor.backends = wgpu::Backends::METAL;
    }
    eframe::run_native(
        NAME,
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)?))),
    )?;
    Ok(())
}
