use super::{
    index::{Index, entry},
    query::{Results, direction},
    schema::{Args, Tool},
};
use crate::{
    disk::{ExtSort, Metric},
    unified::{self, Amount, Field, Order, Summary, VolumeTotals},
};
use anyhow::Result;
use fs_index::{EntryId, GlobalEntryId as Key};
use fs_query::executor::{Domain, Generation, Search};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

pub(super) fn amount(total: Amount) -> Value {
    json!({"files":total.files, "logical_bytes":total.logical, "allocated_bytes":total.allocated})
}

fn summary(total: Summary) -> Value {
    json!({"matched":total.entries(), "folders":total.directories,
        "direct":amount(total.direct),"covered":amount(total.covered)})
}

pub(super) fn page(args: &Args, total: usize) -> (Value, std::ops::Range<usize>) {
    let start = args.offset();
    let end = (start + args.limit()).min(total);
    let range = start..end;
    (
        json!({"total":total,"offset":start,"returned":range.len(),"next_offset":(end<total).then_some(end)}),
        range,
    )
}

pub(super) fn inspect(index: &Index<'_>, args: &Args) -> Result<Value> {
    let mut unique = HashSet::new();
    let mut keys = Vec::new();
    for path in args.paths("paths").expect("paths") {
        let key = index.key(path)?;
        if unique.insert(key) {
            keys.push(key);
        }
    }
    let mut total = Summary::default();
    let mut items = Vec::with_capacity(keys.len());
    for key in keys {
        let v = index.catalog.volumes[&key.volume].index();
        let id = key.entry;
        let value = Amount::at(v, id);
        if v.is_dir(id) {
            total.directories += 1;
        } else {
            total.direct.add(value);
        }
        let mut parent = v.parent(id);
        while parent != EntryId::NONE
            && !unique.contains(&Key {
                entry: parent,
                ..key
            })
        {
            parent = v.parent(parent);
        }
        if parent == EntryId::NONE {
            total.covered.add(value);
        }
        let mut row = entry(v, id);
        row["inode"] = v.metadata(id).inode.to_string().into();
        row["covered_by_parent"] = Value::Bool(parent != EntryId::NONE);
        items.push(row);
    }
    Ok(json!({"items":items,"summary":summary(total),"incomplete":index.incomplete}))
}

pub(super) fn result_page(
    index: &Index<'_>,
    results: &Results,
    args: &Args,
    tool: Tool,
    cancel: &Generation,
) -> Result<Value> {
    let mut value = {
        let (mut page, range) = page(args, results.rows.len());
        let keys = results
            .rows
            .page(range, |id| index.catalog.volumes[&id].index());
        if tool == Tool::Export && args.text("format") != Some("paths") {
            let mut csv = Vec::new();
            let mut path = Vec::new();
            unified::csv_header(&mut csv, &Field::ALL)?;
            for key in keys {
                cancel.check(0)?;
                let v = index.catalog.volumes[&key.volume].index();
                unified::csv_row(&mut csv, v, key.entry, &Field::ALL, &mut path)?;
            }
            page["csv"] = String::from_utf8(csv)?.into();
        } else {
            let mut items = Vec::with_capacity(args.limit());
            for key in keys {
                cancel.check(0)?;
                let v = index.catalog.volumes[&key.volume].index();
                items.push(if tool == Tool::Export {
                    let path = crate::browser::path(v, key.entry);
                    Value::String(
                        path.into_os_string()
                            .into_string()
                            .map_err(|_| anyhow::anyhow!("Non-UTF-8 path in page."))?,
                    )
                } else {
                    entry(v, key.entry)
                });
            }
            page[if tool == Tool::Export {
                "paths"
            } else {
                "items"
            }] = Value::Array(items);
        }
        page
    };
    value["snapshot"] = results.snapshot.as_str().into();
    value["incomplete"] = results.incomplete.into();
    Ok(value)
}

