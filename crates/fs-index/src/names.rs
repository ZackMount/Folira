use super::{EntryId, F, FxHashMap, Pod, Totals, VolumeIndex, Zeroable};
use std::io;
#[derive(Clone, Copy, Default, Pod, Zeroable)]
#[repr(C)]
pub(super) struct Span {
    pub offset: u32,
    pub len: u16,
    pub ext: u16,
}
// Uppercase-heavy volumes would otherwise pay for both a hash bucket and
// a span per original spelling. Allocate a page only for slots that need it.
const PAGE: usize = 64;
#[derive(Clone, Default)]
struct OriginalPage {
    used: u64,
    slots: Vec<Span>,
}
impl OriginalPage {
    fn rank(&self, bit: u64) -> usize {
        (self.used & (bit - 1)).count_ones() as usize
    }
}
#[derive(Clone, Default)]
pub(super) struct Originals {
    pages: Vec<Option<Box<OriginalPage>>>,
    count: usize,
}
impl Originals {
    pub fn len(&self) -> usize {
        self.count
    }
    fn get(&self, id: EntryId) -> Option<&Span> {
        let page = self.pages.get(id.i() / PAGE)?.as_ref()?;
        let bit = 1u64 << (id.i() % PAGE);
        (page.used & bit != 0).then(|| &page.slots[page.rank(bit)])
    }
    pub fn insert(&mut self, id: EntryId, span: Span) -> Option<Span> {
        let page = id.i() / PAGE;
        if self.pages.len() <= page {
            self.pages.resize_with(page + 1, || None);
        }
        let page = self.pages[page].get_or_insert_with(Box::default);
        let bit = 1u64 << (id.i() % PAGE);
        let rank = page.rank(bit);
        if page.used & bit != 0 {
            return Some(std::mem::replace(&mut page.slots[rank], span));
        }
        page.slots.insert(rank, span);
        page.used |= bit;
        self.count += 1;
        None
    }
    pub fn insert_sorted(&mut self, id: EntryId, span: Span) {
        let page = id.i() / PAGE;
        if self.pages.len() <= page {
            self.pages.resize_with(page + 1, || None);
        }
        let page = self.pages[page].get_or_insert_with(Box::default);
        let bit = 1u64 << (id.i() % PAGE);
        page.slots.push(span);
        page.used |= bit;
        self.count += 1;
    }
    fn remove(&mut self, id: EntryId) -> Option<Span> {
        let slot = self.pages.get_mut(id.i() / PAGE)?;
        let page = slot.as_mut()?;
        let bit = 1u64 << (id.i() % PAGE);
        if page.used & bit == 0 {
            return None;
        }
        let old = page.slots.remove(page.rank(bit));
        page.used &= !bit;
        self.count -= 1;
        if page.used == 0 {
            *slot = None;
        }
        Some(old)
    }
    pub fn iter(&self) -> impl Iterator<Item = (EntryId, &Span)> {
        self.pages
            .iter()
            .enumerate()
            .filter_map(|(i, page)| Some((i, page.as_ref()?)))
            .flat_map(|(i, page)| {
                let mut bits = page.used;
                page.slots.iter().map(move |span| {
                    let id = i * PAGE + bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    (EntryId(id as u32), span)
                })
            })
    }
    fn values_mut(&mut self) -> impl Iterator<Item = &mut Span> {
        self.pages
            .iter_mut()
            .flatten()
            .flat_map(|page| page.slots.iter_mut())
    }
    fn shrink_to_fit(&mut self) {
        for page in self.pages.iter_mut().flatten() {
            page.slots.shrink_to_fit();
        }
        while self.pages.last().is_some_and(Option::is_none) {
            self.pages.pop();
        }
        self.pages.shrink_to_fit();
    }
}
#[derive(Default)]
pub(super) struct Names {
    external_compaction: bool,
    pub mount: Vec<u8>,
    pub lower: Vec<u8>,
    pub originals: Vec<u8>,
    pub exceptions: Originals,
    pub extensions: Vec<Vec<u8>>,
    pub stats: Vec<Totals>,
    pub ids: FxHashMap<Vec<u8>, u16>,
    scratch: Vec<u8>,
    pub(super) dead_lower: usize,
    dead_originals: usize,
}
fn fold_into(bytes: &[u8], target: &mut Vec<u8>) {
    target.clear();
    if bytes.is_ascii() {
        target.extend_from_slice(bytes);
        target.make_ascii_lowercase();
        return;
    }
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars().flat_map(char::to_lowercase) {
            target.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
        target.extend_from_slice(chunk.invalid());
    }
}
#[must_use]
pub fn fold(bytes: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    fold_into(bytes, &mut v);
    v
}
impl Span {
    pub fn range(self) -> std::ops::Range<usize> {
        let start = self.offset as usize;
        start..start + self.len as usize
    }
}
fn append(arena: &mut Vec<u8>, bytes: &[u8], ext: u16) -> io::Result<Span> {
    let len = u16::try_from(bytes.len()).map_err(io::Error::other)?;
    let offset = u32::try_from(arena.len()).map_err(io::Error::other)?;
    arena.extend_from_slice(bytes);
    Ok(Span { offset, len, ext })
}
impl Names {
    pub(super) fn retire(&mut self, id: EntryId, span: Span) {
        self.dead_lower += usize::from(span.len);
        if let Some(old) = self.exceptions.remove(id) {
            self.dead_originals += usize::from(old.len);
        }
    }
    pub fn original(&self, id: EntryId, span: Span) -> &[u8] {
        self.exceptions
            .get(id)
            .map_or_else(|| &self.lower[span.range()], |s| &self.originals[s.range()])
    }
    pub fn intern(&mut self, key: &[u8]) -> io::Result<u16> {
        if let Some(id) = self.ids.get(key) {
            return Ok(*id);
        }
        let id = u16::try_from(self.extensions.len()).map_err(io::Error::other)?;
        self.extensions.push(key.to_vec());
        self.ids.insert(key.to_vec(), id);
        self.stats.push(Totals::default());
        Ok(id)
    }
    pub fn add(&mut self, n: EntryId, name: &[u8], dir: bool) -> io::Result<Span> {
        if name.is_empty()
            || name.contains(&0)
            || (n != EntryId::ROOT && (name.contains(&b'/') || name == b"." || name == b".."))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid component",
            ));
        }
        fold_into(name, &mut self.scratch);
        u16::try_from(self.scratch.len()).map_err(io::Error::other)?;
        if name != self.scratch {
            u16::try_from(name.len()).map_err(io::Error::other)?;
        }
        let ext = if dir {
            0
        } else if let Some(i) = self
            .scratch
            .iter()
            .rposition(|&b| b == b'.')
            .filter(|&i| i > 0)
        {
            let key = &self.scratch[i + 1..];
            if let Some(id) = self.ids.get(key) {
                *id
            } else {
                let owned = key.to_vec();
                self.intern(&owned)?
            }
        } else {
            0
        };
        let original = if name == self.scratch {
            None
        } else {
            Some(append(&mut self.originals, name, ext)?)
        };
        let span = append(&mut self.lower, &self.scratch, ext)?;
        if let Some(old) = self.exceptions.remove(n) {
            self.dead_originals += usize::from(old.len);
        }
        if let Some(original) = original {
            self.exceptions.insert(n, original);
        }
        Ok(span)
    }
}
impl VolumeIndex {
    #[must_use]
    pub fn lower(&self, n: EntryId) -> &[u8] {
        &self.names.lower[self.c.span[n.i()].range()]
    }
    #[must_use]
    pub fn name(&self, n: EntryId) -> &[u8] {
        self.names.original(n, self.c.span[n.i()])
    }
    #[must_use]
    pub fn ext(&self, n: EntryId) -> u16 {
        self.c.span[n.i()].ext
    }
    #[must_use]
    pub fn extension(&self, id: u16) -> &[u8] {
        &self.names.extensions[id as usize]
    }
    #[must_use]
    pub fn extension_id(&self, key: &[u8]) -> Option<u16> {
        self.names.ids.get(key).copied()
    }
    #[must_use]
    pub fn extension_stats(&self) -> &[Totals] {
        &self.names.stats
    }
    pub(super) fn init_names(&mut self) -> io::Result<()> {
        self.names.mount = fold(self.volume.mount.as_os_str().as_encoded_bytes());
        self.names.intern(b"")?;
        Ok(())
    }
    pub(super) fn set_name_flags(&mut self, n: EntryId, hidden: bool) {
        let mut flags = self.flags(n);
        flags.set(F::IS_HIDDEN, hidden || self.lower(n).starts_with(b"."));
        flags.set(
            F::IS_PACKAGE,
            self.is_dir(n)
                && [
                    b".app".as_slice(),
                    b".framework",
                    b".xcodeproj",
                    b".bundle",
                    b".pkg",
                ]
                .iter()
                .any(|s| self.lower(n).ends_with(s)),
        );
        self.c.flags[n.i()] = flags.bits();
    }
}

