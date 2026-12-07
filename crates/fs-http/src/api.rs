use crate::{
    BAD, BUSY, INTERNAL, Result, SharedRoot,
    access::{SafePath, component, resolve_allowed_path, visible},
    log::Meter,
    server::StateData,
};
use axum::{
    Extension, Json,
    extract::{Query, State},
};
use fs_index::{
    EntryFlags, EntryId, VolumeIndex,
    sort::{SortColumn as Col, SortOrder as Order},
};
use fs_query::{
    executor::{Generation, relative_path, subtree},
    parser,
};
use serde::{Deserialize, Serialize};
use std::{
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    sync::Arc,
};
#[derive(Deserialize)]
pub(crate) struct Target {
    pub root: u32,
    #[serde(default)]
    pub path: String,
}
impl Target {
    pub fn open(&self, s: &StateData, m: &Meter) -> Result<SafePath> {
        let root = s.root(self.root)?;
        let p = resolve_allowed_path(root, &self.path)?;
        m.path(format!("{}/{}", root.alias, p.relative));
        Ok(p)
    }
}
#[derive(Serialize)]
pub struct Item {
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: i64,
}
impl From<SafePath> for Item {
    fn from(p: SafePath) -> Self {
        Self {
            path: p.relative,
            is_dir: p.meta.is_dir(),
            size: p.meta.len(),
            modified: p.meta.mtime(),
        }
    }
}
#[derive(Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Sort {
    #[default]
    Name,
    SizeDesc,
    ModifiedDesc,
}
impl Sort {
    fn keys(self) -> (Col, Order) {
        match self {
            Self::Name => (Col::Name, Order::Asc),
            Self::SizeDesc => (Col::LogicalSize, Order::Desc),
            Self::ModifiedDesc => (Col::Modified, Order::Desc),
        }
    }
}
#[derive(Deserialize)]
pub struct SearchRequest {
    root: u32,
    #[serde(default)]
    q: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    sort: Sort,
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
    #[serde(skip)]
    generation: Arc<Generation>,
}
impl SearchRequest {
    fn limit(&self) -> Result<usize> {
        let n = self.limit.unwrap_or(200);
        if !(1..=500).contains(&n) || self.q.len() > 1024 {
            return Err(BAD);
        }
        Ok(n)
    }
}
pub(crate) async fn roots(State(s): State<StateData>) -> Json<Vec<serde_json::Value>> {
    Json(
        s.roots
            .iter()
            .map(|r| {
                serde_json::json!({
                    "id":r.id,
                    "alias":r.alias,
                    "allow_upload":r.allow_upload && s.upload,
                    "max_bytes":s.cap
                })
            })
            .collect(),
    )
}
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(|e| {
        eprintln!("HTTP worker: {e}");
        INTERNAL
    })?
}
pub(crate) async fn browse(
    State(s): State<StateData>,
    Extension(m): Extension<Meter>,
    Query(q): Query<SearchRequest>,
) -> Result<Json<Vec<Item>>> {
    let n = q.limit()?;
    let permit = s.jobs.clone().try_acquire_owned().map_err(|_| BUSY)?;
    blocking(move || {
        let _permit = permit;
        let dir = Target {
            root: q.root,
            path: q.path,
        }
        .open(&s, &m)?;
        let compare = |a: &Item, b: &Item| {
            match q.sort {
                Sort::Name => a.path.cmp(&b.path),
                Sort::SizeDesc => b.size.cmp(&a.size),
                Sort::ModifiedDesc => b.modified.cmp(&a.modified),
            }
            .then_with(|| a.path.cmp(&b.path))
        };
        let keep = q.offset.checked_add(n).ok_or(BAD)?;
        let mut rows = vec![];
        for name in dir.children()? {
            let name = name?;
            // Discard later pages in batches without materializing a whole wide directory.
            if rows.len() == keep.saturating_mul(2) {
                rows.select_nth_unstable_by(keep, compare);
                rows.truncate(keep);
            }
            if let Some(stat) = visible(dir.stat(&name))?.flatten() {
                rows.push(Item {
                    path: name,
                    is_dir: rustix::fs::FileType::from_raw_mode(stat.st_mode)
                        == rustix::fs::FileType::Directory,
                    size: stat.st_size.cast_unsigned(),
                    modified: stat.st_mtime,
                });
            }
        }
        rows.sort_unstable_by(compare);
        Ok(Json(
            rows.into_iter()
                .skip(q.offset)
                .take(n)
                .map(|mut item| {
                    item.path = dir.relative_child(&item.path);
                    item
                })
                .collect(),
        ))
    })
    .await
}
struct Cancel(Arc<Generation>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.next();
    }
}
pub(crate) async fn search(
    State(s): State<StateData>,
    Extension(m): Extension<Meter>,
    Query(q): Query<SearchRequest>,
) -> Result<Json<Vec<Item>>> {
    let permit = s.jobs.clone().try_acquire_owned().map_err(|_| BUSY)?;
    let _cancel = Cancel(q.generation.clone());
    blocking(move || {
        let _permit = permit;
        let root = s.root(q.root)?;
        m.path(format!("{}/…", root.alias));
        (s.lookup)(root, &q).map(Json)
    })
    .await
}
pub struct SearchPage {
    base_inode: u64,
    revision: (u64, u64),
    hits: Vec<(String, u64)>,
}

