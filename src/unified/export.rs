use super::{
    Depth, Error, Job, Jobs, Location, Outcome, ResultId, Stats,
    jobs::{CHUNK, Rows, Work},
};
use crate::browser::Selection;
use fs_index::{EntryFlags, EntryId, VolumeIndex};
use std::{
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Path,
    Volume,
    Type,
    Logical,
    Allocated,
    Modified,
    Created,
}
impl Field {
    pub const ALL: [Self; 8] = [
        Self::Name,
        Self::Path,
        Self::Volume,
        Self::Type,
        Self::Logical,
        Self::Allocated,
        Self::Modified,
        Self::Created,
    ];
    fn title(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Path => "path",
            Self::Volume => "volume",
            Self::Type => "type",
            Self::Logical => "logical_bytes",
            Self::Allocated => "allocated_bytes",
            Self::Modified => "modified_unix",
            Self::Created => "created_unix",
        }
    }
}
pub enum Format {
    Csv(Vec<Field>),
    Txt,
}
pub enum ExportFrom<'a> {
    Results(ResultId),
    /// Pin the published order. Unrelated writes may continue while every exported entry stays unchanged.
    Snapshot(ResultId),
    Selection(&'a Selection),
    Folder(Location, Depth),
    Extensions(Arc<Stats>),
}
pub struct Export<'a> {
    pub from: ExportFrom<'a>,
    pub destination: PathBuf,
    pub format: Format,
}
#[derive(Debug)]
pub struct Receipt {
    pub destination: PathBuf,
    pub rows: usize,
    pub bytes: u64,
}

enum Content {
    Entries(Rows),
    Extensions(Arc<Stats>),
}
impl Jobs {
    /// TXT contains escaped paths. Extension CSV uses a fixed schema and an empty field list.
    /// # Errors
    /// Rejects invalid format/source combinations, stale data or missing demand.
    /// The completion channel reports I/O errors, cancellation or lost revisions.
    pub fn export(&self, request: Export<'_>) -> Outcome<Job<Receipt>> {
        let Export {
            from,
            destination,
            format,
        } = request;
        let c = self.catalog()?;
        let (stamp, content) = match from {
            ExportFrom::Results(id) => (self.results(&c, id)?, Content::Entries(Rows::Results)),
            ExportFrom::Snapshot(id) => {
                let mut stamp = self.results(&c, id)?;
                stamp.pinned = true;
                (stamp, Content::Entries(Rows::pinned(c.rows.clone())))
            }
            ExportFrom::Selection(selection) => {
                let (stamp, rows) = self.selected(&c, selection)?;
                (stamp, Content::Entries(rows))
            }
            ExportFrom::Folder(location, depth) => {
                if matches!(format, Format::Txt) {
                    return Err(Error::Invalid);
                }
                let (stamp, rows) = self.folder(&c, &location, depth)?;
                (stamp, Content::Entries(rows))
            }
            ExportFrom::Extensions(stats) => {
                if !matches!(&format,Format::Csv(fields) if fields.is_empty()) {
                    return Err(Error::Invalid);
                }
                (stats.snapshot.clone(), Content::Extensions(stats))
            }
        };
        let total = match &content {
            Content::Entries(rows) => {
                if matches!(&format,Format::Csv(fields) if fields.is_empty()) {
                    return Err(Error::Invalid);
                }
                rows.len(&c)
            }
            Content::Extensions(stats) => stats.rows.len(),
        };
        drop(c);
        self.start(stamp, total, move |w| {
            write_export(w, &content, &format, destination, total)
        })
    }
}

