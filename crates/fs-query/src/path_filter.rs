use crate::{
    executor::{Cancelled, Generation, relative_path},
    glob::Glob,
    parser::Target,
};
use fs_index::{EntryId as Id, VolumeIndex as Index};
use memchr::memmem::Finder;
use rayon::prelude::*;

const STATE_MATCH: u8 = 1;
const STATE_PREFIX: u8 = 2;
const BLOCK_SLOTS: usize = 8192;
const BLOCK_2BIT_BYTES: usize = BLOCK_SLOTS / 4;
const BLOCK_1BIT_BYTES: usize = BLOCK_SLOTS / 8;

/// Compact 2-bit per-slot directory state table (~2.4 MB for 9.5M entries).
struct DirStates {
    bits: Vec<u8>,
}

impl DirStates {
    #[inline]
    fn get(&self, id: Id) -> u8 {
        let idx = id.0 as usize;
        (self.bits[idx >> 2] >> ((idx & 3) * 2)) & 3
    }
}

#[inline]
fn set_2bit(chunk: &mut [u8], local: usize, state: u8) {
    let shift = (local & 3) * 2;
    chunk[local >> 2] = (chunk[local >> 2] & !(3 << shift)) | ((state & 3) << shift);
}

#[inline]
fn set_1bit(chunk: &mut [u8], local: usize) {
    chunk[local >> 3] |= 1 << (local & 7);
}

/// Precomputed directory-level matcher for `path:` / `casepath:` substring queries.
/// Evaluates only directory slots in parallel across all cores using per-worker parent
/// path caching, reducing per-file matching to an O(1) lookup.
pub(crate) struct PathDirPlan {
    states: DirStates,
    fold: bool,
    matcher: PathFileMatcher,
}

enum PathFileMatcher {
    /// Needle contains no `/`: non-matching directories only test filename substring.
    NameSubstr(Box<Finder<'static>>),
    /// Needle has last `/` at `L + "/" + R`: `STATE_PREFIX` directories only test `name.starts_with(R)`.
    NamePrefix(Vec<u8>),
}

impl PathDirPlan {
    pub(crate) fn build(
        index: &Index,
        fold: bool,
        needle: &[u8],
        generation: &Generation,
        ticket: u64,
    ) -> Result<Self, Cancelled> {
        let slots = index.slots();
        let mut bits = vec![0u8; slots.div_ceil(4)];
        let finder = Finder::new(needle);
        let slash = needle.iter().rposition(|&b| b == b'/');
        let prefix_with_slash = slash.map(|pos| &needle[..=pos]);
        let target = if fold { Target::Path } else { Target::CasePath };

        bits.par_chunks_mut(BLOCK_2BIT_BYTES)
            .enumerate()
            .try_for_each_init(PathScratch::default, |scratch, (block, out)| {
                generation.check(ticket)?;
                let start = block * BLOCK_SLOTS;
                let end = slots.min(start + BLOCK_SLOTS);
                for i in start..end {
                    let id = Id(i as u32);
                    if !index.live(id) || !index.is_dir(id) {
                        continue;
                    }
                    let Some(path) = scratch.target_bytes(index, id, target, None) else {
                        continue;
                    };
                    if finder.find(path).is_some() {
                        set_2bit(out, i - start, STATE_MATCH);
                    } else if let Some(prefix) = prefix_with_slash
                        && path_with_slash_ends_with(path, prefix)
                    {
                        set_2bit(out, i - start, STATE_PREFIX);
                    }
                }
                Ok(())
            })?;

        let matcher = match slash {
            Some(pos) => PathFileMatcher::NamePrefix(needle[pos + 1..].to_vec()),
            None => PathFileMatcher::NameSubstr(Box::new(finder.into_owned())),
        };
        Ok(Self {
            states: DirStates { bits },
            fold,
            matcher,
        })
    }

    #[inline]
    pub(crate) fn matches(&self, index: &Index, id: Id) -> bool {
        if index.is_dir(id) {
            return self.states.get(id) == STATE_MATCH;
        }
        let parent_state = self.states.get(index.parent(id));
        if parent_state == STATE_MATCH {
            return true;
        }
        match &self.matcher {
            PathFileMatcher::NameSubstr(finder) => {
                let name = if self.fold {
                    index.lower(id)
                } else {
                    index.name(id)
                };
                if !self.fold && !name.is_ascii() {
                    let norm = fs_index::nfc(name);
                    finder.find(&norm).is_some()
                } else {
                    finder.find(name).is_some()
                }
            }
            PathFileMatcher::NamePrefix(suffix) => {
                if parent_state != STATE_PREFIX {
                    return false;
                }
                let name = if self.fold {
                    index.lower(id)
                } else {
                    index.name(id)
                };
                if !self.fold && !name.is_ascii() {
                    let norm = fs_index::nfc(name);
                    norm.starts_with(suffix)
                } else {
                    name.starts_with(suffix)
                }
            }
        }
    }
}

#[inline]
fn path_with_slash_ends_with(path: &[u8], prefix_with_slash: &[u8]) -> bool {
    if path.last() == Some(&b'/') {
        return path.ends_with(prefix_with_slash);
    }
    let prefix = &prefix_with_slash[..prefix_with_slash.len() - 1];
    path.ends_with(prefix)
}

/// Precomputed 1-bit directory hit table for `parent:` queries.
pub(crate) struct ParentDirPlan {
    hits: Vec<u8>,
}

impl ParentDirPlan {
    pub(crate) fn build_text(
        index: &Index,
        needle: &[u8],
        generation: &Generation,
        ticket: u64,
    ) -> Result<Self, Cancelled> {
        let finder = Finder::new(needle);
        Self::build(index, generation, ticket, |buf| finder.find(buf).is_some())
    }

