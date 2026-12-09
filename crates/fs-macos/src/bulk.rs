use crate::apfs;
use fs_index::Metadata;
use std::{fs::File, io, os::fd::AsRawFd};
const ERROR: u32 = 0x2000_0000;
const COMMON: u32 = libc::ATTR_CMN_NAME
    | libc::ATTR_CMN_DEVID
    | libc::ATTR_CMN_OBJTYPE
    | libc::ATTR_CMN_CRTIME
    | libc::ATTR_CMN_MODTIME
    | libc::ATTR_CMN_FLAGS
    | libc::ATTR_CMN_FILEID;
const FILE: u32 =
    libc::ATTR_FILE_LINKCOUNT | libc::ATTR_FILE_ALLOCSIZE | libc::ATTR_FILE_DATALENGTH;
fn bad() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid Darwin attribute record",
    )
}
fn bytes<const N: usize>(s: &mut &[u8]) -> io::Result<[u8; N]> {
    let (a, b) = s.split_at_checked(N).ok_or_else(bad)?;
    *s = b;
    a.try_into().map_err(io::Error::other)
}
fn word(s: &mut &[u8]) -> io::Result<u32> {
    Ok(u32::from_ne_bytes(bytes(s)?))
}
fn time(s: &mut &[u8]) -> io::Result<i64> {
    let seconds = i64::from_ne_bytes(bytes(s)?);
    bytes::<8>(s)?;
    Ok(seconds)
}
type Record<'a> = (&'a [u8], io::Result<(u64, Metadata)>);
const REQUIRED_COMMON: u32 = libc::ATTR_CMN_NAME | libc::ATTR_CMN_DEVID | libc::ATTR_CMN_OBJTYPE;
fn decode(record: &[u8]) -> io::Result<Record<'_>> {
    let mut s = &record[4..];
    let common = word(&mut s)?;
    bytes::<8>(&mut s)?;
    let file = word(&mut s)?;
    word(&mut s)?;
    let error = if common & ERROR != 0 {
        word(&mut s)?
    } else {
        0
    };
    if common & libc::ATTR_CMN_NAME == 0 {
        return Err(bad());
    }
    let base = s;
    let offset = word(&mut s)? as usize;
    let len = word(&mut s)? as usize;
    let name = base
        .get(offset..offset + len)
        .and_then(|x| x.strip_suffix(&[0]))
        .ok_or_else(bad)?;
    if name.is_empty() || name.contains(&0) || name.contains(&b'/') || name == b"." || name == b".."
    {
        return Err(bad());
    }
    if error != 0 {
        return Ok((name, Err(io::Error::from_raw_os_error(error.cast_signed()))));
    }
    if common & REQUIRED_COMMON != REQUIRED_COMMON {
        return Err(bad());
    }
    // Non-APFS filesystems (e.g. UDF, FAT, exFAT, SMB) may omit optional attributes from
    // `ATTR_CMN_RETURNED_ATTRS`; decode each field in Darwin bitmap order when present.
    let dev = u64::from(word(&mut s)?);
    let kind = word(&mut s)?;
    let created_opt = if common & libc::ATTR_CMN_CRTIME != 0 {
        Some(time(&mut s)?)
    } else {
        None
    };
    let modified = if common & libc::ATTR_CMN_MODTIME != 0 {
        time(&mut s)?
    } else {
        0
    };
    let created = created_opt.map_or(fs_index::CREATED_UNKNOWN, apfs::normalize_birthtime);
    let raw = if common & libc::ATTR_CMN_FLAGS != 0 {
        word(&mut s)?
    } else {
        0
    };
    let inode = if common & libc::ATTR_CMN_FILEID != 0 {
        u64::from_ne_bytes(bytes(&mut s)?)
    } else {
        0
    };
    let (links, allocated, logical) = if kind == 2 {
        (1, 0, 0)
    } else {
        let links = if file & libc::ATTR_FILE_LINKCOUNT != 0 {
            word(&mut s)?
        } else {
            1
        };
        let alloc_opt = if file & libc::ATTR_FILE_ALLOCSIZE != 0 {
            Some(u64::from_ne_bytes(bytes(&mut s)?))
        } else {
            None
        };
        let logical = if file & libc::ATTR_FILE_DATALENGTH != 0 {
            u64::from_ne_bytes(bytes(&mut s)?)
        } else {
            0
        };
        (links, alloc_opt.unwrap_or(logical), logical)
    };
    Ok((
        name,
        Ok((
            dev,
            Metadata {
                inode,
                logical,
                allocated,
                modified,
                created,
                flags: apfs::flags(raw, kind == 2, kind == 5, kind == 1 && links > 1),
            },
        )),
    ))
}
pub fn read(
    dir: &File,
    buf: &mut [u8],
    cancelled: &std::sync::atomic::AtomicBool,
    mut visit: impl FnMut(&[u8], io::Result<(u64, Metadata)>) -> io::Result<()>,
) -> io::Result<()> {
    let mut attrs = libc::attrlist {
        bitmapcount: 5,
        reserved: 0,
        commonattr: COMMON | ERROR | libc::ATTR_CMN_RETURNED_ATTRS,
        volattr: 0,
        dirattr: 0,
        fileattr: FILE,
        forkattr: 0,
    };
    loop {
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        // SAFETY: The descriptor remains open and Darwin receives an exclusive
        // buffer of exactly the supplied size. Packed fields are decoded as bytes.
        let count = unsafe {
            libc::getattrlistbulk(
                dir.as_raw_fd(),
                std::ptr::from_mut(&mut attrs).cast(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                0,
            )
        };
        if count < 0 {
            return Err(io::Error::last_os_error());
        }
        if count == 0 {
            return Ok(());
        }
        let mut rest = &buf[..];
        for _ in 0..count {
            let len = word(&mut &rest[..])? as usize;
            if len < 24 {
                return Err(bad());
            }
            let (record, tail) = rest.split_at_checked(len).ok_or_else(bad)?;
            let (name, result) = decode(record)?;
            visit(name, result)?;
            rest = tail;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{REQUIRED_COMMON, decode};

    #[test]
    fn decode_handles_minimal_non_apfs_returned_attribute_subset() {
        let mut rec = Vec::new();
        let name = b"setup.exe\0";
        // Placeholder total length (filled at end).
        rec.extend_from_slice(&0u32.to_ne_bytes());
        // attribute_set_t: common, vol, dir, file, fork.
        let common = REQUIRED_COMMON | libc::ATTR_CMN_MODTIME;
        let file = libc::ATTR_FILE_DATALENGTH;
        rec.extend_from_slice(&common.to_ne_bytes());
        rec.extend_from_slice(&0u32.to_ne_bytes());
        rec.extend_from_slice(&0u32.to_ne_bytes());
        rec.extend_from_slice(&file.to_ne_bytes());
        rec.extend_from_slice(&0u32.to_ne_bytes());
        // ATTR_CMN_NAME attrreference: offset from here past fixed fields, length.
        // Fixed fields after attrreference: dev(4) + kind(4) + modtime(16) + datalength(8) = 32 bytes.
        rec.extend_from_slice(&(8u32 + 32).to_ne_bytes());
        rec.extend_from_slice(&(name.len() as u32).to_ne_bytes());
        // DEVID = 7, OBJTYPE = VREG(1), MODTIME = 1_700_000_000s, DATALENGTH = 4096.
        rec.extend_from_slice(&7u32.to_ne_bytes());
        rec.extend_from_slice(&1u32.to_ne_bytes());
        rec.extend_from_slice(&1_700_000_000i64.to_ne_bytes());
        rec.extend_from_slice(&0i64.to_ne_bytes());
        rec.extend_from_slice(&4096u64.to_ne_bytes());
        rec.extend_from_slice(name);
        let len = rec.len() as u32;
        rec[..4].copy_from_slice(&len.to_ne_bytes());

        let (decoded_name, res) = decode(&rec).expect("minimal record decodes");
        assert_eq!(decoded_name, b"setup.exe");
        let (dev, meta) = res.expect("metadata ok");
        assert_eq!(dev, 7);
        assert_eq!(meta.logical, 4096);
        assert_eq!(meta.allocated, 4096);
        assert_eq!(meta.modified, 1_700_000_000);
        assert_eq!(meta.created, fs_index::CREATED_UNKNOWN);
    }
}