/// # Errors
/// Rejects invalid queries and paths outside the selected indexed volume.
pub fn search_candidates(
    index: &VolumeIndex,
    root: &SharedRoot,
    q: &SearchRequest,
    offset: usize,
) -> Result<SearchPage> {
    let prefix = offset.saturating_add(q.limit()? + 32);
    let query = parser::parse(&q.q).map_err(|_| BAD)?;
    let mut base = EntryId::ROOT;
    for name in root
        .path()
        .strip_prefix(&index.volume.mount)
        .map_err(|_| BUSY)?
    {
        base = index.child(base, name.as_bytes()).ok_or(BUSY)?;
    }
    let (col, order) = q.sort.keys();
    let ids = subtree(
        index,
        base,
        &query,
        (col, order),
        &q.generation,
        |id| {
            !index.flags(id).contains(EntryFlags::IS_SYMLINK)
                && std::str::from_utf8(index.name(id)).is_ok_and(component)
        },
        prefix,
    )
    .map_err(|_| BUSY)?;
    let mut buf = vec![];
    let hits = ids
        .into_iter()
        .skip(offset)
        .map(|id| {
            relative_path(index, base, id, false, &mut buf);
            let path = std::str::from_utf8(&buf[1..]).map_err(|_| INTERNAL)?;
            Ok((path.to_owned(), index.metadata(id).inode))
        })
        .collect::<Result<_>>()?;
    Ok(SearchPage {
        base_inode: index.metadata(base).inode,
        revision: index.revision(),
        hits,
    })
}

/// # Errors
/// Reports a changed shared root, stale continuation or filesystem errors.
pub fn finish_search(
    root: &SharedRoot,
    q: &SearchRequest,
    mut candidates: impl FnMut(usize) -> Result<SearchPage>,
) -> Result<Vec<Item>> {
    let limit = q.limit()?;
    let mut rows = Vec::with_capacity(limit);
    let mut offset = q.offset;
    let mut revision = None;
    loop {
        q.generation.check(0).map_err(|_| BUSY)?;
        let page = candidates(offset)?;
        if let Some(revision) = revision {
            if revision != page.revision {
                return Err(BUSY);
            }
        } else {
            if resolve_allowed_path(root, "")?.meta.ino() != page.base_inode {
                return Err(BUSY);
            }
            revision = Some(page.revision);
        }
        let end = page.hits.len() < limit + 32;
        offset = offset.saturating_add(page.hits.len());
        for (path, inode) in page.hits {
            q.generation.check(0).map_err(|_| BUSY)?;
            if let Some(p) = visible(resolve_allowed_path(root, &path))?
                && p.meta.ino() == inode
            {
                rows.push(p.into());
                if rows.len() == limit {
                    return Ok(rows);
                }
            }
        }
        if end {
            return Ok(rows);
        }
    }
}

/// # Errors
/// Reports unavailable indexes, invalid queries and filesystem failures.
pub fn search_index(
    index: &VolumeIndex,
    root: &SharedRoot,
    q: &SearchRequest,
) -> Result<Vec<Item>> {
    finish_search(root, q, |offset| search_candidates(index, root, q, offset))
}
