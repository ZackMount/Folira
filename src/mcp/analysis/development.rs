use super::{
    Amount, Detail, Id, Key, Row, Scan, Scope, Volume,
    evidence::{self, Evidence},
    path,
};
use crate::mcp::index::Index;
use anyhow::Result;
use fs_index::VolumeId;
use fs_query::executor::Generation;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

pub(super) struct Artifact {
    signature: Evidence,
    owner: Option<Id>,
    latest: Option<i64>,
    input: Option<i64>,
}

impl Artifact {
    pub fn describe(&self, v: &Volume, item: &mut Value) {
        item["project"] = self.owner.map_or(Value::Null, |id| path(v, id));
        item["toolchain"] = self.signature.toolchain.into();
        item["category"] = self.signature.category.into();
        item["evidence"] = json!(self.signature.markers);
        item["latest_modified_unix"] = json!(self.latest);
        item["project_input_modified_unix"] = json!(self.input);
    }
}

fn time(v: &Volume, id: Id) -> Option<i64> {
    let value = v.modified(id);
    (value > 0).then_some(value)
}

fn latest(v: &Volume, root: Id, work: &mut Vec<Id>, cancel: &Generation) -> Result<Option<i64>> {
    work.push(root);
    let mut newest = time(v, root);
    while let Some(dir) = work.pop() {
        cancel.check(0)?;
        for (i, id) in v.children(dir).enumerate() {
            if i.is_multiple_of(4096) {
                cancel.check(0)?;
            }
            if evidence::visible(v, id) {
                newest = newest.max(time(v, id));
                if v.is_dir(id) {
                    work.push(id);
                }
            }
        }
    }
    Ok(newest)
}

#[derive(Default)]
struct Project {
    input: Option<i64>,
    complete: Option<bool>,
}

struct Layout {
    project: bool,
    input: Option<i64>,
    signature: Option<Evidence>,
}

fn inspect(
    v: &Volume,
    dir: Id,
    owner: Option<Id>,
    stack: &mut Vec<(Id, Option<Id>)>,
    cancel: &Generation,
    dates: bool,
) -> Result<Layout> {
    let mut project = false;
    let mut input = None;
    let mut signature = None;
    let mut packages = 0;
    let mut bytecode = false;
    let mut node_store = None;
    for (n, id) in v.children(dir).enumerate() {
        if n.is_multiple_of(4096) {
            cancel.check(0)?;
        }
        if !evidence::visible(v, id) {
            continue;
        }
        let name = v.name(id);
        if name == b".git" {
            project = true;
            continue;
        }
        if v.is_dir(id) {
            if name.ends_with(b".xcodeproj") || name.ends_with(b".xcworkspace") {
                project = true;
            }
            if packages < 2
                && *node_store.get_or_insert_with(|| {
                    v.name(dir) == b"node_modules" || evidence::node_store(v, dir)
                })
                && evidence::node_package(v, id)
            {
                packages += 1;
            }
            stack.push((id, owner));
        } else {
            let marker = evidence::manifest(name);
            project |= marker;
            if dates && (marker || evidence::input(v.extension(v.ext(id)), name)) {
                input = input.max(time(v, id));
            }
            bytecode |= name.ends_with(b".pyc");
        }
        if signature.is_none() {
            signature = evidence::identify(v, dir, id, name);
        }
    }
    let signature = if project {
        // In-source builds can contain a complete tool signature beside user inputs.
        None
    } else {
        signature.or_else(|| evidence::contextual(v, dir, owner, packages, bytecode))
    };
    Ok(Layout {
        project,
        input,
        signature,
    })
}

fn matches(scan: &Scan<'_>, v: &Volume, dir: Id, signature: Evidence) -> bool {
    scan.bytes(v, dir) >= scan.minimum
        && scan
            .args
            .text("category")
            .is_none_or(|value| value == signature.category)
        && scan
            .args
            .text("toolchain")
            .is_none_or(|value| value.eq_ignore_ascii_case(signature.toolchain))
        && scan
            .args
            .text("profile")
            .is_none_or(|value| value.as_bytes() == v.name(dir))
}

type Directory = (Id, Option<Id>);
type Candidate = (Id, Evidence, Option<Id>, Option<i64>);

#[derive(Default)]
struct Batch {
    children: Vec<Directory>,
    inputs: Vec<(Id, i64)>,
    candidates: Vec<Candidate>,
    scratch: Vec<Id>,
}

