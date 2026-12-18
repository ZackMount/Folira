//! Keep identity data in the same pasteboard revision as the file URLs. A
//! later paste can outlive both the current index and the app process.
use fs_macos::actions::{PasteSource, Target};
use serde::{Deserialize, Serialize};
use std::{io, path::PathBuf};

#[derive(Serialize, Deserialize)]
struct Identity(u64, u64, i64);

pub(super) fn encode(items: &[&Target]) -> serde_json::Result<String> {
    let records: Vec<_> = items
        .iter()
        .map(|t| Identity(t.device, t.inode, t.created))
        .collect();
    serde_json::to_string(&records)
}

pub(in crate::app) fn sources(
    paths: Vec<PathBuf>,
    marker: Option<&str>,
) -> io::Result<Vec<PasteSource>> {
    let Some(marker) = marker else {
        return Ok(paths.into_iter().map(PasteSource::from).collect());
    };
    let records: Vec<Identity> = serde_json::from_str(marker)?;
    if records.len() != paths.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Cut selection changed",
        ));
    }
    Ok(paths
        .into_iter()
        .zip(records)
        .map(|(path, Identity(device, inode, created))| {
            let identity = Some(Target {
                path: path.clone(),
                device,
                inode,
                created,
            });
            PasteSource { path, identity }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::{macos::fs::MetadataExt as _, unix::fs::MetadataExt as _},
        sync::atomic::AtomicBool,
    };

    #[test]
    fn replacement_between_cut_and_paste_is_never_moved() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let path = root.join("original");
        let dest = root.join("destination");
        fs::create_dir(&dest)?;
        fs::write(&path, "selected")?;
        let meta = fs::symlink_metadata(&path)?;
        let selected = Target {
            path: path.clone(),
            device: meta.dev(),
            inode: meta.ino(),
            created: fs_macos::apfs::normalize_birthtime(meta.st_birthtime()),
        };
        let tag = encode(&[&selected])?;
        let files = sources(vec![path.clone()], Some(&tag))?;
        assert_eq!(files[0].identity.as_ref(), Some(&selected));
        fs::rename(&path, root.join("moved"))?;
        fs::write(&path, "replacement")?;
        let result = fs_macos::actions::paste_sources_into_dir(
            &files,
            &dest,
            true,
            &AtomicBool::new(false),
        )?;
        assert_eq!(result.failed.len(), 1);
        assert_eq!(fs::read_to_string(path)?, "replacement");
        assert!(!dest.join("original").exists());
        Ok(())
    }

    #[test]
    fn ordinary_copies_and_stale_or_incomplete_markers_stay_distinct() -> io::Result<()> {
        let paths = vec![PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b")];
        for bad in ["1", "[]", "[[1,2,3]]", "not a selection"] {
            assert!(sources(paths.clone(), Some(bad)).is_err());
        }
        let copied = sources(paths, None)?;
        assert_eq!(copied.len(), 2);
        assert!(copied.iter().all(|item| item.identity.is_none()));
        Ok(())
    }
}
