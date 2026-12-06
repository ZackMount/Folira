#![forbid(unsafe_code)]
use fs_index::{Volume, VolumeId, VolumeIndex};
use std::{hint::black_box, path::Path, process::Command, time::Instant};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("supply synthetic snapshot from bench")?;
    let volume = Volume {
        id: VolumeId(1),
        mount: "/bench".into(),
        uuid: "synthetic".into(),
        name: "bench".into(),
    };
    for pass in 1..=10 {
        let start = Instant::now();
        let mut index = VolumeIndex::load(volume.clone(), Path::new(&path))?;
        let load = start.elapsed();
        index.warm_numeric();
        let total = start.elapsed();
        let out = Command::new("/bin/ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()?;
        if !out.status.success() {
            return Err("ps failed".into());
        }
        println!(
            "{pass} load={load:?} ready={total:?} RSS={} KiB",
            std::str::from_utf8(&out.stdout)?.trim()
        );
        black_box(&index);
    }
    Ok(())
}
