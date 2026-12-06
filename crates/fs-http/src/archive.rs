use crate::{
    BAD, BUSY, INTERNAL, LARGE, Result,
    access::{SafePath, resolve_allowed_path},
    api::blocking,
    log::Meter,
    server::StateData,
};
use axum::{
    Extension, Form, Json,
    body::{Body, Bytes},
    extract::{FromRequest, Request, State},
    response::Response,
};
use serde::Deserialize;
use std::io::{self, BufWriter, Write};
use tokio::sync::mpsc;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};
#[derive(Deserialize)]
struct Selection {
    root: u32,
    paths: Vec<String>,
}
#[derive(Deserialize)]
struct Web {
    root: u32,
    paths: String,
}
struct Pipe(mpsc::Sender<io::Result<Bytes>>);
impl Write for Pipe {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        for part in b.chunks(65536) {
            self.0
                .blocking_send(Ok(Bytes::copy_from_slice(part)))
                .map_err(|_| io::ErrorKind::BrokenPipe)?;
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn pack(
    files: Vec<SafePath>,
    alias: &str,
    pipe: Pipe,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut zip = ZipWriter::new_stream(BufWriter::with_capacity(65536, pipe));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut count = 0;
    for file in files {
        let name = if file.relative.is_empty() {
            alias.to_owned()
        } else {
            file.relative.clone()
        };
        let mut stack = vec![(file, name, None::<crate::access::Children>)];
        while let Some((mut p, name, children)) = stack.pop() {
            if let Some(mut names) = children {
                if let Some(child) = names.next() {
                    let child = child.map_err(|e| e.0.to_string())?;
                    let next = p.child(&child).map_err(|e| e.0.to_string())?;
                    let full = format!("{name}/{child}");
                    stack.push((p, name, Some(names)));
                    if let Some(c) = next {
                        stack.push((c, full, None));
                    }
                }
                continue;
            }
            count += 1;
            if count > 100_000 || name.len() > 4096 {
                return Err("archive limit".into());
            }
            if p.meta.is_dir() {
                zip.add_directory(format!("{name}/"), opts)?;
                let names = p.children().map_err(|e| e.0.to_string())?;
                stack.push((p, name, Some(names)));
            } else {
                let len = p.meta.len();
                zip.start_file(name, opts.large_file(len >= u64::from(u32::MAX)))?;
                if io::copy(&mut std::io::Read::take(&mut p.file, len), &mut zip)? != len {
                    return Err("file changed during transfer".into());
                }
            }
        }
    }
    let mut writer = zip.finish()?;
    writer.flush()?;
    Ok(())
}
pub(crate) async fn send(
    State(s): State<StateData>,
    Extension(m): Extension<Meter>,
    req: Request,
) -> Result<Response> {
    let mut selection = if req.headers().get("content-type").is_some_and(|v| {
        v.as_bytes()
            .starts_with(b"application/x-www-form-urlencoded")
    }) {
        let Form(w) = Form::<Web>::from_request(req, &()).await.map_err(|_| BAD)?;
        Selection {
            root: w.root,
            paths: serde_json::from_str(&w.paths).map_err(|_| BAD)?,
        }
    } else {
        Json::<Selection>::from_request(req, &())
            .await
            .map_err(|_| BAD)?
            .0
    };
    if selection.paths.is_empty() {
        return Err(BAD);
    }
    if selection.paths.len() > 128 {
        return Err(LARGE);
    }
    let permit = s.jobs.clone().try_acquire_owned().map_err(|_| BUSY)?;
    let root = s.root(selection.root)?.clone();
    let alias = root.alias.clone();

    let files = blocking(move || {
        selection.paths.sort();
        let mut files: Vec<SafePath> = vec![];
        for path in selection.paths {
            let p = resolve_allowed_path(&root, &path)?;
            if !files
                .iter()
                .any(|f| std::path::Path::new(&p.relative).starts_with(&f.relative))
            {
                files.push(p);
            }
        }
        Ok(files)
    })
    .await?;
    m.path(format!("{alias}/{} (ZIP)", files[0].relative));
    let (tx, rx) = mpsc::channel(4);
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        pack(files, &alias, Pipe(tx)).map_err(|e| io::Error::other(e.to_string()))
    });
    let stream = futures_util::stream::unfold((rx, Some(job)), |(mut rx, job)| async move {
        if let Some(b) = rx.recv().await {
            return Some((b, (rx, job)));
        }
        let result = job?
            .await
            .map_err(io::Error::other)
            .and_then(std::convert::identity);
        result.err().map(|e| (Err(e), (rx, None)))
    });
    Response::builder()
        .header("content-type", "application/zip")
        .header("content-disposition", "attachment; filename=Folira.zip")
        .body(Body::from_stream(stream))
        .map_err(|_| INTERNAL)
}
