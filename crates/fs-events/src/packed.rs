use crate::{EventKind, Filter, LiveEvent, Origin, ProcessInfo};
use std::{ffi::OsString, os::unix::ffi::OsStringExt};
pub(super) const BLOCK: usize = 256;

#[derive(Clone, Copy)]
struct Row {
    timestamp: i64,
    offset: u32,
    kind: EventKind,
    tag: u8,
}

#[derive(Default)]
pub(super) struct Block {
    rows: Vec<Row>,
    bytes: Vec<u8>,
    prefix: Vec<u8>,
}

fn put(out: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        out.push((n as u8) | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
fn get(data: &mut &[u8]) -> u64 {
    let mut n = 0;
    for shift in (0..=63).step_by(7) {
        let (b, next) = data.split_first().expect("packed integer");
        *data = next;
        n |= u64::from(b & 127) << shift;
        if b & 128 == 0 {
            return n;
        }
    }
    unreachable!("u64 encoding")
}
fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    put(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}
fn take_bytes<'a>(input: &mut &'a [u8]) -> &'a [u8] {
    let len = get(input) as usize;
    let (data, rest) = input.split_at(len);
    *input = rest;
    data
}
impl Block {
    #[cfg(test)]
    pub fn allocated(&self) -> usize {
        self.rows.capacity() * size_of::<Row>() + self.bytes.capacity() + self.prefix.capacity()
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn row_bytes(&self, i: usize) -> usize {
        let start = self.rows[i].offset as usize;
        let end = self
            .rows
            .get(i + 1)
            .map_or(self.bytes.len(), |r| r.offset as usize);
        let prefix = if i == 0 { self.prefix.len() } else { 0 };
        size_of::<Row>() + (end - start) + prefix
    }
    pub fn push(&mut self, event: LiveEvent) -> usize {
        let bytes_before = self.bytes.len();
        let prefix_before = self.prefix.len();
        let out = &mut self.bytes;
        let offset = out.len() as u32;
        let path = event.path.as_os_str().as_encoded_bytes();
        if self.rows.is_empty()
            && let Some(end) = path.iter().rposition(|&b| b == b'/')
        {
            self.prefix.extend_from_slice(&path[..=end]);
        }
        let shared = path.starts_with(&self.prefix);
        push_bytes(
            out,
            if shared {
                &path[self.prefix.len()..]
            } else {
                path
            },
        );
        let tag = match event.origin {
            Origin::Journal {
                volume,
                id,
                flags,
                replay,
                ext_id,
                before,
                after,
            } => {
                put(out, id);
                put(out, u64::from(flags));
                put(out, u64::from(volume));
                put(out, u64::from(ext_id));
                if let Some(v) = before {
                    put(out, v);
                }
                if let Some(v) = after {
                    put(out, v);
                }
                u8::from(replay) << 2
                    | u8::from(before.is_some()) << 3
                    | u8::from(after.is_some()) << 4
            }
            Origin::Deep(p) => {
                push_bytes(out, p.name.as_bytes());
                push_bytes(out, p.syscall.as_bytes());
                put(out, p.thread_id);
                put(out, p.elapsed_us);
                if let Some(v) = p.pid {
                    put(out, u64::from(v));
                }
                if let Some(v) = p.descriptor {
                    put(out, u64::from(v.cast_unsigned()));
                }
                if let Some(v) = p.io_bytes {
                    put(out, v);
                }
                if let Some(v) = p.errno {
                    put(out, u64::from(v.cast_unsigned()));
                }
                1 | u8::from(p.waited) << 2
                    | u8::from(p.pid.is_some()) << 3
                    | u8::from(p.descriptor.is_some()) << 4
                    | u8::from(p.io_bytes.is_some()) << 5
                    | u8::from(p.errno.is_some()) << 6
            }
        };
        self.rows.push(Row {
            timestamp: event.timestamp_us,
            offset,
            kind: event.kind,
            tag: tag | u8::from(shared) << 1,
        });
        let added = size_of::<Row>()
            + (self.bytes.len() - bytes_before)
            + (self.prefix.len() - prefix_before);
        if self.rows.len() == BLOCK {
            self.bytes.shrink_to_fit();
            self.rows.shrink_to_fit();
            self.prefix.shrink_to_fit();
        }
        added
    }
    // The path prefix is stored once per block. Borrow unshared paths and
    // rejoin split paths only when an actual path predicate needs them.
    pub fn matches(&self, i: usize, filter: &Filter, scratch: &mut Vec<u8>) -> bool {
        let row = self.rows[i];
        if !filter.accepts(row.kind, row.tag & 1 != 0) {
            return false;
        }
        let mut input = &self.bytes[row.offset as usize..];
        let path = take_bytes(&mut input);
        filter.process_matches(|| {
            let meta = process_header(&mut input, row.tag);
            (meta.name, meta.pid)
        }) && filter.path_matches(|| {
            if row.tag & 2 == 0 || self.prefix.is_empty() {
                return path;
            }
            scratch.clear();
            scratch.extend_from_slice(&self.prefix);
            scratch.extend_from_slice(path);
            scratch
        })
    }

    pub fn get(&self, i: usize) -> LiveEvent {
        let row = self.rows[i];
        let mut input = &self.bytes[row.offset as usize..];
        let path = take_bytes(&mut input);
        let path = if row.tag & 2 != 0 {
            let mut full = Vec::with_capacity(self.prefix.len() + path.len());
            full.extend_from_slice(&self.prefix);
            full.extend_from_slice(path);
            full
        } else {
            path.to_vec()
        };
        let origin = if row.tag & 1 == 0 {
            Origin::Journal {
                id: get(&mut input),
                flags: get(&mut input) as u32,
                volume: get(&mut input) as u16,
                ext_id: get(&mut input) as u16,
                replay: row.tag & 4 != 0,
                before: (row.tag & 8 != 0).then(|| get(&mut input)),
                after: (row.tag & 16 != 0).then(|| get(&mut input)),
            }
        } else {
            let meta = process_header(&mut input, row.tag);
            Origin::Deep(ProcessInfo {
                name: String::from_utf8(meta.name.to_vec()).expect("encoded string"),
                syscall: String::from_utf8(meta.syscall.to_vec()).expect("encoded string"),
                thread_id: meta.thread_id,
                elapsed_us: meta.elapsed_us,
                waited: row.tag & 4 != 0,
                pid: meta.pid,
                descriptor: (row.tag & 16 != 0).then(|| (get(&mut input) as u32).cast_signed()),
                io_bytes: (row.tag & 32 != 0).then(|| get(&mut input)),
                errno: (row.tag & 64 != 0).then(|| (get(&mut input) as u32).cast_signed()),
            })
        };
        LiveEvent {
            timestamp_us: row.timestamp,
            kind: row.kind,
            path: OsString::from_vec(path).into(),
            origin,
        }
    }
}

struct ProcessHeader<'a> {
    name: &'a [u8],
    syscall: &'a [u8],
    thread_id: u64,
    elapsed_us: u64,
    pid: Option<u32>,
}

fn process_header<'a>(data: &mut &'a [u8], tag: u8) -> ProcessHeader<'a> {
    ProcessHeader {
        name: take_bytes(data),
        syscall: take_bytes(data),
        thread_id: get(data),
        elapsed_us: get(data),
        pid: (tag & 8 != 0).then(|| get(data) as u32),
    }
}
