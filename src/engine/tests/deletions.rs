use super::{Catalog, Id, Request, Result, VolumeId, rendered};
use crate::{
    browser::Model,
    commands::Panel,
    disk::{Ordering, Projection, TreeSort},
    engine::Loaded,
};
use fs_index::{
    Metadata, VolumeIndex,
    sort::{SortColumn, SortOrder},
};
use std::sync::Arc;
use ui_kit::tokens::{self, Look, Palette};

pub(super) fn check_compacted(catalog: &Catalog, index: &VolumeIndex, old: &Projection) {
    assert_ne!(old.revision, Some(index.revision()));
    assert_eq!(
        old.revision, catalog.disk.revision,
        "full projection was not coalesced"
    );
    assert!(Arc::ptr_eq(&old.blocks, &catalog.disk.blocks));
    assert_eq!(catalog.disk.tree.len(), 2, "deleted tree row left a hole");
    assert_eq!(catalog.rows.len(), 2, "deleted search row left a hole");
    assert!(
        catalog
            .page(0..2)
            .all(|key| { catalog.live(key) && index.name(key.entry) != b"added.gguf" })
    );
    assert!(
        catalog
            .disk
            .extensions
            .iter()
            .all(|&ext| index.extension_stats()[ext as usize].files > 0)
    );
}

const VOL: VolumeId = VolumeId(3);

fn fixture() -> Result<(Catalog, Model)> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let mut coordinator = fs_macos::coordinator::IndexCoordinator::rescan_volume(
        fs_macos::apfs::volume(VOL, &root)?,
        &fs_macos::scanner::ScanProgress::default(),
    )?;
    for i in 1..=5 {
        coordinator.index.insert(
            Id::ROOT,
            format!("item-{i}.rs").as_bytes(),
            Metadata {
                inode: i,
                logical: 10,
                allocated: 4096,
                ..Metadata::default()
            },
        )?;
    }
    coordinator.index.track_removals();
    let mut request = Request::new(&coordinator.index);
    request.tree_sort = TreeSort::Name;
    request.tree_order = SortOrder::Asc;
    request.size = egui::vec2(800., 520.);
    let mut model = Model {
        disk: Some(request),
        ..Model::default()
    };
    model.filter.enabled.insert(VOL);
    let mut catalog = Catalog::default();
    catalog
        .volumes
        .insert(VOL, Loaded::for_test(coordinator, root.join("index")));
    publish(&mut catalog, &model)?;
    Ok((catalog, model))
}

fn publish(c: &mut Catalog, m: &Model) -> Result<()> {
    let index = c.index(VOL).unwrap();
    let generation = fs_query::executor::Generation::default();
    let rows = fs_query::volumes::VolumeSearch::default().prepare(
        [index],
        &fs_query::parser::parse("ext:rs")?,
        SortColumn::Name,
        SortOrder::Asc,
        &generation,
        generation.next(),
    )?;
    let mut disk = Projection::default();
    disk.build(index, m.disk.as_ref().unwrap(), &mut Ordering::default());
    c.rows = rows;
    c.disk = Arc::new(disk);
    c.result_dirty = false;
    c.publication += 1;
    Ok(())
}

fn frame(
    ctx: &egui::Context,
    model: &Model,
    c: &Catalog,
    panel: Panel,
    time: f64,
) -> Vec<(u32, egui::Rect)> {
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new("deletion-test-time"), time);
        d.insert_temp(
            egui::Id::new("deletion-test-rects"),
            Some(Vec::<(u32, egui::Rect)>::new()),
        );
    });
    rendered(ctx, model, Some(c), None, panel, 812.);
    ctx.data(|d| d.get_temp(egui::Id::new("deletion-test-rects")))
        .flatten()
        .unwrap()
}

