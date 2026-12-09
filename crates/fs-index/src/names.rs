use super::{EntryId, F, FxHashMap, Pod, Totals, VolumeIndex, Zeroable, fold, fold_into};
use std::io;
#[derive(Clone, Copy, Default, Pod, Zeroable)]
#[repr(C)]
pub(super) struct Span {
    pub offset: u32,
    pub len: u16,
    pub ext: u16,
}
// Each page uses rank within a bitmap to find its packed span, with storage
// coming from size-class slabs. Promotion frees a slot for another page.
const PAGE: usize = 64;
#[derive(Clone, Copy, Default)]
struct OriginalPage {
    used: u64,
    slot: u32,
    class: u8,
}
impl OriginalPage {
    fn rank(self, bit: u64) -> usize {
        (self.used & (bit - 1)).count_ones() as usize
    }
    fn start(self) -> usize {
        (self.slot as usize) << self.class
    }
}
#[derive(Clone, Default)]
struct Slab {
    spans: Vec<Span>,
    free: Vec<u32>,
}
impl Slab {
    fn take(&mut self, class: usize) -> u32 {
        if let Some(slot) = self.free.pop() {
            return slot;
        }
        let slot = self.spans.len() >> class;
        self.spans
            .resize(self.spans.len() + (1 << class), Span::default());
        slot as u32
    }
}
#[derive(Clone, Default)]
pub(super) struct Originals {
    pages: Vec<OriginalPage>,
    slabs: [Slab; 7],
    count: usize,
}
impl Originals {
    fn get(&self, id: EntryId) -> Option<&Span> {
        let page = *self.pages.get(id.i() / PAGE)?;
        let bit = 1 << (id.i() % PAGE);
        (page.used & bit != 0)
            .then(|| &self.slabs[page.class as usize].spans[page.start() + page.rank(bit)])
    }
    pub fn insert(&mut self, id: EntryId, span: Span) -> Option<Span> {
        let i = id.i() / PAGE;
        if self.pages.len() <= i {
            self.pages.resize(i + 1, OriginalPage::default());
        }
        let page = &mut self.pages[i];
        let bit = 1 << (id.i() % PAGE);
        let rank = page.rank(bit);
        let count = page.used.count_ones() as usize;
        let start = page.start();
        let class = page.class as usize;
        if page.used & bit != 0 {
            return Some(std::mem::replace(
                &mut self.slabs[class].spans[start + rank],
                span,
            ));
        }
        if count == 0 {
            page.slot = self.slabs[0].take(0);
        } else if count == 1 << class {
            let (small, large) = self.slabs.split_at_mut(class + 1);
            let old = &mut small[class];
            let new = &mut large[0];
            let slot = new.take(class + 1);
            let dest = (slot as usize) << (class + 1);
            new.spans[dest..dest + count].copy_from_slice(&old.spans[start..start + count]);
            old.free.push(page.slot);
            page.slot = slot;
            page.class += 1;
        }
        let start = page.start();
        let spans = &mut self.slabs[page.class as usize].spans;
        spans.copy_within(start + rank..start + count, start + rank + 1);
        spans[start + rank] = span;
        page.used |= bit;
        self.count += 1;
        None
    }
    /// Bulk-build `Originals` from `(EntryId, Span)` pairs arriving in strictly ascending
    /// `EntryId` order. Allocates the exact final slab size class once per 64-slot page with
    /// zero intermediate slab promotions or free-list fragmentation.
    pub fn build_sorted<I>(&mut self, total_slots: usize, items: I)
    where
        I: IntoIterator<Item = (EntryId, Span)>,
    {
        self.pages.clear();
        for slab in &mut self.slabs {
            slab.spans.clear();
            slab.free.clear();
        }
        self.count = 0;
        let num_pages = total_slots.div_ceil(PAGE);
        self.pages.resize(num_pages, OriginalPage::default());

        let mut cur_page = usize::MAX;
        let mut used = 0u64;
        let mut buf = [Span::default(); PAGE];
        let mut len = 0usize;

        let flush = |pages: &mut [OriginalPage],
                     slabs: &mut [Slab; 7],
                     total_count: &mut usize,
                     page_idx: usize,
                     used_bits: u64,
                     spans_buf: &[Span; PAGE],
                     n: usize| {
            if n == 0 {
                return;
            }
            let class = n.next_power_of_two().trailing_zeros() as usize;
            let slot = slabs[class].take(class);
            let start = (slot as usize) << class;
            slabs[class].spans[start..start + n].copy_from_slice(&spans_buf[..n]);
            pages[page_idx] = OriginalPage {
                used: used_bits,
                slot,
                class: class as u8,
            };
            *total_count += n;
        };

        for (id, span) in items {
            let p = id.i() / PAGE;
            if p != cur_page {
                if cur_page != usize::MAX {
                    flush(
                        &mut self.pages,
                        &mut self.slabs,
                        &mut self.count,
                        cur_page,
                        used,
                        &buf,
                        len,
                    );
                }
                cur_page = p;
                used = 0;
                len = 0;
            }
            used |= 1u64 << (id.i() % PAGE);
            buf[len] = span;
            len += 1;
        }
        if cur_page != usize::MAX {
            flush(
                &mut self.pages,
                &mut self.slabs,
                &mut self.count,
                cur_page,
                used,
                &buf,
                len,
            );
        }
    }
    fn remove(&mut self, id: EntryId) -> Option<Span> {
        let page = self.pages.get_mut(id.i() / PAGE)?;
        let bit = 1 << (id.i() % PAGE);
        if page.used & bit == 0 {
            return None;
        }
        let start = page.start();
        let count = page.used.count_ones() as usize;
        let rank = page.rank(bit);
        let slab = &mut self.slabs[page.class as usize];
        let old = slab.spans[start + rank];
        slab.spans
            .copy_within(start + rank + 1..start + count, start + rank);
        page.used &= !bit;
        self.count -= 1;
        if page.used == 0 {
            slab.free.push(page.slot);
            *page = OriginalPage::default();
        }
        Some(old)
    }
    pub fn iter(&self) -> impl Iterator<Item = (EntryId, &Span)> {
        self.pages
            .iter()
            .enumerate()
            .filter(|(_, p)| p.used != 0)
            .flat_map(|(i, page)| {
                let mut bits = page.used;
                let start = page.start();
                self.slabs[page.class as usize].spans[start..start + bits.count_ones() as usize]
                    .iter()
                    .map(move |span| {
                        let id = i * PAGE + bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        (EntryId(id as u32), span)
                    })
            })
    }
    fn shrink_to_fit(&mut self) {
        let mut packed = Self::default();
        for (id, span) in self.iter() {
            packed.insert(id, *span);
        }
        for slab in &mut packed.slabs {
            slab.spans.shrink_to_fit();
            slab.free.shrink_to_fit();
        }
        packed.pages.shrink_to_fit();
        *self = packed;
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
    fn compaction_parts(&self) -> (bool, bool) {
        let reclaim = |dead: usize, len: usize| dead >= 4 * 1024 * 1024 && dead >= len / 4;
        (
            reclaim(self.names.dead_lower, self.names.lower.len()),
            reclaim(self.names.dead_originals, self.names.originals.len()),
        )
    }
    pub(super) fn compact_if_needed(&mut self) {
        if !self.names.external_compaction
            && self.batch.is_none()
            && let Some(plan) = self.pending_compaction()
        {
            drop(self.install_compaction(plan));
        }
    }
    pub fn defer_compaction(&mut self) {
        self.names.external_compaction = true;
    }
    #[must_use]
    pub fn pending_compaction(&self) -> Option<NameCompaction> {
        let (lower, original) = self.compaction_parts();
        (lower || original).then(|| self.repack(lower, original))
    }
    pub fn compact_names(&mut self) {
        let replacement = self.repack(self.names.dead_lower != 0, self.names.dead_originals != 0);
        drop(self.install_compaction(replacement));
    }
    fn repack(&self, lower: bool, original: bool) -> NameCompaction {
        let names = &self.names;
        let lower = lower.then(|| {
            let mut spans = self.c.span.clone();
            let mut bytes = Vec::with_capacity(names.lower.len() - names.dead_lower);
            for (span, flags) in spans.iter_mut().zip(&self.c.flags) {
                if flags & F::TOMBSTONE.bits() != 0 {
                    continue;
                }
                let part = &names.lower[span.range()];
                span.offset = bytes.len() as u32;
                bytes.extend_from_slice(part);
            }
            (bytes, spans)
        });
        let original = original.then(|| {
            let mut exceptions = Originals::default();
            let mut bytes = Vec::with_capacity(names.originals.len() - names.dead_originals);
            for (id, span) in names.exceptions.iter() {
                let part = &names.originals[span.range()];
                exceptions.insert(
                    id,
                    Span {
                        offset: bytes.len() as u32,
                        ..*span
                    },
                );
                bytes.extend_from_slice(part);
            }
            (bytes, exceptions)
        });
        NameCompaction {
            revision: self.revision(),
            lower,
            original,
        }
    }
    /// # Panics
    /// A replacement belongs to exactly one index revision.
    pub fn install_compaction(&mut self, mut replacement: NameCompaction) -> NameCompaction {
        assert_eq!(self.revision(), replacement.revision);
        if let Some((bytes, spans)) = &mut replacement.lower {
            std::mem::swap(&mut self.c.span, spans);
            std::mem::swap(&mut self.names.lower, bytes);
            self.names.dead_lower = 0;
        }
        if let Some((bytes, extras)) = &mut replacement.original {
            std::mem::swap(&mut self.names.originals, bytes);
            std::mem::swap(&mut self.names.exceptions, extras);
            self.names.dead_originals = 0;
        }
        replacement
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
    lower: Option<(Vec<u8>, Vec<Span>)>,
    original: Option<(Vec<u8>, Originals)>,
}
