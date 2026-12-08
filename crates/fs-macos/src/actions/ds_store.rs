use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
};

const MAX_DS_STORE_BYTES: usize = 32 * 1024 * 1024;
const MAX_VISITED_NODES: usize = 4096;
const MAX_BTREE_DEPTH: usize = 32;

fn read_u32(buf: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = buf.get(off..off.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_be_bytes(bytes))
}

fn decode_utf16be(bytes: &[u8]) -> Option<String> {
    let (chunks, rem) = bytes.as_chunks::<2>();
    if !rem.is_empty() {
        return None;
    }
    let units: Vec<u16> = chunks.iter().map(|c| u16::from_be_bytes(*c)).collect();
    String::from_utf16(&units).ok()
}

struct Buddy<'a> {
    buf: &'a [u8],
    blocks: Vec<(usize, usize)>,
}

impl<'a> Buddy<'a> {
    fn parse(raw: &'a [u8]) -> Option<(Self, u32)> {
        if raw.len() > MAX_DS_STORE_BYTES || read_u32(raw, 0)? != 1 {
            return None;
        }
        let buf = raw.get(4..)?;
        if buf.get(0..4)? != b"Bud1" {
            return None;
        }
        let root_off = read_u32(buf, 4)? as usize;
        let root_size = read_u32(buf, 8)? as usize;
        let root = buf.get(root_off..root_off.checked_add(root_size)?)?;
        let count = read_u32(root, 0)? as usize;
        if count == 0 || count > 65_536 {
            return None;
        }
        let mut blocks = Vec::with_capacity(count);
        for i in 0..count {
            let addr = read_u32(root, 8 + i * 4)?;
            let exp = addr & 0x1f;
            if exp == 0 || exp > 30 {
                blocks.push((0, 0));
                continue;
            }
            let off = (addr & !0x1f) as usize;
            let len = 1usize << exp;
            blocks.push((off, len));
        }
        let padded = count.next_multiple_of(256);
        let mut pos = 8usize.checked_add(padded.checked_mul(4)?)?;
        let toc_count = read_u32(root, pos)? as usize;
        pos = pos.checked_add(4)?;
        let mut dsdb_id = None;
        for _ in 0..toc_count.min(256) {
            let name_len = usize::from(*root.get(pos)?);
            pos = pos.checked_add(1)?;
            let name = root.get(pos..pos.checked_add(name_len)?)?;
            pos = pos.checked_add(name_len)?;
            let block_id = read_u32(root, pos)?;
            pos = pos.checked_add(4)?;
            if name == b"DSDB" {
                dsdb_id = Some(block_id);
                break;
            }
        }
        Some((Self { buf, blocks }, dsdb_id?))
    }

    fn block(&self, id: u32) -> Option<&'a [u8]> {
        let &(off, len) = self.blocks.get(id as usize)?;
        if len == 0 {
            return None;
        }
        self.buf.get(off..off.checked_add(len)?)
    }
}

#[derive(Default)]
struct PutBackHit {
    loc: Option<String>,
    name: Option<String>,
}

enum RecordValue {
    Skipped,
    Text(String),
}

fn skip_record_value(
    node: &[u8],
    pos: &mut usize,
    data_type: &[u8],
    want_str: bool,
) -> Option<RecordValue> {
    match data_type {
        b"long" | b"shor" | b"type" => {
            *pos = pos.checked_add(4)?;
            Some(RecordValue::Skipped)
        }
        b"bool" => {
            *pos = pos.checked_add(1)?;
            Some(RecordValue::Skipped)
        }
        b"comp" | b"dutc" => {
            *pos = pos.checked_add(8)?;
            Some(RecordValue::Skipped)
        }
        b"blob" => {
            let len = read_u32(node, *pos)? as usize;
            *pos = pos.checked_add(4)?.checked_add(len)?;
            Some(RecordValue::Skipped)
        }
        b"ustr" => {
            let chars = read_u32(node, *pos)? as usize;
            let bytes_len = chars.checked_mul(2)?;
            let start = pos.checked_add(4)?;
            let end = start.checked_add(bytes_len)?;
            let raw = node.get(start..end)?;
            *pos = end;
            if want_str && let Some(text) = decode_utf16be(raw) {
                Some(RecordValue::Text(text))
            } else {
                Some(RecordValue::Skipped)
            }
        }
        _ => None,
    }
}