    pub(crate) fn build_glob(
        index: &Index,
        glob: &Glob,
        generation: &Generation,
        ticket: u64,
    ) -> Result<Self, Cancelled> {
        Self::build(index, generation, ticket, |buf| glob.matches_bytes(buf))
    }

    fn build(
        index: &Index,
        generation: &Generation,
        ticket: u64,
        check: impl Fn(&[u8]) -> bool + Sync,
    ) -> Result<Self, Cancelled> {
        let slots = index.slots();
        let mut hits = vec![0u8; slots.div_ceil(8)];

        hits.par_chunks_mut(BLOCK_1BIT_BYTES)
            .enumerate()
            .try_for_each_init(PathScratch::default, |scratch, (block, out)| {
                generation.check(ticket)?;
                let start = block * BLOCK_SLOTS;
                let end = slots.min(start + BLOCK_SLOTS);
                for i in start..end {
                    let id = Id(i as u32);
                    if !index.live(id) || !index.is_dir(id) {
                        continue;
                    }
                    if let Some(path) = scratch.target_bytes(index, id, Target::Path, None)
                        && check(path)
                    {
                        set_1bit(out, i - start);
                    }
                }
                Ok(())
            })?;

        Ok(Self { hits })
    }

    #[inline]
    pub(crate) fn matches(&self, index: &Index, id: Id) -> bool {
        if id == Id::ROOT {
            return false;
        }
        let idx = index.parent(id).0 as usize;
        (self.hits[idx >> 3] >> (idx & 7)) & 1 != 0
    }
}

/// Per-worker 1-slot parent path cache for fallback path/glob evaluation.
/// Sibling entries are largely contiguous in `VolumeIndex`, eliminating most `parent` climbs.
pub(crate) struct PathScratch<'r> {
    patterns: Vec<(&'r regex::bytes::Regex, regex::bytes::Regex)>,
    buf: Vec<u8>,
    nfc_buf: Vec<u8>,
    cached_parent: Id,
    cached_fold: bool,
    cached_root: Option<Id>,
    parent_len: usize,
    needs_sep: bool,
}

impl Default for PathScratch<'_> {
    fn default() -> Self {
        Self {
            patterns: Vec::new(),
            buf: Vec::with_capacity(256),
            nfc_buf: Vec::new(),
            cached_parent: Id::NONE,
            cached_fold: true,
            cached_root: None,
            parent_len: 0,
            needs_sep: false,
        }
    }
}

impl<'r> PathScratch<'r> {
    // Regex clones share compiled code but give each Rayon task its own search cache.
    pub(crate) fn regex(&mut self, re: &'r regex::bytes::Regex) -> &regex::bytes::Regex {
        let i = self
            .patterns
            .iter()
            .position(|(source, _)| std::ptr::eq(*source, re))
            .unwrap_or_else(|| {
                self.patterns.push((re, re.clone()));
                self.patterns.len() - 1
            });
        &self.patterns[i].1
    }

    pub(crate) fn target_bytes<'a>(
        &'a mut self,
        index: &'a Index,
        id: Id,
        target: Target,
        root: Option<Id>,
    ) -> Option<&'a [u8]> {
        Some(match target {
            Target::Name | Target::FuzzyName | Target::TypoName | Target::FuzzyTypoName => {
                index.lower(id)
            }
            Target::Case => {
                let raw = index.name(id);
                if raw.is_ascii() {
                    raw
                } else {
                    fs_index::nfc_into(raw, &mut self.nfc_buf);
                    self.nfc_buf.as_slice()
                }
            }
            Target::Path | Target::CasePath | Target::Parent => {
                let fold = target != Target::CasePath;
                if target == Target::Parent {
                    if id == Id::ROOT {
                        return None;
                    }
                    let parent = index.parent(id);
                    self.load_parent(index, parent, fold, root);
                    return Some(&self.buf[..self.parent_len]);
                }
                if id == root.unwrap_or(Id::ROOT) {
                    self.cached_parent = Id::NONE;
                    if let Some(r) = root {
                        relative_path(index, r, id, fold, &mut self.buf);
                    } else {
                        index.write_path(id, fold, &mut self.buf);
                    }
                    if !fold && !self.buf.is_ascii() {
                        fs_index::nfc_into(&self.buf, &mut self.nfc_buf);
                        return Some(self.nfc_buf.as_slice());
                    }
                    return Some(self.buf.as_slice());
                }
                let parent = index.parent(id);
                self.load_parent(index, parent, fold, root);
                self.buf.truncate(self.parent_len);
                if self.needs_sep {
                    self.buf.push(b'/');
                }
                self.buf.extend_from_slice(if fold {
                    index.lower(id)
                } else {
                    index.name(id)
                });
                if !fold && !self.buf.is_ascii() {
                    fs_index::nfc_into(&self.buf, &mut self.nfc_buf);
                    self.nfc_buf.as_slice()
                } else {
                    self.buf.as_slice()
                }
            }
        })
    }

    fn load_parent(&mut self, index: &Index, parent: Id, fold: bool, root: Option<Id>) {
        if self.cached_parent == parent && self.cached_fold == fold && self.cached_root == root {
            return;
        }
        if let Some(r) = root {
            relative_path(index, r, parent, fold, &mut self.buf);
        } else {
            index.write_path(parent, fold, &mut self.buf);
        }
        self.cached_parent = parent;
        self.cached_fold = fold;
        self.cached_root = root;
        self.parent_len = self.buf.len();
        self.needs_sep = self.buf.last() != Some(&b'/');
    }
}
