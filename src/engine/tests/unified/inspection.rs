use super::{A, Fixture, Id, Key, Request, Result, SearchState, until};
use crate::{
    engine::IndexedItem,
    unified::{DiskTarget, Unavailable},
};
use fs_index::Metadata;
use fs_macos::{actions::Presence, denials::DenialSource};
use std::io;

#[test]
fn a_prior_scan_denial_does_not_decide_a_live_analysis() -> Result<()> {
    let fx = Fixture::new()?;
    let location = fx.location(A, &["box", "nested", "b.pdf"]);
    let (item, root) = {
        let mut c = fx.engine.catalog.write().unwrap();
        let key = location.resolve(&c).unwrap();
        c.volumes.get_mut(&A).unwrap().coordinator.denials.record(
            fx.root.join("box"),
            &io::ErrorKind::PermissionDenied.into(),
            DenialSource::Scan,
            false,
        );
        assert_eq!(location.resolve(&c), Err(Unavailable::Denied));
        let item = IndexedItem::capture(&c, key).unwrap();
        let root = item.root(&c);
        (item, root)
    };
    assert_eq!(item.target.presence(&root, true)?, Presence::Present);
    let c = fx.engine.catalog.read().unwrap();
    assert!(item.current(&c));
    let v = c.index(A).unwrap();
    let nav = DiskTarget::for_current(&c, item.key, Some(&Request::new(v)));
    assert_eq!(nav.key, item.key);
    assert_eq!(nav.request.expanded.len(), 2);
    assert_eq!(location.resolve(&c), Err(Unavailable::Denied));
    Ok(())
}

#[test]
fn reopening_a_previously_unreadable_directory_recovers_its_subtree_once() -> Result<()> {
    let fx = Fixture::new()?;
    let location = fx.location(A, &["box"]);
    let (item, root, expected) = {
        let mut c = fx.engine.catalog.write().unwrap();
        let key = location.resolve(&c).unwrap();
        let coordinator = &mut c.volumes.get_mut(&A).unwrap().coordinator;
        let v = &mut coordinator.index;
        let expected = v.totals(key.entry);
        for child in v.children(key.entry).collect::<Vec<_>>() {
            v.remove(child);
        }
        assert_eq!(v.logical(key.entry), 0);
        coordinator.denials.record(
            fx.root.join("box"),
            &io::ErrorKind::PermissionDenied.into(),
            DenialSource::Scan,
            false,
        );
        let item = IndexedItem::capture(&c, key).unwrap();
        assert!(item.needs_listing(&c));
        let root = item.root(&c);
        (item, root, expected)
    };
    assert_eq!(item.target.presence(&root, true)?, Presence::Present);
    let ready = fx.engine.recover_directory(item.clone())?;
    ready.recv_timeout(std::time::Duration::from_secs(10))?;
    let mut c = fx.engine.catalog.write().unwrap();
    assert!(item.current(&c));
    assert!(!item.needs_listing(&c));
    let coordinator = &mut c.volumes.get_mut(&A).unwrap().coordinator;
    let v = &coordinator.index;
    assert_eq!(v.totals(item.key.entry), expected);
    let nested = v.child(item.key.entry, b"nested").unwrap();
    assert!(v.child(nested, b"b.pdf").is_some());
    assert_eq!(coordinator.denials.total_events(), 1);
    coordinator.denials.record(
        item.target.path.clone(),
        &io::ErrorKind::PermissionDenied.into(),
        DenialSource::Journal,
        false,
    );
    assert!(item.needs_listing(&c));
    Ok(())
}

#[test]
fn verified_absence_repairs_one_stale_hit_without_waiting_for_an_event() -> Result<()> {
    let fx = Fixture::new()?;
    let (item, root) = {
        let mut c = fx.engine.catalog.write().unwrap();
        let v = &mut c.volumes.get_mut(&A).unwrap().coordinator.index;
        let parent = v.child(Id::ROOT, b"box").unwrap();
        let entry = v.insert(
            parent,
            b"vanished.pdf",
            Metadata {
                inode: 1_700_000,
                logical: 98,
                allocated: 4096,
                created: 100,
                ..Metadata::default()
            },
        )?;
        let item = IndexedItem::capture(&c, Key { volume: A, entry }).unwrap();
        let root = item.root(&c);
        (item, root)
    };
    fx.query(SearchState {
        text: "vanished.pdf".into(),
        ..Default::default()
    })?;
    let epoch = {
        let c = fx.engine.catalog.read().unwrap();
        assert_eq!(c.rows.len(), 1);
        assert_eq!(c.at(0), item.key);
        c.epoch
    };
    assert_eq!(item.target.presence(&root, true)?, Presence::Missing);
    fx.engine.reconcile_item(item.clone())?;
    until(&fx.engine, |c| {
        !item.current(c) && c.epoch > epoch && c.rows.is_empty() && c.result_id().is_some()
    })?;
    let c = fx.engine.catalog.read().unwrap();
    let v = c.index(A).unwrap();
    let parent = v.child(Id::ROOT, b"box").unwrap();
    assert!(v.child(parent, b"a.PDF").is_some());
    assert!(v.child(parent, b"nested").is_some());
    assert!(v.child(parent, b"vanished.pdf").is_none());
    Ok(())
}

#[test]
fn stale_probe_cannot_follow_a_renamed_item_or_reused_slot() -> Result<()> {
    let fx = Fixture::new()?;
    let location = fx.location(A, &["box", ".hidden"]);
    let mut c = fx.engine.catalog.write().unwrap();
    let key = location.resolve(&c).unwrap();
    let item = IndexedItem::capture(&c, key).unwrap();
    let v = &mut c.volumes.get_mut(&A).unwrap().coordinator.index;
    v.move_entry(key.entry, v.parent(key.entry), b"renamed")?;
    assert!(!item.current(&c));
    let v = &mut c.volumes.get_mut(&A).unwrap().coordinator.index;
    let parent = v.parent(key.entry);
    v.remove(key.entry);
    v.insert(
        parent,
        b".hidden",
        Metadata {
            inode: 999_888,
            ..Default::default()
        },
    )?;
    assert!(!item.current(&c));
    Ok(())
}
