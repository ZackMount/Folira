use super::{
    Depth, Error, Job, Jobs, Location, Outcome, ResultId, Stats,
    jobs::{CHUNK, Pinned, Rows, Work},
};
use crate::browser::Selection;
use fs_index::{
    CREATED_UNKNOWN, EntryFlags, EntryId, GlobalEntryId as Key, IndexView, Metadata, VolumeId,
    VolumeIndex,
};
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
    /// Keep the published row order and file metadata at export start.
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
    Encoded(Vec<u8>),
    Entries(Rows),
    Extensions(Arc<Stats>),
}
/// One export request captured before presenting the native Save panel.
pub(crate) struct PreparedExport {
    stamp: super::Snapshot,
    frozen: Pinned,
    total: usize,
    content: Content,
    format: Format,
}

impl Jobs {
    /// TXT contains escaped paths. Extension CSV uses a fixed schema and an empty field list.
    /// # Errors
    /// Rejects invalid format/source combinations, stale inputs or missing demand.
    /// Ongoing edits keep their original values. Cancellation, remounts,
    /// changes to access and I/O errors still stop the export.
    pub fn export(&self, request: Export<'_>) -> Outcome<Job<Receipt>> {
        let Export {
            from,
            destination,
            format,
        } = request;
        // Direct callers historically receive a stale report on the job's
        // completion channel. The desktop must reject it before asking for a path.
        let report = match &from {
            ExportFrom::Extensions(stats) => Some(stats.clone()),
            _ => None,
        };
        let plan = self.prepare_export(&*self.catalog()?, from, format);
        match (plan, report) {
            (Err(Error::Stale), Some(stats)) => {
                self.start(stats.snapshot.clone(), stats.rows.len(), |_| {
                    Err(Error::Stale)
                })
            }
            (plan, _) => self.run_export(plan?, destination),
        }
    }

    pub(crate) fn prepare_export(
        &self,
        c: &crate::engine::Catalog,
        from: ExportFrom<'_>,
        format: Format,
    ) -> Outcome<PreparedExport> {
        let (stamp, rows) = match from {
            ExportFrom::Results(id) | ExportFrom::Snapshot(id) => {
                (self.results(c, id)?, Rows::Pinned(c.rows.clone()))
            }
            ExportFrom::Selection(selection) => self.selected(c, selection)?,
            ExportFrom::Folder(location, depth) => {
                if matches!(format, Format::Txt) {
                    return Err(Error::Invalid);
                }
                self.folder(c, &location, depth)?
            }
            ExportFrom::Extensions(stats) => {
                if !matches!(&format,Format::Csv(fields) if fields.is_empty()) {
                    return Err(Error::Invalid);
                }
                self.check(c, &stats.snapshot)?;
                return Ok(PreparedExport {
                    frozen: Pinned::owned(),
                    total: stats.rows.len(),
                    stamp: stats.snapshot.clone(),
                    content: Content::Extensions(stats),
                    format,
                });
            }
        };
        if matches!(&format,Format::Csv(fields) if fields.is_empty()) {
            return Err(Error::Invalid);
        }
        let total = rows.len(c);
        // A small request can outlive a large unrelated cleanup while the
        // user picks a destination. Keep just its encoded rows in that case.
        let (content, frozen) = if total <= 128 {
            let keys = rows.small_keys(c, total);
            let bytes = encode(&keys, &format, &mut Vec::new(), |id| {
                c.volumes[&id].index().view()
            })?;
            (Content::Encoded(bytes), Pinned::owned())
        } else {
            (Content::Entries(rows), Pinned::capture(c, &stamp))
        };
        Ok(PreparedExport {
            stamp,
            frozen,
            total,
            content,
            format,
        })
    }

    pub(crate) fn run_export(
        &self,
        plan: PreparedExport,
        destination: PathBuf,
    ) -> Outcome<Job<Receipt>> {
        let PreparedExport {
            stamp,
            frozen,
            total,
            content,
            format,
        } = plan;
        self.spawn(stamp, total, Some(frozen), move |w| {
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
    drop(w.read()?);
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
            Content::Encoded(bytes) => {
                if let Format::Csv(fields) = format {
                    csv_header(&mut out, fields)?;
                }
                out.write_all(bytes)?;
                w.advance(total);
            }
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
    drop(w.read()?);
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
        |c, keys| Ok(encode(keys, format, &mut path, |volume| w.view(c, volume))?),
        |buf| Ok(out.write_all(&buf)?),
    )
}

fn encode<'a>(
    keys: &[Key],
    format: &Format,
    path: &mut Vec<u8>,
    mut view: impl FnMut(VolumeId) -> IndexView<'a>,
) -> io::Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(keys.len() * 128);
    let mut views = std::collections::BTreeMap::new();
    for key in keys {
        let v = views.entry(key.volume).or_insert_with(|| view(key.volume));
        match format {
            Format::Txt => {
                v.write_path(key.entry, path);
                txt(&mut buf, path)?;
            }
            Format::Csv(fields) => write_row(&mut buf, v, key.entry, fields, path)?,
        }
    }
    Ok(buf)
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
    write_row(out, &v.view(), id, fields, path)
}
fn write_row(
    out: &mut Vec<u8>,
    v: &IndexView<'_>,
    id: EntryId,
    fields: &[Field],
    path: &mut Vec<u8>,
) -> io::Result<()> {
    let meta = v.metadata(id);
    for (i, &f) in fields.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        cell(out, v, id, &meta, f, path)?;
    }
    out.extend_from_slice(b"\r\n");
    Ok(())
}
fn cell(
    out: &mut Vec<u8>,
    v: &IndexView<'_>,
    id: EntryId,
    meta: &Metadata,
    field: Field,
    path: &mut Vec<u8>,
) -> io::Result<()> {
    match field {
        Field::Name => csv(out, v.name(id)),
        Field::Path => {
            v.write_path(id, path);
            csv(out, path)
        }
        Field::Volume => csv(out, v.volume().name.as_bytes()),
        Field::Type => out.write_all(if meta.flags.contains(EntryFlags::IS_DIR) {
            b"folder"
        } else if meta.flags.contains(EntryFlags::IS_SYMLINK) {
            b"symlink"
        } else {
            b"file"
        }),
        Field::Logical => write!(out, "{}", meta.logical),
        Field::Allocated => write!(out, "{}", meta.allocated),
        Field::Modified => write!(out, "{}", meta.modified),
        Field::Created => {
            if meta.created == CREATED_UNKNOWN {
                Ok(())
            } else {
                write!(out, "{}", meta.created)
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