pub(super) fn aggregate(
    index: &Index<'_>,
    state: &unified::SearchState,
    args: &Args,
    tool: Tool,
    cancel: &Generation,
) -> Result<Value> {
    let scope = index.resolve(state)?;
    let query = super::query::compile(state)?;
    let mut hash = index.fingerprint(state, &scope)?;
    hash.update(b"summary");
    hash.update(args.text("by").unwrap_or("allocated").as_bytes());
    hash.update(args.text("order").unwrap_or("").as_bytes());
    let stamp = super::query::stamp(hash, query.validity(), args.text("snapshot"))?;
    let mut total = Summary::default();
    let mut groups = BTreeMap::new();
    let directories = state.effective_options().directories;
    let all_files = state.text.is_empty()
        && state.expression().is_empty()
        && state.extension.is_none()
        && directories != Some(true);
    for binding in scope.bindings {
        cancel.check(0)?;
        let v = index.catalog.volumes[&binding.volume].index();
        let domain = binding.domain;
        // Volume extension totals and recursive folder sizes are maintained on every filesystem delta.
        let rollup = match domain {
            Domain::Volume if all_files => Some(EntryId::ROOT),
            Domain::Descendants(root) if all_files && tool == Tool::Space => Some(root),
            _ => None,
        };
        if let Some(id) = rollup {
            let direct = Amount::at(v, id);
            total.direct.add(direct);
            total.covered.add(direct);
            if directories.is_none() {
                total.directories +=
                    u64::from(v.totals(id).dirs) + u64::from(domain == Domain::Volume);
            }
            if tool == Tool::Extensions {
                groups.insert(binding.volume, VolumeTotals::whole(v));
            }
            continue;
        }
        let ids = Search::matching_ids(v, domain, &query, cancel, 0)?;
        let mut bins = VolumeTotals::new(v);
        let mut local = Summary::default();
        let covered_by_files = all_files && matches!(domain, Domain::Descendants(_));
        for chunk in ids.chunks(4096) {
            cancel.check(0)?;
            for &id in chunk {
                bins.observe(v, id, &mut local, !covered_by_files);
            }
        }
        if local.directories == 0 || covered_by_files {
            local.covered = local.direct;
        } else {
            for chunk in ids.chunks(4096) {
                cancel.check(0)?;
                for &id in chunk {
                    bins.cover(v, id, &mut local);
                }
            }
        }
        total.direct.add(local.direct);
        total.covered.add(local.covered);
        total.directories += local.directories;
        if tool == Tool::Extensions {
            groups.insert(binding.volume, bins);
        }
    }
    let mut result = if tool == Tool::Space {
        summary(total)
    } else {
        extension_page(index, args, groups, total)
    };
    result["snapshot"] = stamp.into();
    result["incomplete"] = (scope.incomplete || index.incomplete).into();
    Ok(result)
}

fn extension_page(
    index: &Index<'_>,
    args: &Args,
    groups: BTreeMap<fs_index::VolumeId, VolumeTotals>,
    total: Summary,
) -> Value {
    let by = args.text("by").unwrap_or("allocated");
    let order = Order {
        metric: if by == "size" {
            Metric::Logical
        } else {
            Metric::Allocated
        },
        sort: match by {
            "name" => ExtSort::Name,
            "files" => ExtSort::Files,
            _ => ExtSort::Size,
        },
        direction: direction(args, by == "name"),
    };
    let mut merged = BTreeMap::new();
    unified::merge_volumes(&index.catalog, groups, &mut merged);
    let rows = unified::ordered_extensions(merged, order);
    let (mut value, range) = page(args, rows.len());
    value["summary"] = summary(total);
    value["items"] = Value::Array(
        range
            .map(|i| {
                let mut item = amount(rows[i].amount);
                item["extension"] = String::from_utf8_lossy(&rows[i].value).as_ref().into();
                item
            })
            .collect(),
    );
    value
}