impl VolumeIndex {
    #[must_use]
    pub fn name_bytes(&self) -> (usize, usize) {
        (self.names.lower.len(), self.names.originals.len())
    }
    pub(super) fn recount_names(&mut self) -> io::Result<()> {
        let lower: usize = self
            .ids()
            .map(|id| usize::from(self.c.span[id.i()].len))
            .sum();
        let original: usize = self
            .names
            .exceptions
            .iter()
            .map(|(_, s)| usize::from(s.len))
            .sum();
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid arena lengths");
        self.names.dead_lower = self
            .names
            .lower
            .len()
            .checked_sub(lower)
            .ok_or_else(invalid)?;
        self.names.dead_originals = self
            .names
            .originals
            .len()
            .checked_sub(original)
            .ok_or_else(invalid)?;
        self.compact_if_needed();
        Ok(())
    }
    pub(super) fn ensure_name_space(&mut self, len: usize) -> io::Result<()> {
        let room = |names: &Names| {
            u32::try_from(names.lower.len() + len.saturating_mul(3)).is_ok()
                && u32::try_from(names.originals.len() + len).is_ok()
        };
        if !room(&self.names) {
            self.compact_names();
            if !room(&self.names) {
                return Err(io::Error::other("name arena exceeds 32-bit offsets"));
            }
        }
        Ok(())
    }
    fn needs_compaction(&self) -> bool {
        let reclaim = |dead: usize, len: usize| dead >= 4 * 1024 * 1024 && dead >= len / 4;
        reclaim(self.names.dead_lower, self.names.lower.len())
            || reclaim(self.names.dead_originals, self.names.originals.len())
    }
    pub(super) fn compact_if_needed(&mut self) {
        if !self.names.external_compaction && self.batch.is_none() && self.needs_compaction() {
            self.compact_names();
        }
    }
    /// The catalog's single writer builds replacement arenas under a shared lock.
    pub fn defer_compaction(&mut self) {
        self.names.external_compaction = true;
    }
    #[must_use]
    pub fn pending_compaction(&self) -> Option<NameCompaction> {
        self.needs_compaction().then(|| self.repack())
    }
    pub fn compact_names(&mut self) {
        let mut replacement = self.repack();
        self.swap_names(&mut replacement);
    }
    fn repack(&self) -> NameCompaction {
        let names = &self.names;
        let mut spans = self.c.span.clone();
        let mut lower = Vec::with_capacity(names.lower.len() - names.dead_lower);
        for (span, flags) in spans.iter_mut().zip(&self.c.flags) {
            if flags & F::TOMBSTONE.bits() != 0 {
                continue;
            }
            let bytes = &names.lower[span.range()];
            span.offset = lower.len() as u32;
            lower.extend_from_slice(bytes);
        }
        let mut exceptions = names.exceptions.clone();
        let mut originals = Vec::with_capacity(names.originals.len() - names.dead_originals);
        for span in exceptions.values_mut() {
            let bytes = &names.originals[span.range()];
            span.offset = originals.len() as u32;
            originals.extend_from_slice(bytes);
        }
        exceptions.shrink_to_fit();
        NameCompaction {
            revision: self.revision(),
            spans,
            lower,
            originals,
            exceptions,
        }
    }
    /// The caller releases the displaced storage after dropping the catalog lock.
    /// # Panics
    /// A replacement belongs to exactly one index revision.
    pub fn install_compaction(&mut self, mut replacement: NameCompaction) -> impl Sized + use<> {
        assert_eq!(self.revision(), replacement.revision);
        self.swap_names(&mut replacement);
        replacement
    }
    fn swap_names(&mut self, replacement: &mut NameCompaction) {
        std::mem::swap(&mut self.c.span, &mut replacement.spans);
        std::mem::swap(&mut self.names.lower, &mut replacement.lower);
        std::mem::swap(&mut self.names.originals, &mut replacement.originals);
        std::mem::swap(&mut self.names.exceptions, &mut replacement.exceptions);
        self.names.dead_lower = 0;
        self.names.dead_originals = 0;
    }
    pub(super) fn trim(&mut self) {
        let c = &mut self.c;
        c.parent.shrink_to_fit();
        c.next.shrink_to_fit();
        c.span.shrink_to_fit();
        c.flags.shrink_to_fit();
        c.inode.shrink_to_fit();
        for packed in [&mut c.logical, &mut c.created, &mut c.modified] {
            packed.compact.shrink_to_fit();
            packed.wide.shrink_to_fit();
        }
        c.allocated.compact.shrink_to_fit();
        c.allocated.wide.shrink_to_fit();
        self.names.lower.shrink_to_fit();
        self.names.originals.shrink_to_fit();
        self.names.exceptions.shrink_to_fit();
        self.free.shrink_to_fit();
        self.dirs.shrink_to_fit();
        self.inodes
            .shrink_to_fit(|id| super::hash_inode(c.inode[id.i()], c.flags[id.i()]));
    }
}

pub struct NameCompaction {
    revision: (u64, u64),
    spans: Vec<Span>,
    lower: Vec<u8>,
    originals: Vec<u8>,
    exceptions: Originals,
}
