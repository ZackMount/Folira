#![forbid(unsafe_code)]

use fs_index::{
    EntryId, GlobalEntryId as Key, Metadata, Volume, VolumeId, VolumeIndex,
    sort::{SortColumn, SortOrder},
};
use fs_query::{
    executor::Generation,
    parser::parse,
    volumes::{Removed, VolumeSearch},
};
use std::collections::HashSet;

type Test = Result<(), Box<dyn std::error::Error>>;

fn volume(id: u16) -> std::io::Result<VolumeIndex> {
    VolumeIndex::new(
        Volume {
            id: VolumeId(id),
            mount: format!("/v{id}").into(),
            uuid: id.to_string(),
            name: id.to_string(),
        },
        Metadata::default(),
    )
}

#[test]
fn retire_merged_rows_matches_a_fresh_compact_order() -> Test {
    let mut volumes = Vec::new();
    for v in 0..5 {
        let mut index = volume(v)?;
        for i in 0..(144 + v * 11) {
            let n = if v == 2 { 3000 + i } else { i * 5 + v };
            index.insert(
                EntryId::ROOT,
                format!("file-{n:05}.rs").as_bytes(),
                Metadata::default(),
            )?;
        }
        volumes.push(index);
    }
    let get = |id: VolumeId| &volumes[usize::from(id.0)];
    let g = Generation::default();
    let mut search = VolumeSearch::default();
    for dir in [SortOrder::Asc, SortOrder::Desc] {
        for q in ["", "file: ext:rs"] {
            let mut rows =
                search.prepare(&volumes, &parse(q)?, SortColumn::Name, dir, &g, g.next())?;
            let archive = rows.clone();
            let original = rows.page(0..rows.len(), get).collect::<Vec<_>>();
            let mut expected = original.clone();
            for id in [2, 0, 3, 1, 4] {
                let vol = VolumeId(id);
                for group in [
                    vec![EntryId(1)],
                    vec![EntryId(1), EntryId(2)],
                    (3..=139).map(EntryId).collect(),
                ] {
                    let set = Removed::new(&group);
                    let old = expected.len();
                    expected.retain(|key| key.volume != vol || !set.contains(key.entry));
                    assert_eq!(rows.remove(vol, &set), expected.len() != old);
                    assert!(!rows.remove(vol, &set));
                    assert_eq!(rows.len(), expected.len());
                    assert!(rows.page(0..usize::MAX, get).eq(expected.iter().copied()));
                    assert_eq!(
                        rows.position(Key {
                            volume: vol,
                            entry: group[0]
                        }),
                        None
                    );
                    for (i, &key) in expected.iter().enumerate().step_by(17) {
                        assert_eq!(rows.position(key), Some(i));
                        assert!(
                            rows.page(i..i + 19, get)
                                .eq(expected.iter().copied().skip(i).take(19))
                        );
                    }
                    let mut actual = HashSet::new();
                    rows.for_each_source(|volume, ids| {
                        actual.extend(ids.iter().map(|&entry| Key { volume, entry }));
                    });
                    assert_eq!(actual, expected.iter().copied().collect());
                }
            }
            assert!(
                archive
                    .page(0..archive.len(), get)
                    .eq(original.iter().copied())
            );
            let all = (0..260).map(EntryId).collect::<Vec<_>>();
            for id in 0..5 {
                assert!(rows.remove(VolumeId(id), &Removed::new(&all)));
            }
            assert!(rows.is_empty());
            assert_eq!(rows.page(0..12, get).count(), 0);
        }
    }
    Ok(())
}

#[test]
fn retired_extension_slots_survive_churn_and_reload_without_aliasing_filters() -> Test {
    let mut index = volume(4)?;
    let fixed = index.insert(EntryId::ROOT, b"README.md", Metadata::default())?;
    let generation = Generation::default();
    let mut search = VolumeSearch::default();
    let query = parse("ext:old")?;
    let mut matches = |v: &VolumeIndex| {
        search
            .prepare(
                [v],
                &query,
                SortColumn::Name,
                SortOrder::Asc,
                &generation,
                generation.next(),
            )
            .map(|rows| rows.len())
    };
    let id = index.insert(EntryId::ROOT, b"original.old", Metadata::default())?;
    assert_eq!(matches(&index)?, 1);
    index.remove(id);
    for i in 0..65_533 {
        let entry = index.insert(
            EntryId::ROOT,
            format!("cache.{i:05}").as_bytes(),
            Metadata::default(),
        )?;
        index.remove(entry);
    }
    let tmp = tempfile::tempdir()?;
    let file = tmp.path().join("churn.idx");
    index.save(&file)?;
    for mut v in [VolumeIndex::load(index.volume.clone(), &file)?, index] {
        let new = v.insert(EntryId::ROOT, b"new.rs", Metadata::default())?;
        assert_eq!(v.extension(v.ext(new)), b"rs");
        assert_eq!(v.extension(v.ext(fixed)), b"md");
        assert_eq!(v.extension_id(b"old"), None);
        assert_eq!(matches(&v)?, 0);
        v.move_entry(new, EntryId::ROOT, b"new.old")?;
        assert_eq!(matches(&v)?, 1);
        assert_eq!(v.extension_stats()[v.ext(new) as usize].files, 1);
        v.save(&file)?;
        let reopened = VolumeIndex::load(v.volume.clone(), &file)?;
        assert_eq!(matches(&reopened)?, 1);
        assert_eq!(reopened.extension(reopened.ext(fixed)), b"md");
    }
    Ok(())
}

