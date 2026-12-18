use super::{expands, mcp_reason};
use crate::{
    i18n::Locale,
    mcp::{Assignment, Configuration, Connection, DesktopAccess, Operation, Permissions},
    unified::Location,
};
use fs_index::{EntryFlags, EntryId, Metadata, Volume, VolumeId, VolumeIndex};

fn grants(bits: u8) -> Permissions {
    Permissions {
        folder: None,
        content: bits & 1 != 0,
        events: bits & 2 != 0,
        desktop: DesktopAccess {
            show: bits & 4 != 0,
            library: bits & 8 != 0,
            save: bits & 16 != 0,
        },
    }
}

#[test]
fn any_additional_permission_needs_approval_even_if_another_is_removed() {
    for from in 0..32 {
        for to in 0..32 {
            assert_eq!(
                expands(&grants(from), &grants(to), |_| unreachable!()),
                to & !from != 0
            );
        }
    }
}

#[test]
fn narrowing_requires_the_same_live_ancestor_and_volume() -> anyhow::Result<()> {
    let dir = |inode| Metadata {
        inode,
        flags: EntryFlags::IS_DIR,
        ..Metadata::default()
    };
    let mut index = VolumeIndex::new(
        Volume {
            id: VolumeId(0),
            mount: "/Users/me".into(),
            uuid: "test".into(),
            name: "test".into(),
        },
        dir(1),
    )?;
    let a = index.insert(EntryId::ROOT, b"project", dir(2))?;
    let b = index.insert(EntryId::ROOT, b"project-old", dir(3))?;
    let child = index.insert(a, b"src", dir(4))?;
    let folder = |id| Permissions {
        folder: Some(Location::at(&index, id)),
        ..Permissions::default()
    };
    let from = folder(a);
    let subset = folder(child);
    assert!(!expands(&grants(0), &from, |_| unreachable!()));
    assert!(!expands(&from, &from, |_| unreachable!()));
    assert!(!expands(&from, &subset, |_| true));
    assert!(expands(&from, &subset, |_| false));
    assert!(expands(&from, &folder(b), |_| true));
    assert!(expands(&subset, &from, |_| true));
    assert!(expands(&from, &grants(0), |_| true));
    let mut added = subset.clone();
    added.content = true;
    assert!(expands(&from, &added, |_| true));
    let mut different_mount = subset.clone();
    different_mount.folder.as_mut().unwrap().root.uuid = "replacement".into();
    assert!(expands(&from, &different_mount, |_| true));
    let mut replaced = folder(b);
    replaced
        .folder
        .as_mut()
        .unwrap()
        .path
        .clone_from(&from.folder.as_ref().unwrap().path);
    assert!(expands(&from, &replaced, |_| true));
    Ok(())
}

#[test]
fn only_issuing_exporting_rotating_or_expanding_a_grant_prompts() -> anyhow::Result<()> {
    let (grant, _) = Connection::issue(grants(1), Configuration::Json)?;
    for &locale in Locale::ALL {
        let s = locale.strings();
        let reason = |op| mcp_reason(s, &op, |_| unreachable!());
        let draft = || Assignment::from_connection(&grant);
        assert_eq!(reason(Operation::Create(draft())), Some(s.auth_mcp_create));
        assert_eq!(
            reason(Operation::Copy(grant.clone())),
            Some(s.auth_mcp_copy)
        );
        assert_eq!(
            reason(Operation::Replace(grant.clone(), draft())),
            Some(s.auth_mcp_replace)
        );
        let mut edit = draft();
        edit.name = "New client name".into();
        edit.format = Configuration::Codex;
        assert_eq!(reason(Operation::Update(grant.clone(), edit)), None);
        let mut edit = draft();
        edit.access.content = false;
        assert_eq!(reason(Operation::Update(grant.clone(), edit)), None);
        let mut edit = draft();
        edit.access.events = true;
        assert_eq!(
            reason(Operation::Update(grant.clone(), edit)),
            Some(s.auth_mcp_expand)
        );
        for reason in [
            s.auth_mcp_create,
            s.auth_mcp_copy,
            s.auth_mcp_replace,
            s.auth_mcp_expand,
            s.auth_mcp_resume,
            s.auth_share_start,
        ] {
            assert_ne!(reason.trim(), "");
        }
    }
    Ok(())
}
