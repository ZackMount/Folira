#![forbid(unsafe_code)]
use fs_index::{EntryId, VolumeId};
use fs_macos::{
    apfs,
    scanner::{self, ScanProgress},
};
use std::{io, path::Path, time::Instant};
fn main() -> io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or_else(|| io::Error::other("supply directory"))?;
    let v = apfs::volume(VolumeId(0), Path::new(&path))?;
    let start = Instant::now();
    let result = scanner::scan(v, &ScanProgress::default())?;
    let elapsed = start.elapsed();
    let totals = result.index.totals(EntryId::ROOT);
    println!(
        "{totals:?} {elapsed:?} {:.0} entries/s errors={} vanished={} excluded={}",
        f64::from(totals.files + totals.dirs) / elapsed.as_secs_f64(),
        result.errors.len(),
        result.vanished,
        result.excluded
    );
    for (p, e) in result.errors.iter().take(5) {
        eprintln!("{}: {e}", p.display());
    }
    if !result.errors.is_empty() {
        return Err(io::Error::other("partial scan"));
    }
    Ok(())
}
