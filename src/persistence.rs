use std::{
    fs,
    io::{self, Write},
    path::Path,
};

/// Write beside the destination so preferences and saved searches share a single
/// atomic rename on the same volume, including on the first launch.
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().expect("application support directory");
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(TEMP_PREFIX)
        .tempfile_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

pub(crate) const TEMP_PREFIX: &str = ".folira-write-";
