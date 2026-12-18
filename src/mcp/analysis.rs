//! Space reports over the authorized desktop catalog. Keep keys through
//! aggregation and sorting, and only expand paths for the requested page.
mod development;
mod evidence;
mod largest;

use super::{
    index::{self, Index},
    schema::{Args, Tool},
    stats,
};
use crate::{browser, disk::Metric, unified::Amount};
use anyhow::{Result, ensure};
use fs_index::{EntryId as Id, GlobalEntryId as Key, VolumeIndex as Volume};
use fs_query::executor::Generation;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Copy)]
struct Scope<'a> {
    volume: &'a Volume,
    root: Id,
}

impl Scope<'_> {
    fn key(self, entry: Id) -> Key {
        Key {
            volume: self.volume.volume.id,
            entry,
        }
    }

    fn contains(self, other: Self) -> bool {
        let v = self.volume;
        let Ok(relative) = other.volume.volume.mount.strip_prefix(&v.volume.mount) else {
            return false;
        };
        let id = relative
            .iter()
            .try_fold(self.root, |p, name| v.child(p, name.as_encoded_bytes()));
        id.is_some_and(|i| {
            v.is_dir(i)
                && v.volume.uuid == other.volume.volume.uuid
                && v.metadata(i).inode == other.volume.metadata(other.root).inode
        })
    }
}

fn scopes<'a>(index: &'a Index<'_>, args: &Args) -> Result<Vec<Scope<'a>>> {
    if let Some(path) = args.text("folder").map(Path::new).or_else(|| {
        index
            .access
            .folder
            .as_ref()
            .map(crate::unified::Location::display_path)
    }) {
        let key = index.key(
            path.to_str()
                .ok_or_else(|| anyhow::anyhow!("Expected a UTF-8 folder path."))?,
        )?;
        let volume = index.loaded(key.volume)?.index();
        ensure!(
            volume.is_dir(key.entry) && !volume.is_trashed(key.entry),
            "Expected an active indexed folder."
        );
        return Ok(vec![Scope {
            volume,
            root: key.entry,
        }]);
    }
    let mut mounts: Vec<_> = index
        .enabled
        .iter()
        .map(|id| Scope {
            volume: index.catalog.volumes[id].index(),
            root: Id::ROOT,
        })
        .collect();
    mounts.sort_by_key(|s| s.volume.volume.mount.as_os_str().len());
    let mut roots = Vec::<Scope<'_>>::new();
    for mount in mounts {
        if !roots.iter().any(|&root| root.contains(mount)) {
            roots.push(mount);
        }
    }
    Ok(roots)
}

struct Scan<'a> {
    args: &'a Args,
    metric: Metric,
    minimum: u64,
    cancel: &'a Generation,
}

impl Scan<'_> {
    fn bytes(&self, v: &Volume, entry: Id) -> u64 {
        match self.metric {
            Metric::Logical => v.logical(entry),
            Metric::Allocated => v.allocated(entry),
        }
    }
}

struct Row {
    key: Option<Key>,
    amount: Amount,
    detail: Detail,
}
enum Detail {
    Folder {
        depth: u8,
        reason: &'static str,
    },
    Artifact(development::Artifact),
    Group {
        category: Option<&'static str>,
        folders: u64,
    },
}
impl Row {
    fn as_json(&self, index: &Index<'_>) -> Value {
        let mut item = stats::amount(self.amount);
        let lookup = |key: Key| index.catalog.volumes[&key.volume].index();
        match &self.detail {
            Detail::Folder { depth, reason } => {
                let key = self.key.expect("folder");
                item = index::entry(lookup(key), key.entry);
                item["depth"] = (*depth).into();
                item["boundary"] = (*reason).into();
            }
            Detail::Artifact(info) => {
                let key = self.key.expect("artifact");
                item = index::entry(lookup(key), key.entry);
                info.describe(lookup(key), &mut item);
            }
            Detail::Group { category, folders } => {
                item["artifact_folders"] = (*folders).into();
                if let Some(category) = category {
                    item["category"] = (*category).into();
                } else {
                    item["project"] = self
                        .key
                        .map_or(Value::Null, |key| path(lookup(key), key.entry));
                }
            }
        }
        item
    }
}

fn path(v: &Volume, id: Id) -> Value {
    Value::String(browser::path(v, id).to_string_lossy().into_owned())
}

