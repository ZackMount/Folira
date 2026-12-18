use super::{
    index::Index,
    schema::{Args, Tool},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use fs_index::EntryFlags;
use fs_query::executor::Generation;
use serde_json::{Value, json};
use std::{
    fs::{File, Metadata},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::PathBuf,
};

const MAX_FILE: u64 = 4 * 1024 * 1024 * 1024;
const BLOCK: usize = 128 * 1024;

pub(super) struct Target {
    path: PathBuf,
    device: u64,
    expected: fs_index::Metadata,
}

impl Target {
    pub fn capture(index: &Index<'_>, path: &str) -> Result<Self> {
        let key = index.key(path)?;
        let loaded = &index.catalog.volumes[&key.volume];
        let v = loaded.index();
        let expected = v.metadata(key.entry);
        let flags = expected.flags;
        ensure!(
            !flags.intersects(
                EntryFlags::IS_DIR
                    | EntryFlags::IS_DATALESS
                    | EntryFlags::IS_SYMLINK
                    | EntryFlags::TRASHED
            ),
            "Content requires a local regular file outside Trash."
        );
        let device = if flags.contains(EntryFlags::DATA_DEVICE) {
            loaded.data_device
        } else {
            loaded.device
        };
        Ok(Self {
            path: crate::browser::path(v, key.entry),
            device,
            expected,
        })
    }
    fn open(&self) -> Result<Source> {
        let file = fs_macos::local::open_indexed(&self.path, self.device, self.expected)?;
        let before = file.metadata()?;
        Ok(Source { file, before })
    }
}

struct Source {
    file: File,
    before: Metadata,
}

impl Source {
    fn stable(&self) -> Result<()> {
        let after = self.file.metadata()?;
        let before = &self.before;
        ensure!(
            before.len() == after.len()
                && before.mtime() == after.mtime()
                && before.mtime_nsec() == after.mtime_nsec()
                && before.ctime() == after.ctime()
                && before.ctime_nsec() == after.ctime_nsec(),
            "File changed while reading. Retry with the updated index."
        );
        Ok(())
    }

    fn chunk(&mut self, args: &Args) -> Result<Value> {
        let offset = args.number("offset").unwrap_or(0);
        let length = self.before.len();
        ensure!(offset <= length, "Offset exceeds file size.");
        let count = args
            .number("max_bytes")
            .unwrap_or(16_384)
            .min(length - offset);
        self.file.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![0; count as usize];
        self.file.read_exact(&mut bytes)?;
        let format = args.text("format").unwrap_or("text");
        let (data, read) = if format == "base64" {
            (STANDARD.encode(&bytes), bytes.len())
        } else {
            match std::str::from_utf8(&bytes) {
                Ok(_) => (),
                Err(error) if error.error_len().is_none() && offset + count < length => {
                    bytes.truncate(error.valid_up_to());
                }
                Err(_) => bail!(
                    "Not valid UTF-8 at this offset. Use format=base64 or a character boundary."
                ),
            }
            let len = bytes.len();
            ensure!(!bytes.contains(&0), "Binary data. Use format=base64.");
            (String::from_utf8(bytes)?, len)
        };
        let end = offset + read as u64;
        Ok(
            json!({"format":format,"data":data,"size":length,"offset":offset,
            "bytes_read":read,"next_offset":(end<length).then_some(end)}),
        )
    }

    fn hash(&mut self, cancel: &Generation) -> Result<Value> {
        let mut hash = blake3::Hasher::new();
        let mut remaining = self.before.len();
        ensure!(remaining <= MAX_FILE, "Hash limit is 4 GiB.");
        let mut buf = vec![0; BLOCK];
        while remaining > 0 {
            cancel.check(0)?;
            let n = remaining.min(BLOCK as u64) as usize;
            self.file.read_exact(&mut buf[..n])?;
            hash.update(&buf[..n]);
            remaining -= n as u64;
        }
        Ok(
            json!({"algorithm":"blake3","digest":hash.finalize().to_hex().as_str(),"bytes":self.before.len()}),
        )
    }

    fn equal(&mut self, other: &mut Self, cancel: &Generation) -> Result<bool> {
        let mut remaining = self.before.len();
        if remaining != other.before.len() {
            return Ok(false);
        }
        ensure!(remaining <= MAX_FILE, "Compare limit is 4 GiB per file.");
        let mut a = vec![0; BLOCK];
        let mut b = vec![0; BLOCK];
        while remaining > 0 {
            cancel.check(0)?;
            let n = remaining.min(BLOCK as u64) as usize;
            self.file.read_exact(&mut a[..n])?;
            other.file.read_exact(&mut b[..n])?;
            if a[..n] != b[..n] {
                return Ok(false);
            }
            remaining -= n as u64;
        }
        Ok(true)
    }
}

pub(super) fn run(
    first: &Target,
    second: Option<&Target>,
    tool: Tool,
    args: &Args,
    cancel: &Generation,
) -> Result<Value> {
    let mut file = first.open().context("Cannot open the indexed file")?;
    let result = match tool {
        Tool::Read => file.chunk(args)?,
        Tool::Hash => file.hash(cancel)?,
        Tool::Compare => {
            let mut other = second
                .expect("two paths")
                .open()
                .context("Cannot open the second indexed file")?;
            let same =
                file.before.dev() == other.before.dev() && file.before.ino() == other.before.ino();
            let identical = same || file.equal(&mut other, cancel)?;
            other.stable()?;
            json!({"equal":identical,"same_file":same,"left_bytes":file.before.len(),"right_bytes":other.before.len()})
        }
        _ => unreachable!("content tool"),
    };
    file.stable()?;
    Ok(result)
}