fn scan_node(
    buddy: &Buddy<'_>,
    node_id: u32,
    target_name: &str,
    depth: usize,
    visited: &mut HashSet<u32>,
    hit: &mut PutBackHit,
) {
    if depth >= MAX_BTREE_DEPTH || visited.len() >= MAX_VISITED_NODES || !visited.insert(node_id) {
        return;
    }
    let Some(node) = buddy.block(node_id) else {
        return;
    };
    let (Some(mode), Some(count)) = (read_u32(node, 0), read_u32(node, 4)) else {
        return;
    };
    let mut pos = 8usize;
    let mut children = Vec::new();
    for _ in 0..count.min(4096) {
        if mode != 0 {
            let Some(child) = read_u32(node, pos) else {
                return;
            };
            pos += 4;
            children.push(child);
        }
        let Some(name_chars) = read_u32(node, pos).map(|n| n as usize) else {
            return;
        };
        let Some(name_bytes) = name_chars.checked_mul(2) else {
            return;
        };
        let Some(name_start) = pos.checked_add(4) else {
            return;
        };
        let Some(name_end) = name_start.checked_add(name_bytes) else {
            return;
        };
        let Some(name_slice) = node.get(name_start..name_end) else {
            return;
        };
        let Some(fourcc) = node.get(name_end..name_end + 4) else {
            return;
        };
        let Some(data_type) = node.get(name_end + 4..name_end + 8) else {
            return;
        };
        pos = name_end + 8;
        let is_target_attr = fourcc == b"ptbL" || fourcc == b"ptbN";
        let matched_name = is_target_attr
            && decode_utf16be(name_slice).is_some_and(|n| n.eq_ignore_ascii_case(target_name));
        let Some(val) = skip_record_value(node, &mut pos, data_type, matched_name) else {
            return;
        };
        if matched_name && let RecordValue::Text(s) = val {
            if fourcc == b"ptbL" {
                hit.loc = Some(s);
            } else if fourcc == b"ptbN" {
                hit.name = Some(s);
            }
        }
    }
    if mode != 0 {
        for child in children {
            scan_node(buddy, child, target_name, depth + 1, visited, hit);
            if hit.loc.is_some() && hit.name.is_some() {
                return;
            }
        }
        scan_node(buddy, mode, target_name, depth + 1, visited, hit);
    }
}

fn parse_put_back_from_bytes(raw: &[u8], file_name: &str) -> Option<(String, Option<String>)> {
    let (buddy, dsdb_id) = Buddy::parse(raw)?;
    let dsdb = buddy.block(dsdb_id)?;
    let root_node = read_u32(dsdb, 0)?;
    let mut visited = HashSet::new();
    let mut hit = PutBackHit::default();
    scan_node(&buddy, root_node, file_name, 0, &mut visited, &mut hit);
    hit.loc.map(|loc| (loc, hit.name))
}

/// Read Finder's Put Back original path (`ptbL` + `ptbN`) from the Trash directory's `.DS_Store`
/// for items that were already inside macOS Trash before Folira tracked them.
#[must_use]
pub fn ds_store_put_back_path(trash_path: &Path, volume_mount: &Path) -> Option<PathBuf> {
    let trash_dir = trash_path.parent()?;
    let file_name = trash_path.file_name()?.to_str()?;
    let raw = fs::read(trash_dir.join(".DS_Store")).ok()?;
    let (loc, orig_name) = parse_put_back_from_bytes(&raw, file_name)?;
    let trimmed = loc.trim_matches('/');
    let mut dest = volume_mount.to_path_buf();
    if !trimmed.is_empty() {
        let rel = Path::new(trimmed);
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return None;
        }
        dest.push(rel);
    }
    let final_name = orig_name.as_deref().unwrap_or(file_name);
    if final_name.is_empty() || final_name.contains('/') || final_name == "." || final_name == ".."
    {
        return None;
    }
    dest.push(final_name);
    Some(dest)
}