fn animated_rows(panel: Panel, hz: u32, reduce_motion: bool, delay: f64) -> Result<()> {
    let (mut c, model) = fixture()?;
    let ctx = egui::Context::default();
    let look = Look {
        reduce_motion,
        ..Look::default()
    };
    tokens::apply(&ctx, look, Palette::new(true, look.accent));
    let first = frame(&ctx, &model, &c, panel, 1.);
    let height = first[0].1.height();
    assert!(first.iter().any(|(i, _)| *i == 3));
    let mut before = height;
    let mut published = false;
    c.volumes
        .get_mut(&VOL)
        .unwrap()
        .coordinator
        .index
        .remove(Id(3));
    c.epoch += 1;
    assert!(c.reconcile_rows(VOL));
    for step in 0..=hz / 3 + 2 {
        let t = f64::from(step) / f64::from(hz);
        if t >= delay && !published {
            publish(&mut c, &model)?;
            published = true;
        }
        let rows = frame(&ctx, &model, &c, panel, 1.1 + t);
        assert!(!rows.iter().any(|(i, _)| *i == 3));
        let row = |id| rows.iter().find(|(i, _)| *i == id).unwrap().1;
        let gap = row(4).top() - row(2).bottom();
        assert!(
            gap >= -0.1 && gap <= before + 0.1,
            "{panel:?} {hz}Hz {t}: gap {gap} after {before}"
        );
        if reduce_motion || t > 0.27 {
            assert!(gap.abs() < 0.1);
        }
        before = gap;
    }
    if !published {
        publish(&mut c, &model)?;
    }
    let after = frame(&ctx, &model, &c, panel, 1.11 + delay.max(0.5));
    assert!(
        after
            .windows(2)
            .all(|w| (w[0].1.bottom() - w[1].1.top()).abs() < 0.1)
    );
    Ok(())
}

#[test]
fn deletion_never_reopens_a_slot_while_waiting_for_publication() -> Result<()> {
    for panel in [Panel::Search, Panel::Tree] {
        for hz in [60, 120, 160, 300] {
            animated_rows(panel, hz, false, if hz == 60 { 0.3 } else { 1.5 })?;
        }
        animated_rows(panel, 60, true, 1.5)?;
    }
    Ok(())
}

#[test]
fn consecutive_first_last_and_only_removals_converge_before_republish() -> Result<()> {
    for panel in [Panel::Search, Panel::Tree] {
        let (mut c, model) = fixture()?;
        let ctx = egui::Context::default();
        let look = Look::default();
        tokens::apply(&ctx, look, Palette::new(true, look.accent));
        let mut ids: Vec<u32> = frame(&ctx, &model, &c, panel, 1.)
            .into_iter()
            .map(|r| r.0)
            .collect();
        for (step, id) in [1, 5, 2, 4, 3].into_iter().enumerate() {
            let v = &mut c.volumes.get_mut(&VOL).unwrap().coordinator.index;
            v.remove(Id(id));
            c.epoch += 1;
            assert!(c.reconcile_rows(VOL));
            assert!(!c.reconcile_rows(VOL));
            ids.retain(|i| *i != id);
            let shown = frame(&ctx, &model, &c, panel, 1.1 + step as f64 * 0.03);
            assert_eq!(shown.iter().map(|r| r.0).collect::<Vec<_>>(), ids);
        }
        assert!(c.rows.is_empty() && c.disk.extensions.is_empty());
        assert_eq!(c.disk.tree.len(), 1);
        let settled = frame(&ctx, &model, &c, panel, 1.8);
        publish(&mut c, &model)?;
        assert_eq!(frame(&ctx, &model, &c, panel, 2.7), settled);
    }
    Ok(())
}

#[test]
fn renaming_the_last_extension_updates_the_intermediate_volume_order() -> Result<()> {
    let (mut c, model) = fixture()?;
    let v = &mut c.volumes.get_mut(&VOL).unwrap().coordinator.index;
    v.move_entry(Id(3), Id::ROOT, b"source.swift")?;
    publish(&mut c, &model)?;
    assert_eq!(c.disk.extensions.len(), 2);
    let v = &mut c.volumes.get_mut(&VOL).unwrap().coordinator.index;
    v.move_entry(Id(3), Id::ROOT, b"source.rs")?;
    assert!(c.reconcile_rows(VOL));
    assert_eq!(c.disk.extensions.len(), 1);
    assert_eq!(c.index(VOL).unwrap().extension(c.disk.extensions[0]), b"rs");
    assert_eq!(c.disk.tree.len(), 6);
    Ok(())
}

