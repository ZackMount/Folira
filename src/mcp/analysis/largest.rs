use super::{Amount, Detail, Id, Row, Scan, Scope, Volume};
use anyhow::Result;
use fs_index::EntryFlags;

const PROJECT_MARKERS: &[&[u8]] = &[
    b".git",
    b"Cargo.toml",
    b"package.json",
    b"pyproject.toml",
    b"Package.swift",
    b"go.mod",
    b"pom.xml",
    b"CMakeLists.txt",
    b"build.gradle",
    b"build.gradle.kts",
    b"composer.json",
];

fn boundary(v: &Volume, id: Id) -> Option<&'static str> {
    if v.flags(id).contains(EntryFlags::IS_PACKAGE)
        || [
            b".app".as_slice(),
            b".pvm",
            b".macvm",
            b".photoslibrary",
            b".bundle",
            b".vmwarevm",
        ]
        .iter()
        .any(|suffix| v.lower(id).ends_with(suffix))
    {
        return Some("package");
    }
    if v.has_named_child(id, PROJECT_MARKERS, |child| {
        super::evidence::visible(v, child)
    }) {
        return Some("project");
    }
    None
}

pub(super) fn collect(scan: &Scan<'_>, scope: Scope<'_>, rows: &mut Vec<Row>) -> Result<()> {
    let v = scope.volume;
    let depth_limit = scan.args.number("max_depth").unwrap_or(6) as u8;
    let mut stack = vec![(scope.root, 0u8)];
    let mut visited = 0usize;
    while let Some((id, depth)) = stack.pop() {
        scan.cancel.check(0)?;
        let boundary = if depth == 0 {
            None
        } else if depth == depth_limit {
            Some("depth")
        } else {
            boundary(v, id)
        };
        let reason = if let Some(reason) = boundary {
            reason
        } else {
            let tail = stack.len();
            let mut children = 0u64;
            for child in v.children(id) {
                visited += 1;
                if visited.is_multiple_of(4096) {
                    scan.cancel.check(0)?;
                }
                if !v.is_dir(child)
                    || v.flags(child)
                        .intersects(EntryFlags::IS_SYMLINK | EntryFlags::TRASHED)
                {
                    continue;
                }
                let bytes = scan.bytes(v, child);
                if bytes >= scan.minimum {
                    children += bytes;
                    stack.push((child, depth + 1));
                }
            }
            // Choose either this directory or its qualifying children, never both.
            // Keep a file-heavy parent when splitting it would hide most of its size.
            if depth == 0 || children > scan.bytes(v, id) / 2 {
                continue;
            }
            stack.truncate(tail);
            if children == 0 {
                "leaf"
            } else {
                "direct_files"
            }
        };
        rows.push(Row {
            key: Some(scope.key(id)),
            amount: Amount::at(v, id),
            detail: Detail::Folder { depth, reason },
        });
    }
    Ok(())
}

#[test]
fn project_markers_obey_visibility_before_and_after_wide_directory_promotion() -> std::io::Result<()>
{
    use fs_index::{Metadata, Volume as Mount, VolumeId};
    let mut v = Volume::new(
        Mount {
            id: VolumeId(0),
            name: "Test".into(),
            mount: "/".into(),
            uuid: "test".into(),
        },
        Metadata::default(),
    )?;
    let folder = v.insert(
        Id::ROOT,
        b"outer",
        Metadata {
            flags: EntryFlags::IS_DIR,
            ..Metadata::default()
        },
    )?;
    v.insert(
        folder,
        b"package.json",
        Metadata {
            flags: EntryFlags::IS_SYMLINK,
            ..Metadata::default()
        },
    )?;
    let id = v.insert(folder, b"Cargo.toml", Metadata::default())?;
    for n in [0, 180] {
        for i in 0..n {
            v.insert(
                folder,
                format!("sample-{i}").as_bytes(),
                Metadata::default(),
            )?;
        }
        assert_eq!(boundary(&v, folder), Some("project"));
        v.set_trashed_subtree(id, true);
        assert_eq!(boundary(&v, folder), None);
        v.set_trashed_subtree(id, false);
    }
    Ok(())
}
