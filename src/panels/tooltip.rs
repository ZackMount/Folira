use crate::{
    browser::{Selection, bytes, created_date, date, ext, fraction, grouped, name, path},
    disk::Metric,
    i18n::Strings,
};
use egui::Response;
use fs_index::{EntryFlags as F, EntryId, GlobalEntryId as Key, VolumeIndex as Index};
use std::hash::{DefaultHasher, Hash, Hasher};
use ui_kit::components as c;

#[derive(Clone, Copy)]
pub(super) struct EntryTooltip<'a> {
    pub index: &'a Index,
    pub key: Key,
    pub selected: &'a Selection,
    pub strings: &'static Strings,
    pub metric: Metric,
    /// When hovering a Treemap aggregate ("Smaller items") block, carries its aggregated byte weight.
    pub aggregate_weight: Option<u64>,
}

fn entry_salt(spec: &EntryTooltip<'_>) -> u64 {
    let is_multi = spec.selected.len() > 1 && spec.selected.contains(spec.key);
    let mut h = DefaultHasher::new();
    spec.key.volume.0.hash(&mut h);
    spec.key.entry.0.hash(&mut h);
    spec.aggregate_weight.hash(&mut h);
    is_multi.hash(&mut h);
    if is_multi {
        let s = spec.selected.summary();
        (s.count, s.files, s.dirs, s.logical, s.allocated).hash(&mut h);
    }
    h.finish()
}