#[test]
fn creation_date_change_keeps_the_tree_row_but_not_its_old_selection() -> Result<()> {
    let (mut c, mut model) = fixture()?;
    let ctx = egui::Context::default();
    let look = Look::default();
    tokens::apply(&ctx, look, Palette::new(true, look.accent));
    let before = frame(&ctx, &model, &c, Panel::Tree, 1.);
    let old = c.disk.clone();
    let key = c.at(2);
    assert_eq!(key.entry, Id(3));
    model
        .selected
        .select(&c, key, Some(2), egui::Modifiers::NONE);
    let v = &mut c.volumes.get_mut(&VOL).unwrap().coordinator.index;
    let mut meta = v.metadata(key.entry);
    meta.created += 1;
    v.update(key.entry, meta);
    c.epoch += 1;
    c.reconcile_rows(VOL);
    model.selected.retain(&c);
    assert!(!model.selected.contains(key));
    assert_eq!(frame(&ctx, &model, &c, Panel::Tree, 1.1), before);
    let v = c.index(VOL).unwrap();
    assert!(!old.tree[3].0.current(v));
    assert!(c.disk.tree[3].0.current(v));
    assert_eq!(c.at(2), key);
    assert_eq!(old.revision, c.disk.revision);
    assert!(Arc::ptr_eq(&old.blocks, &c.disk.blocks));
    assert!(!c.reconcile_rows(VOL));
    Ok(())
}

#[test]
fn directory_rekey_and_slot_reuse_in_one_batch_preserve_only_survivors() -> Result<()> {
    let (mut c, mut model) = fixture()?;
    let v = &mut c.volumes.get_mut(&VOL).unwrap().coordinator.index;
    let folder = v.insert(
        Id::ROOT,
        b"folder",
        Metadata {
            inode: 11,
            flags: fs_index::EntryFlags::IS_DIR,
            ..Metadata::default()
        },
    )?;
    let child = v.insert(
        folder,
        b"child",
        Metadata {
            inode: 12,
            ..Metadata::default()
        },
    )?;
    let old_folder = crate::disk::Object::new(v, folder);
    model.disk.as_mut().unwrap().expanded.insert(old_folder);
    publish(&mut c, &model)?;
    let previous = c.disk.clone();
    let v = &mut c.volumes.get_mut(&VOL).unwrap().coordinator.index;
    let mut meta = v.metadata(folder);
    meta.modified += 1;
    v.update(folder, meta);
    assert!(!c.reconcile_rows(VOL));
    assert!(Arc::ptr_eq(&previous, &c.disk));
    let v = &mut c.volumes.get_mut(&VOL).unwrap().coordinator.index;
    v.edit_batch(|v| -> std::io::Result<()> {
        meta.inode += 10;
        v.rekey_directory(folder, meta);
        let mut moved = v.metadata(Id(2));
        moved.flags.insert(fs_index::EntryFlags::DATA_DEVICE);
        v.update(Id(2), moved);
        let mut dropped = v.metadata(Id(3));
        dropped.created += 1;
        v.update(Id(3), dropped);
        v.remove(Id(3));
        dropped.inode += 20;
        assert_eq!(v.insert(Id::ROOT, b"new.rs", dropped)?, Id(3));
        Ok(())
    })?;
    assert!(c.reconcile_rows(VOL));
    let v = c.index(VOL).unwrap();
    assert!(!old_folder.current(v));
    assert!(c.disk.tree.iter().all(|(object, _)| object.current(v)));
    let rows = |p: &Projection| {
        p.tree
            .iter()
            .map(|(object, depth)| (object.id, *depth))
            .collect::<Vec<_>>()
    };
    let mut expected = rows(&previous);
    assert!(expected.contains(&(child, 2)));
    expected.retain(|(id, _)| *id != Id(3));
    assert_eq!(rows(&c.disk), expected);
    assert!(c.page(0..c.rows.len()).all(|key| key.entry != Id(3)));
    Ok(())
}
