use super::{EntryId, F, FxHashMap, Pod, Totals, VolumeIndex, Zeroable};
use std::io;
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(super) struct Span {
    pub offset: u32,
    pub len: u16,
    pub ext: u16,
}
#[derive(Default)]
pub(super) struct Names {
    pub mount: Vec<u8>,
    pub lower: Vec<u8>,
    pub originals: Vec<u8>,
    pub exceptions: FxHashMap<EntryId, Span>,
    pub extensions: Vec<Vec<u8>>,
    pub stats: Vec<Totals>,
    pub ids: FxHashMap<Vec<u8>, u16>,
    scratch: Vec<u8>,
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
    pub fn original(&self, id: EntryId, span: Span) -> &[u8] {
        self.exceptions
            .get(&id)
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
        let span = append(&mut self.lower, &self.scratch, ext)?;
        if name == self.scratch {
            self.exceptions.remove(&n);
        } else {
            self.exceptions
                .insert(n, append(&mut self.originals, name, ext)?);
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