#[cfg(test)]
mod tests {
    use super::parse_put_back_from_bytes;

    fn push_utf16be(out: &mut Vec<u8>, s: &str) {
        let units: Vec<u16> = s.encode_utf16().collect();
        out.extend_from_slice(&(units.len() as u32).to_be_bytes());
        for u in units {
            out.extend_from_slice(&u.to_be_bytes());
        }
    }

    fn build_synthetic_ds_store(entry_name: &str, ptb_loc: &str, ptb_name: &str) -> Vec<u8> {
        // Block 0 (root allocator): offset 0x400, size 2^11 = 2048
        // Block 1 (DSDB header):    offset 0x040, size 2^6  = 64
        // Block 2 (B-tree leaf):    offset 0x100, size 2^8  = 256
        let mut buf = vec![0u8; 0x1000];
        buf[0..4].copy_from_slice(b"Bud1");
        buf[4..8].copy_from_slice(&0x400_u32.to_be_bytes());
        buf[8..12].copy_from_slice(&0x800_u32.to_be_bytes());
        buf[12..16].copy_from_slice(&0x400_u32.to_be_bytes());

        // Block 1 (DSDB) at 0x040 -> root_node = 2.
        buf[0x040..0x044].copy_from_slice(&2_u32.to_be_bytes());
        buf[0x048..0x04c].copy_from_slice(&2_u32.to_be_bytes());
        buf[0x04c..0x050].copy_from_slice(&1_u32.to_be_bytes());
        buf[0x050..0x054].copy_from_slice(&256_u32.to_be_bytes());

        // Block 2 (B-tree leaf) at 0x100: mode=0, count=2 (ptbL + ptbN).
        let mut leaf = Vec::new();
        leaf.extend_from_slice(&0_u32.to_be_bytes());
        leaf.extend_from_slice(&2_u32.to_be_bytes());
        push_utf16be(&mut leaf, entry_name);
        leaf.extend_from_slice(b"ptbLustr");
        push_utf16be(&mut leaf, ptb_loc);
        push_utf16be(&mut leaf, entry_name);
        leaf.extend_from_slice(b"ptbNustr");
        push_utf16be(&mut leaf, ptb_name);
        buf[0x100..0x100 + leaf.len()].copy_from_slice(&leaf);

        // Block 0 (allocator) at 0x400.
        let mut alloc = Vec::new();
        alloc.extend_from_slice(&3_u32.to_be_bytes()); // count = 3
        alloc.extend_from_slice(&0_u32.to_be_bytes());
        alloc.extend_from_slice(&(0x400_u32 | 0x0b).to_be_bytes()); // block 0
        alloc.extend_from_slice(&(0x040_u32 | 0x06).to_be_bytes()); // block 1
        alloc.extend_from_slice(&(0x100_u32 | 0x08).to_be_bytes()); // block 2
        alloc.resize(8 + 256 * 4, 0);
        alloc.extend_from_slice(&1_u32.to_be_bytes()); // toc count = 1
        alloc.push(4);
        alloc.extend_from_slice(b"DSDB");
        alloc.extend_from_slice(&1_u32.to_be_bytes());
        buf[0x400..0x400 + alloc.len()].copy_from_slice(&alloc);

        let mut raw = Vec::with_capacity(4 + buf.len());
        raw.extend_from_slice(&1_u32.to_be_bytes());
        raw.extend_from_slice(&buf);
        raw
    }

    #[test]
    fn parses_finder_put_back_location_and_original_name() {
        let raw = build_synthetic_ds_store("clip 11.12.05.mp4", "Users/zack/Desktop/", "clip.mp4");
        let (loc, name) =
            parse_put_back_from_bytes(&raw, "clip 11.12.05.mp4").expect("put back record");
        assert_eq!(loc, "Users/zack/Desktop/");
        assert_eq!(name.as_deref(), Some("clip.mp4"));
        assert!(parse_put_back_from_bytes(&raw, "missing.mp4").is_none());
    }
}
