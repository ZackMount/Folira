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
    if common & COMMON != COMMON {
        return Err(bad());
    }
    let dev = u64::from(word(&mut s)?);
    let kind = word(&mut s)?;
    let created = time(&mut s)?;
    let modified = time(&mut s)?;
    let raw = word(&mut s)?;
    let inode = u64::from_ne_bytes(bytes(&mut s)?);
    let (links, allocated, logical) = if kind == 2 {
        (1, 0, 0)
    } else {
        if file & FILE != FILE {
            return Err(bad());
        }
        (
            word(&mut s)?,
            u64::from_ne_bytes(bytes(&mut s)?),
            u64::from_ne_bytes(bytes(&mut s)?),
        )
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