fn write_export(
    w: &Work,
    content: &Content,
    format: &Format,
    destination: PathBuf,
    total: usize,
) -> Outcome<Receipt> {
    let validate = || match content {
        Content::Entries(rows) => rows.read(w).map(drop),
        Content::Extensions(_) => w.read().map(drop),
    };
    validate()?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if destination.try_exists()? {
        return Err(Error::Io(io::ErrorKind::AlreadyExists));
    }
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut out = BufWriter::new(&mut file);
        match content {
            Content::Entries(rows) => write_entries(w, rows, format, &mut out)?,
            Content::Extensions(stats) => {
                out.write_all(b"extension,files,logical_bytes,allocated_bytes\r\n")?;
                for chunk in stats.rows.chunks(CHUNK) {
                    drop(w.read()?);
                    for row in chunk {
                        csv(&mut out, &row.value)?;
                        write!(
                            out,
                            ",{},{},{}\r\n",
                            row.amount.files, row.amount.logical, row.amount.allocated
                        )?;
                    }
                    w.advance(chunk.len());
                }
            }
        }
        out.flush()?;
    }
    file.as_file().sync_all()?;
    let bytes = file.as_file().metadata()?.len();
    // No authority to replace an existing target, even if it appeared mid-export.
    validate()?;
    file.persist_noclobber(&destination).map_err(|e| e.error)?;
    Ok(Receipt {
        destination,
        rows: total,
        bytes,
    })
}

fn write_entries(w: &Work, rows: &Rows, format: &Format, out: &mut impl Write) -> Outcome<()> {
    if let Format::Csv(fields) = format {
        csv_header(out, fields)?;
    }
    let mut path = Vec::new();
    rows.walk(
        w,
        |c, keys| {
            let mut buf = Vec::with_capacity(keys.len() * 128);
            for key in keys {
                let v = c.volumes[&key.volume].index();
                let id = key.entry;
                match format {
                    Format::Txt => {
                        v.write_path(id, false, &mut path);
                        txt(&mut buf, &path)?;
                    }
                    Format::Csv(fields) => {
                        csv_row(&mut buf, v, id, fields, &mut path)?;
                    }
                }
            }
            Ok(buf)
        },
        |buf| Ok(out.write_all(&buf)?),
    )
}
pub(crate) fn csv_header(out: &mut impl Write, fields: &[Field]) -> io::Result<()> {
    for (i, f) in fields.iter().enumerate() {
        if i > 0 {
            out.write_all(b",")?;
        }
        out.write_all(f.title().as_bytes())?;
    }
    out.write_all(b"\r\n")?;
    Ok(())
}
pub(crate) fn csv_row(
    out: &mut Vec<u8>,
    v: &VolumeIndex,
    id: EntryId,
    fields: &[Field],
    path: &mut Vec<u8>,
) -> io::Result<()> {
    for (i, &f) in fields.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        cell(out, v, id, f, path)?;
    }
    out.extend_from_slice(b"\r\n");
    Ok(())
}
fn cell(
    out: &mut Vec<u8>,
    v: &VolumeIndex,
    id: EntryId,
    field: Field,
    path: &mut Vec<u8>,
) -> io::Result<()> {
    match field {
        Field::Name => csv(out, v.name(id)),
        Field::Path => {
            v.write_path(id, false, path);
            csv(out, path)
        }
        Field::Volume => csv(out, v.volume.name.as_bytes()),
        Field::Type => out.write_all(if v.is_dir(id) {
            b"folder"
        } else if v.flags(id).contains(EntryFlags::IS_SYMLINK) {
            b"symlink"
        } else {
            b"file"
        }),
        Field::Logical => write!(out, "{}", v.logical(id)),
        Field::Allocated => write!(out, "{}", v.allocated(id)),
        Field::Modified => write!(out, "{}", v.modified(id)),
        Field::Created => {
            if let Some(t) = v.created(id) {
                write!(out, "{t}")
            } else {
                Ok(())
            }
        }
    }
}
fn csv(out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    let value = String::from_utf8_lossy(bytes);
    out.write_all(b"\"")?;
    if value
        .trim_start_matches(|ch: char| ch.is_whitespace() || ch.is_control() || ch == '\u{feff}')
        .starts_with(['=', '+', '-', '@'])
        || value.starts_with(['\t', '\r', '\n'])
    {
        out.write_all(b"'")?;
    }
    for (i, part) in value.split('"').enumerate() {
        if i > 0 {
            out.write_all(b"\"\"")?;
        }
        out.write_all(part.as_bytes())?;
    }
    out.write_all(b"\"")
}
fn txt(out: &mut Vec<u8>, path: &[u8]) -> io::Result<()> {
    for &b in path {
        match b {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0..=31 | 127 => write!(out, "\\x{b:02x}")?,
            _ => out.push(b),
        }
    }
    out.push(b'\n');
    Ok(())
}

#[cfg(test)]
mod tests;