fn snapshot(
    index: &Index<'_>,
    roots: &[Scope<'_>],
    args: &Args,
    tool: Tool,
    cutoff: Option<i64>,
) -> Result<String> {
    let mut h = blake3::Hasher::new();
    h.update(&index.epoch.to_le_bytes());
    h.update(&index.catalog.policy.to_le_bytes());
    h.update(&[u8::from(tool == Tool::Development)]);
    for root in roots {
        let v = root.volume;
        h.update(&v.volume.id.0.to_le_bytes());
        h.update(&root.root.0.to_le_bytes());
        h.update(&v.revision().0.to_le_bytes());
        h.update(&v.revision().1.to_le_bytes());
        h.update(&v.trash_epoch().to_le_bytes());
        let c = &index.catalog.volumes[&v.volume.id].coordinator;
        h.update(&c.denials.revision().to_le_bytes());
    }
    let options: BTreeMap<_, _> = args
        .keys()
        .filter(|k| !matches!(*k, "snapshot" | "offset" | "limit"))
        .map(|k| (k, (args.text(k), args.number(k))))
        .collect();
    h.update(&serde_json::to_vec(&(options, cutoff))?);
    let token = h.finalize().to_hex().to_string();
    ensure!(
        args.text("snapshot").is_none_or(|s| s == token),
        "The analysis changed. Request the first page without a snapshot."
    );
    Ok(token)
}

pub(super) fn run(
    index: &Index<'_>,
    tool: Tool,
    args: &Args,
    cancel: &Generation,
) -> Result<Value> {
    let roots = scopes(index, args)?;
    let metric = if args.text("metric") == Some("logical") {
        Metric::Logical
    } else {
        Metric::Allocated
    };
    let scan = Scan {
        args,
        metric,
        minimum: args.number("min_bytes").unwrap_or(1),
        cancel,
    };
    let cutoff = args.number("inactive_days").map(|days| {
        const DAY: i64 = 86_400;
        (chrono::Utc::now().timestamp().div_euclid(DAY)
            - i64::try_from(days).expect("bounded days"))
            * DAY
    });
    let token = snapshot(index, &roots, args, tool, cutoff)?;
    let mut rows = Vec::new();
    let mut scope_amount = Amount::default();
    for &scope in &roots {
        cancel.check(0)?;
        scope_amount.add(Amount::at(scope.volume, scope.root));
        if tool == Tool::Largest {
            largest::collect(&scan, scope, &mut rows)?;
        } else {
            development::collect(&scan, index, scope, cutoff, &mut rows)?;
        }
    }
    let folders = rows.len();
    let mut covered = Amount::default();
    for row in &rows {
        covered.add(row.amount);
    }
    if let Some(group @ ("category" | "project")) = args.text("group_by") {
        rows = development::group(rows, group);
    }
    let (mut result, range) = stats::page(args, rows.len());
    let compare = |a: &Row, b: &Row| {
        b.amount
            .bytes(metric)
            .cmp(&a.amount.bytes(metric))
            .then_with(|| {
                a.key
                    .map(|k| (k.volume, k.entry))
                    .cmp(&b.key.map(|k| (k.volume, k.entry)))
            })
            .then_with(|| a.detail.category_key().cmp(b.detail.category_key()))
    };
    cancel.check(0)?;
    if !range.is_empty() {
        if range.end < rows.len() {
            rows.select_nth_unstable_by(range.end, compare);
        }
        rows[..range.end].sort_unstable_by(compare);
    }
    cancel.check(0)?;
    result["items"] = Value::Array(range.map(|i| rows[i].as_json(index)).collect());
    result["snapshot"] = token.into();
    result["incomplete"] = index.incomplete.into();
    result["summary"] = json!({"folders":folders,"scope":stats::amount(scope_amount),"covered":stats::amount(covered),
        "other":{"logical_bytes":scope_amount.logical-covered.logical,"allocated_bytes":scope_amount.allocated-covered.allocated}});
    if let Some(before) = cutoff {
        result["inactive_before_unix"] = before.into();
    }
    Ok(result)
}

impl Detail {
    fn category_key(&self) -> &str {
        if let Self::Group {
            category: Some(name),
            ..
        } = self
        {
            name
        } else {
            ""
        }
    }
}