fn wide_live_volume() -> std::io::Result<VolumeIndex> {
    let mut v = volume(9)?;
    for i in 1..=u16::MAX {
        v.append_scanned(
            EntryId::ROOT,
            format!("file.{i}").as_bytes(),
            Metadata {
                logical: 4,
                ..Metadata::default()
            },
        )?;
    }
    v.append_scanned(EntryId::ROOT, b"file.ExTrA", Metadata::default())?;
    v.finish_build();
    Ok(v)
}

#[test]
fn full_live_extension_table_preserves_other_files_and_renames_singletons() -> Test {
    let mut v = wide_live_volume()?;
    let first = v.child(EntryId::ROOT, b"file.1").unwrap();
    let other = v.child(EntryId::ROOT, b"file.2").unwrap();
    let high = v.child(EntryId::ROOT, b"file.ExTrA").unwrap();
    assert_eq!(v.ext(high), 65_536);
    let live = v.insert(EntryId::ROOT, b"file.live", Metadata::default())?;
    assert_eq!(v.ext(live), 65_537);
    assert_eq!(v.count(), 65_538);
    let duplicate = v.insert(EntryId::ROOT, b"second.1", Metadata::default())?;
    v.move_entry(first, EntryId::ROOT, b"new.name")?;
    assert_eq!(v.extension(v.ext(duplicate)), b"1");
    assert_eq!(v.extension(v.ext(first)), b"name");
    assert_eq!(v.extension_stats()[v.ext(first) as usize].logical, 4);
    let retired = v.ext(duplicate);
    v.remove(duplicate);
    let reused = v.insert(EntryId::ROOT, b"cache.reused", Metadata::default())?;
    assert_eq!(v.ext(reused), retired);
    assert_eq!(v.extension_id(b"1"), None);
    v.move_entry(high, EntryId::ROOT, b"file.renamed")?;
    assert_eq!(v.extension_id(b"extra"), None);
    assert_eq!(v.extension(v.ext(high)), b"renamed");
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("full.idx");
    v.save(&path)?;
    let loaded = VolumeIndex::load(v.volume.clone(), &path)?;
    for (entry, value) in [
        (other, b"2".as_slice()),
        (first, b"name"),
        (high, b"renamed"),
        (live, b"live"),
        (reused, b"reused"),
    ] {
        assert_eq!(loaded.extension(loaded.ext(entry)), value);
        assert_eq!(
            loaded.extension_stats()[loaded.ext(entry) as usize].files,
            1
        );
    }
    Ok(())
}

#[test]
fn high_extension_queries_and_cross_volume_sort_follow_names_through_recycling() -> Test {
    let mut wide = wide_live_volume()?;
    let mut small = volume(3)?;
    let extra = wide.child(EntryId::ROOT, b"file.ExTrA").unwrap();
    let second = wide.insert(EntryId::ROOT, b"second.swift", Metadata::default())?;
    let foreign = small.insert(EntryId::ROOT, b"third.EXTRA", Metadata::default())?;
    assert_ne!(wide.ext(extra), small.ext(foreign));
    let g = Generation::default();
    let mut search = VolumeSearch::default();
    let query = parse("ext:extra;swift")?;
    let mut matched = |wide: &VolumeIndex, direction| {
        search
            .prepare(
                [wide, &small],
                &query,
                SortColumn::Extension,
                direction,
                &g,
                g.next(),
            )
            .map(|rows| {
                rows.page(0..rows.len(), |id| {
                    if id == wide.volume.id { wide } else { &small }
                })
                .collect::<Vec<_>>()
            })
    };
    let high = Key {
        volume: wide.volume.id,
        entry: extra,
    };
    let low = Key {
        volume: small.volume.id,
        entry: foreign,
    };
    let swift = Key {
        volume: wide.volume.id,
        entry: second,
    };
    for direction in [SortOrder::Asc, SortOrder::Desc] {
        let mut keys = matched(&wide, direction)?;
        assert_eq!(keys.len(), 3);
        if direction == SortOrder::Desc {
            keys.reverse();
        }
        assert_eq!(keys.pop(), Some(swift));
        assert!(keys.contains(&high) && keys.contains(&low));
    }
    wide.move_entry(extra, EntryId::ROOT, b"changed.markdown")?;
    assert_eq!(matched(&wide, SortOrder::Asc)?, [low, swift]);
    wide.move_entry(extra, EntryId::ROOT, b"changed.extra")?;
    assert_eq!(matched(&wide, SortOrder::Asc)?.len(), 3);
    Ok(())
}
