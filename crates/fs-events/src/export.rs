use crate::{EventKind, LiveEvent, Origin, ProcessInfo};
use serde::{Serialize, Serializer, ser::SerializeSeq};
use std::{
    borrow::Cow,
    io::{self, BufWriter, Write},
    path::Path,
    sync::Arc,
};
#[derive(Clone, Copy, Debug)]
pub enum Format {
    Csv,
    Json,
}
impl Format {
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }
}
#[derive(Serialize)]
struct Row<'a> {
    timestamp_us: i64,
    source: &'static str,
    kind: EventKind,
    path: Cow<'a, str>,
    path_hex: Option<String>,
    volume: Option<u16>,
    event_id: Option<u64>,
    flags: Option<u32>,
    replay: Option<bool>,
    ext_id: Option<u16>,
    size_before: Option<u64>,
    size_after: Option<u64>,
    size_delta: Option<i128>,
    process: Option<&'a ProcessInfo>,
}
impl<'a> From<&'a LiveEvent> for Row<'a> {
    fn from(e: &'a LiveEvent) -> Self {
        let path = e.path.to_string_lossy();
        let path_hex = matches!(path, Cow::Owned(_)).then(|| {
            const DIGITS: &[u8] = b"0123456789abcdef";
            let mut s = String::new();
            for &b in e.path.as_os_str().as_encoded_bytes() {
                s.push(DIGITS[(b >> 4) as usize] as char);
                s.push(DIGITS[(b & 15) as usize] as char);
            }
            s
        });
        let mut row = Self {
            timestamp_us: e.timestamp_us,
            source: "deep",
            kind: e.kind,
            path,
            path_hex,
            volume: None,
            event_id: None,
            flags: None,
            replay: None,
            ext_id: None,
            size_before: None,
            size_after: None,
            size_delta: e.size_delta(),
            process: e.process(),
        };
        if let Origin::Journal {
            volume,
            id,
            flags,
            replay,
            ext_id,
            before,
            after,
        } = e.origin
        {
            row.source = "fsevents";
            row.volume = Some(volume);
            row.event_id = Some(id);
            row.flags = Some(flags);
            row.replay = Some(replay);
            row.ext_id = Some(ext_id);
            row.size_before = before;
            row.size_after = after;
        }
        row
    }
}
fn number<T: ToString>(v: Option<T>) -> String {
    v.map_or_else(String::new, |n| n.to_string())
}
fn quoted(text: &str) -> String {
    // Quoting alone does not prevent spreadsheet formula evaluation.
    let prefix = if text.trim_start().starts_with(['=', '+', '-', '@'])
        || text.starts_with(['\t', '\r', '\n'])
    {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", text.replace('"', "\"\""))
}
/// # Errors
/// Propagates serialization and writer failures.
pub fn write(mut out: impl Write, format: Format, events: &[Arc<LiveEvent>]) -> io::Result<()> {
    match format {
        Format::Json => {
            let mut serializer = serde_json::Serializer::new(&mut out);
            let mut seq = serializer.serialize_seq(Some(events.len()))?;
            for e in events {
                seq.serialize_element(&Row::from(e.as_ref()))?;
            }
            seq.end()?;
        }
        Format::Csv => {
            out.write_all(b"timestamp_us,source,kind,path,path_hex,volume,event_id,flags,replay,ext_id,size_before,size_after,size_delta,process,pid,thread_id,syscall,descriptor,io_bytes,elapsed_us,errno,waited\r\n")?;
            for e in events {
                let r = Row::from(e.as_ref());
                let p = r.process;
                let fields = [
                    r.timestamp_us.to_string(),
                    r.source.into(),
                    serde_json::to_string(&r.kind)?,
                    quoted(&r.path),
                    r.path_hex.unwrap_or_else(String::new),
                    number(r.volume),
                    number(r.event_id),
                    number(r.flags),
                    number(r.replay),
                    number(r.ext_id),
                    number(r.size_before),
                    number(r.size_after),
                    number(r.size_delta),
                    quoted(p.map_or("", |x| &x.name)),
                    number(p.and_then(|x| x.pid)),
                    number(p.map(|x| x.thread_id)),
                    quoted(p.map_or("", |x| &x.syscall)),
                    number(p.and_then(|x| x.descriptor)),
                    number(p.and_then(|x| x.io_bytes)),
                    number(p.map(|x| x.elapsed_us)),
                    number(p.and_then(|x| x.errno)),
                    number(p.map(|x| x.waited)),
                ];
                write!(out, "{}\r\n", fields.join(","))?;
            }
        }
    }
    out.flush()
}
/// # Errors
/// Leaves the old destination intact on serialization, sync or rename failure.
pub fn export(path: &Path, format: Format, events: &[Arc<LiveEvent>]) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let file = tempfile::NamedTempFile::new_in(dir)?;
    write(BufWriter::new(file.as_file()), format, events)?;
    file.as_file().sync_data()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}
