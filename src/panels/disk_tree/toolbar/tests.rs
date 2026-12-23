use super::*;
use crate::{
    app::{events::Monitor, search::Action, sharing::Sharing},
    browser::{Model, Selection},
    disk::Object,
    engine::Loaded,
    i18n::EN,
    unified::{Depth, Location},
};
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput};
use fs_index::{EntryId, GlobalEntryId, VolumeId};
use std::{fs, path::Path};

fn load(catalog: &mut Catalog, volume: VolumeId, root: &Path) -> anyhow::Result<()> {
    let coordinator = fs_macos::coordinator::IndexCoordinator::rescan_volume(
        fs_macos::apfs::volume(volume, root)?,
        &fs_macos::scanner::ScanProgress::default(),
    )?;
    catalog
        .volumes
        .insert(volume, Loaded::for_test(coordinator, root.join("test.idx")));
    Ok(())
}

fn click_search(model: &Model, catalog: &Catalog) -> Scope {
    let ctx = egui::Context::default();
    let look = theme::Look::default();
    theme::apply(&ctx, look, theme::Palette::new(false, look.accent));
    let monitor = Monitor::default();
    let sharing = Sharing::new();
    let view = View {
        catalog: Some(catalog),
        ..View::for_test(model, &sharing, &monitor, &EN)
    };
    let disk = model.disk.as_ref().unwrap();
    let mut ops = vec![];
    let pos = egui::Vec2::splat(theme::BUTTON * 0.5).to_pos2();
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for event in [Event::PointerMoved(pos), button(true), button(false)] {
        let input = RawInput {
            events: vec![event],
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480., 80.))),
            ..Default::default()
        };
        drop(ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        search_actions(ui, &view, catalog, disk, &mut ops);
                    });
                });
        }));
    }
    assert_eq!(ops.len(), 1);
    let Op::Search(action) = ops.pop().unwrap() else {
        panic!("expected a search action")
    };
    let Action::Scope(scope) = *action else {
        panic!("expected a scope change")
    };
    scope
}

#[test]
fn search_inside_uses_the_selected_folder_instead_of_the_tree_root() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let folder = root.join("Users/Studio/Desktop");
    fs::create_dir_all(folder.join("nested"))?;
    fs::write(folder.join("nested/note.txt"), b"test")?;
    fs::write(root.join("note.txt"), b"outside")?;
    let volume = VolumeId(1);
    let mut catalog = Catalog::default();
    load(&mut catalog, volume, &root)?;
    let v = catalog.index(volume).unwrap();
    let users = v.child(EntryId::ROOT, b"Users").unwrap();
    let home = v.child(users, b"Studio").unwrap();
    let desktop = v.child(home, b"Desktop").unwrap();
    let mut model = Model {
        disk: Some(Request::new(v)),
        ..Model::default()
    };
    let key = GlobalEntryId {
        volume,
        entry: desktop,
    };
    model
        .selected
        .select_tree(&catalog, key, Some(3), Modifiers::NONE);
    let scope = click_search(&model, &catalog);
    assert_eq!(
        scope,
        Scope::Folder(Location::at(v, desktop), Depth::Recursive)
    );
    model.filter.enabled.insert(volume);
    model.filter.state.set_scope(scope);
    let resolution = model.filter.resolve(&catalog);
    let [binding] = resolution.bindings.as_slice() else {
        panic!("expected one search domain")
    };
    let generation = fs_query::executor::Generation::default();
    catalog.rows = fs_query::volumes::VolumeSearch::default()
        .prepare_domains(
            [(v, binding.domain)],
            &fs_query::parser::parse("note.txt").unwrap(),
            model.filter.state.sort,
            &generation,
            generation.next(),
        )
        .unwrap();
    assert_eq!(catalog.rows.len(), 1);
    let hit = Location::capture(&catalog, catalog.at(0)).unwrap();
    assert_eq!(hit.display_path(), folder.join("nested/note.txt"));
    Ok(())
}

#[test]
fn disk_search_follows_the_primary_item_only_inside_the_current_tree() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = tmp.path().canonicalize()?;
    let root = base.join("first");
    let other = base.join("second");
    fs::create_dir_all(root.join("Desktop/nested"))?;
    fs::create_dir_all(root.join("Desktop-backup"))?;
    fs::write(root.join("Desktop/nested/note.txt"), b"test")?;
    fs::create_dir_all(other.join("Desktop"))?;
    let mut catalog = Catalog::default();
    let volume = VolumeId(1);
    load(&mut catalog, volume, &root)?;
    load(&mut catalog, VolumeId(2), &other)?;
    let v = catalog.index(volume).unwrap();
    let desktop = v.child(EntryId::ROOT, b"Desktop").unwrap();
    let backup = v.child(EntryId::ROOT, b"Desktop-backup").unwrap();
    let nested = v.child(desktop, b"nested").unwrap();
    let file = v.child(nested, b"note.txt").unwrap();
    let mut disk = Request::new(v);
    let mut selected = Selection::default();
    let key = |entry| GlobalEntryId { volume, entry };
    let in_desktop = Scope::Folder(Location::at(v, desktop), Depth::Recursive);
    let in_nested = Scope::Folder(Location::at(v, nested), Depth::Recursive);
    let other_index = catalog.index(VolumeId(2)).unwrap();
    let foreign = GlobalEntryId {
        volume: VolumeId(2),
        entry: other_index.child(EntryId::ROOT, b"Desktop").unwrap(),
    };
    selected.select(&catalog, foreign, None, Modifiers::NONE);
    assert_eq!(
        Scope::from_disk_selection(&catalog, &disk, &selected),
        Scope::Folder(Location::at(v, EntryId::ROOT), Depth::Recursive)
    );
    disk.root = Object::new(v, desktop);
    selected.clear();
    assert_eq!(
        Scope::from_disk_selection(&catalog, &disk, &selected),
        in_desktop
    );
    selected.select_tree(&catalog, key(backup), None, Modifiers::NONE);
    assert_eq!(
        Scope::from_disk_selection(&catalog, &disk, &selected),
        in_desktop
    );
    selected.select_tree(&catalog, key(desktop), None, Modifiers::NONE);
    selected.select_tree(&catalog, key(nested), None, Modifiers::COMMAND);
    assert_eq!(
        Scope::from_disk_selection(&catalog, &disk, &selected),
        in_nested
    );
    selected.select_tree(&catalog, key(file), None, Modifiers::NONE);
    assert_eq!(
        Scope::from_disk_selection(&catalog, &disk, &selected),
        in_nested
    );
    catalog
        .volumes
        .get_mut(&volume)
        .unwrap()
        .coordinator
        .index
        .remove(file);
    assert_eq!(
        Scope::from_disk_selection(&catalog, &disk, &selected),
        in_desktop
    );
    Ok(())
}