impl Batch {
    fn examine(
        &mut self,
        scan: &Scan<'_>,
        v: &Volume,
        dirs: &[Directory],
        dates: bool,
    ) -> Result<()> {
        for &(dir, parent) in dirs {
            scan.cancel.check(0)?;
            let tail = self.children.len();
            let layout = inspect(v, dir, parent, &mut self.children, scan.cancel, dates)?;
            if let Some(signature) = layout.signature {
                // Never enqueue descendants of a recognized output, even if
                // the output itself was excluded by a query filter.
                self.children.truncate(tail);
                if matches(scan, v, dir, signature) {
                    let newest = if dates {
                        latest(v, dir, &mut self.scratch, scan.cancel)?
                    } else {
                        None
                    };
                    self.candidates.push((dir, signature, parent, newest));
                }
                continue;
            }
            let owner = if layout.project {
                for (_, owner) in &mut self.children[tail..] {
                    *owner = Some(dir);
                }
                Some(dir)
            } else {
                parent
            };
            if let (Some(id), Some(time)) = (owner, layout.input) {
                self.inputs.push((id, time));
            }
        }
        Ok(())
    }
}

pub(super) fn collect(
    scan: &Scan<'_>,
    index: &Index<'_>,
    scope: Scope<'_>,
    cutoff: Option<i64>,
    rows: &mut Vec<Row>,
) -> Result<()> {
    const CHUNK: usize = 64;
    const MAX_BATCHES: usize = 64;
    let v = scope.volume;
    let mut projects = HashMap::<Id, Project>::new();
    // Grouped totals need no timestamp walk unless the query filters by age.
    let dates =
        cutoff.is_some() || !matches!(scan.args.text("group_by"), Some("category" | "project"));
    let mut stack = vec![(scope.root, None)];
    let mut workers = Vec::new();
    // A directory's owner and exclusion boundary must be known before
    // dispatching its children. Small trees stay on the calling thread.
    while !stack.is_empty() {
        let start = stack.len().saturating_sub(MAX_BATCHES * CHUNK);
        let batch = &stack[start..];
        let count = batch.len().div_ceil(CHUNK);
        if workers.len() < count {
            workers.resize_with(count, Batch::default);
        }
        let active = &mut workers[..count];
        if count == 1 {
            active[0].examine(scan, v, batch, dates)?;
        } else {
            active
                .par_iter_mut()
                .zip(batch.par_chunks(CHUNK))
                .try_for_each(|(worker, dirs)| worker.examine(scan, v, dirs, dates))?;
        }
        stack.truncate(start);
        for worker in active {
            stack.append(&mut worker.children);
            for (id, time) in worker.inputs.drain(..) {
                let project = projects.entry(id).or_default();
                project.input = project.input.max(Some(time));
            }
        }
    }
    let candidates = workers.into_iter().flat_map(|worker| worker.candidates);
    let coordinator = &index.loaded(v.volume.id)?.coordinator;
    for (dir, signature, owner, latest) in candidates {
        scan.cancel.check(0)?;
        let project = owner.and_then(|p| projects.get_mut(&p));
        let input = project.as_deref().and_then(|p| p.input);
        if let Some(before) = cutoff {
            let (Some(id), Some(project), Some(newest), Some(source)) =
                (owner, project, latest, input)
            else {
                continue;
            };
            if newest > before
                || source > before
                || !*project
                    .complete
                    .get_or_insert_with(|| coordinator.complete_under(&crate::browser::path(v, id)))
            {
                continue;
            }
        }
        rows.push(Row {
            key: Some(scope.key(dir)),
            amount: Amount::at(v, dir),
            detail: Detail::Artifact(Artifact {
                signature,
                owner,
                latest,
                input,
            }),
        });
    }
    Ok(())
}

type GroupKey = (Option<(VolumeId, Id)>, Option<&'static str>);
pub(super) fn group(rows: Vec<Row>, by: &str) -> Vec<Row> {
    let mut groups = BTreeMap::<GroupKey, (Amount, u64)>::new();
    for row in rows {
        let Detail::Artifact(artifact) = row.detail else {
            unreachable!("artifact group")
        };
        let key = if by == "project" {
            let volume = row.key.expect("folder").volume;
            (artifact.owner.map(|id| (volume, id)), None)
        } else {
            (None, Some(artifact.signature.category))
        };
        let (amount, count) = groups.entry(key).or_default();
        amount.add(row.amount);
        *count += 1;
    }
    groups
        .into_iter()
        .map(|((project, category), (amount, folders))| Row {
            key: project.map(|(volume, entry)| Key { volume, entry }),
            amount,
            detail: Detail::Group { category, folders },
        })
        .collect()
}