fn format_flags(flags: F, in_trash: bool, s: &Strings) -> Option<String> {
    let mut parts = Vec::new();
    for (flag, label) in [
        (F::IS_SYMLINK, s.symlink),
        (F::IS_HIDDEN, s.hidden),
        (F::IS_DATALESS, s.dataless),
        (F::IS_HARDLINK_DUP, s.duplicate),
    ] {
        if flags.contains(flag) {
            parts.push(label);
        }
    }
    if in_trash {
        parts.push(s.trashed);
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn item_subtitle(
    full_path: String,
    title: &str,
    flags: Option<String>,
    aggregate_weight: Option<u64>,
    s: &Strings,
) -> Option<String> {
    let mut lines = Vec::new();
    if full_path != title {
        lines.push(full_path);
    }
    if let Some(flags_line) = flags {
        lines.push(flags_line);
    }
    if let Some(w) = aggregate_weight {
        lines.push(format!("{} · {}", s.remainder, bytes(w)));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn build_multi_card(spec: &EntryTooltip<'_>) -> (String, Option<String>, Vec<(String, String)>) {
    let s = spec.strings;
    let summary = spec.selected.summary();
    let title = format!("{} {}", grouped(summary.count), s.selected);
    let full_path = path(spec.index, spec.key.entry).display().to_string();
    let subtitle = item_subtitle(full_path, &title, None, spec.aggregate_weight, s);
    let mut rows = vec![
        (s.logical.to_owned(), bytes(summary.logical)),
        (s.allocated.to_owned(), bytes(summary.allocated)),
    ];
    let vol_total = spec.metric.bytes(spec.index, EntryId::ROOT);
    if spec.selected.single_volume() == Some(spec.key.volume) && vol_total > 0 {
        let sel_bytes = match spec.metric {
            Metric::Logical => summary.logical,
            Metric::Allocated => summary.allocated,
        };
        rows.push((
            s.disk_share.to_owned(),
            format!("{:.2}%", 100. * fraction(sel_bytes, vol_total)),
        ));
    }
    rows.push((s.files.to_owned(), grouped(summary.files)));
    rows.push((s.folders.to_owned(), grouped(summary.dirs)));
    (title, subtitle, rows)
}

fn build_dir_card(spec: &EntryTooltip<'_>) -> (String, Option<String>, Vec<(String, String)>) {
    let s = spec.strings;
    let id = spec.key.entry;
    let meta = spec.index.metadata(id);
    let totals = spec.index.totals(id);
    let title = name(spec.index, id).into_owned();
    let full_path = path(spec.index, id).display().to_string();
    let subtitle = item_subtitle(
        full_path,
        &title,
        format_flags(meta.flags, crate::browser::is_in_trash(spec.index, id), s),
        spec.aggregate_weight,
        s,
    );
    let mut rows = vec![
        (s.logical.to_owned(), bytes(totals.logical)),
        (s.allocated.to_owned(), bytes(totals.allocated)),
    ];
    let vol_total = spec.metric.bytes(spec.index, EntryId::ROOT);
    if vol_total > 0 {
        let share_bytes = spec
            .aggregate_weight
            .unwrap_or_else(|| spec.metric.bytes(spec.index, id));
        rows.push((
            s.disk_share.to_owned(),
            format!("{:.2}%", 100. * fraction(share_bytes, vol_total)),
        ));
    }
    rows.push((s.files.to_owned(), grouped(totals.files as usize)));
    rows.push((s.folders.to_owned(), grouped(totals.dirs as usize)));
    rows.push((s.created.to_owned(), created_date(meta.created, s)));
    rows.push((s.modified.to_owned(), date(meta.modified)));
    (title, subtitle, rows)
}

fn build_file_card(spec: &EntryTooltip<'_>) -> (String, Option<String>, Vec<(String, String)>) {
    let s = spec.strings;
    let id = spec.key.entry;
    let meta = spec.index.metadata(id);
    let title = name(spec.index, id).into_owned();
    let full_path = path(spec.index, id).display().to_string();
    let subtitle = item_subtitle(
        full_path,
        &title,
        format_flags(meta.flags, crate::browser::is_in_trash(spec.index, id), s),
        None,
        s,
    );
    let mut rows = vec![
        (s.logical.to_owned(), bytes(meta.logical)),
        (s.allocated.to_owned(), bytes(meta.allocated)),
    ];
    let vol_total = spec.metric.bytes(spec.index, EntryId::ROOT);
    if vol_total > 0 {
        rows.push((
            s.disk_share.to_owned(),
            format!(
                "{:.2}%",
                100. * fraction(spec.metric.bytes(spec.index, id), vol_total)
            ),
        ));
    }
    rows.push((
        s.extension.to_owned(),
        ext(spec.index, spec.index.ext(id), s),
    ));
    rows.push((s.created.to_owned(), created_date(meta.created, s)));
    rows.push((s.modified.to_owned(), date(meta.modified)));
    (title, subtitle, rows)
}

pub(super) fn build_entry_card(
    spec: &EntryTooltip<'_>,
) -> (String, Option<String>, Vec<(String, String)>) {
    if spec.selected.len() > 1 && spec.selected.contains(spec.key) {
        build_multi_card(spec)
    } else if spec.index.is_dir(spec.key.entry) {
        build_dir_card(spec)
    } else {
        build_file_card(spec)
    }
}

/// Attach the single unified hover tooltip card (Single File / Directory / Multi-Selection)
/// shared across Search, Disk Tree, and Treemap.
pub(super) fn entry_tooltip(res: Response, spec: EntryTooltip<'_>) -> Response {
    if !res.hovered() || !res.enabled() {
        return res;
    }
    let salt = entry_salt(&spec);
    c::tooltip_card(res, salt, || build_entry_card(&spec))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;
    use fs_index::{EntryFlags, Metadata, Volume, VolumeId};
    use std::path::PathBuf;

    fn sample_index() -> (Index, EntryId, EntryId, EntryId) {
        let vol = Volume {
            id: VolumeId(1),
            mount: PathBuf::from("/"),
            name: "Macintosh HD".into(),
            uuid: "vol-1".into(),
        };
        let dir_meta = |inode, created, modified| Metadata {
            inode,
            logical: 0,
            allocated: 0,
            created,
            modified,
            flags: EntryFlags::IS_DIR,
        };
        let file_meta = |inode, logical, allocated, created, modified, flags| Metadata {
            inode,
            logical,
            allocated,
            created,
            modified,
            flags,
        };
        let mut index = Index::new(vol, dir_meta(1, 1_700_000_000, 1_700_100_000)).unwrap();
        let docs = index
            .insert(
                EntryId::ROOT,
                b"Docs",
                dir_meta(2, 1_700_001_000, 1_700_200_000),
            )
            .unwrap();
        let sub = index
            .insert(docs, b"Nested", dir_meta(3, 1_700_002_000, 1_700_300_000))
            .unwrap();
        let f1 = index
            .insert(
                docs,
                b"report.pdf",
                file_meta(
                    10,
                    2048,
                    4096,
                    1_700_003_000,
                    1_700_400_000,
                    EntryFlags::empty(),
                ),
            )
            .unwrap();
        let f2 = index
            .insert(
                sub,
                b"archive.tar",
                file_meta(
                    11,
                    8192,
                    12_288,
                    1_700_004_000,
                    1_700_500_000,
                    EntryFlags::IS_DATALESS,
                ),
            )
            .unwrap();
        (index, docs, f1, f2)
    }

    #[test]
    fn single_file_and_directory_cards_include_full_metadata() {
        let (index, docs, _f1, f2) = sample_index();
        let vol = VolumeId(1);
        let s = Locale::by_code("zh-CN").expect("zh-CN").strings();
        let empty = Selection::default();

        let (title, sub, rows) = build_entry_card(&EntryTooltip {
            index: &index,
            key: Key {
                volume: vol,
                entry: f2,
            },
            selected: &empty,
            strings: s,
            metric: Metric::Allocated,
            aggregate_weight: None,
        });
        assert_eq!(title, "archive.tar");
        let sub_text = sub.expect("file subtitle");
        assert!(sub_text.contains("/Docs/Nested/archive.tar"));
        assert!(sub_text.contains(s.dataless));
        let keys: Vec<&str> = rows.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                s.logical,
                s.allocated,
                s.disk_share,
                s.extension,
                s.created,
                s.modified
            ]
        );
        assert_eq!(rows[0].1, bytes(8192));
        // Dataless cloud placeholders occupy 0 physical bytes on APFS.
        assert_eq!(rows[1].1, bytes(0));
        assert_eq!(rows[3].1, ".tar");

        let (title, sub, rows) = build_entry_card(&EntryTooltip {
            index: &index,
            key: Key {
                volume: vol,
                entry: docs,
            },
            selected: &empty,
            strings: s,
            metric: Metric::Allocated,
            aggregate_weight: None,
        });
        assert_eq!(title, "Docs");
        assert_eq!(sub.as_deref(), Some("/Docs"));
        let keys: Vec<&str> = rows.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                s.logical,
                s.allocated,
                s.disk_share,
                s.files,
                s.folders,
                s.created,
                s.modified
            ]
        );
        assert_eq!(rows[0].1, bytes(10_240));
        assert_eq!(rows[1].1, bytes(4096));
        assert_eq!(rows[3].1, "2");
        assert_eq!(rows[4].1, "1");
        assert_eq!(rows[5].1, date(1_700_001_000));
        assert_eq!(rows[6].1, date(1_700_200_000));
    }

    #[test]
    fn multi_selection_card_summarizes_deduplicated_totals() {
        let (index, docs, f1, f2) = sample_index();
        let vol = VolumeId(1);
        let s = Locale::by_code("zh-CN").expect("zh-CN").strings();
        let mut sel = Selection::default();
        sel.select_many_for_test(
            &[
                Key {
                    volume: vol,
                    entry: f1,
                },
                Key {
                    volume: vol,
                    entry: f2,
                },
                Key {
                    volume: vol,
                    entry: docs,
                },
            ],
            &index,
        );
        let (title, sub, rows) = build_entry_card(&EntryTooltip {
            index: &index,
            key: Key {
                volume: vol,
                entry: f1,
            },
            selected: &sel,
            strings: s,
            metric: Metric::Allocated,
            aggregate_weight: None,
        });
        assert_eq!(title, format!("3 {}", s.selected));
        assert_eq!(sub.as_deref(), Some("/Docs/report.pdf"));
        let keys: Vec<&str> = rows.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            vec![s.logical, s.allocated, s.disk_share, s.files, s.folders]
        );
        assert_eq!(rows[0].1, bytes(10_240));
        assert_eq!(rows[1].1, bytes(4096));
        assert_eq!(rows[3].1, "2");
        assert_eq!(rows[4].1, "1");

        // Hovering an unselected item while multi-selection is active falls back to that item's own card.
        let (title, _, _) = build_entry_card(&EntryTooltip {
            index: &index,
            key: Key {
                volume: vol,
                entry: EntryId::ROOT,
            },
            selected: &sel,
            strings: s,
            metric: Metric::Allocated,
            aggregate_weight: None,
        });
        assert_eq!(title, "/");
    }
}
