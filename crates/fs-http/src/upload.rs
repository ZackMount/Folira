use crate::{
    BAD, BUSY, DENIED, Error, LARGE, Result,
    access::{STAGING, SafePath, component},
    api::{Target, blocking},
    auth::random,
    log::Meter,
    server::StateData,
};
use axum::{
    Extension, Json,
    extract::{Multipart, Query, State},
};
use rustix::fs::{self, AtFlags, Mode, OFlags};
use std::{path::Path, time::Duration};
use tokio::io::AsyncWriteExt;
struct Stage {
    dir: SafePath,
    name: String,
}
impl Drop for Stage {
    fn drop(&mut self) {
        if let Err(e) = fs::unlinkat(&self.dir.file, self.name.as_str(), AtFlags::empty()) {
            eprintln!("HTTP staging cleanup: {e}");
        }
    }
}
impl Stage {
    fn create(dir: SafePath) -> Result<(Self, tokio::fs::File)> {
        if !dir.meta.is_dir() {
            return Err(BAD);
        }
        let name = format!("{STAGING}{}", random());
        let fd = fs::openat(
            &dir.file,
            name.as_str(),
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?;
        Ok((Self { dir, name }, tokio::fs::File::from_std(fd.into())))
    }
    fn publish(&self, name: &str) -> Result<String> {
        let path = Path::new(name);
        let stem = path
            .file_stem()
            .and_then(std::ffi::OsStr::to_str)
            .ok_or(BAD)?;
        let ext = &name[stem.len()..];
        for i in 0..10000 {
            let dest = if i == 0 {
                name.to_owned()
            } else {
                format!("{stem} ({i}){ext}")
            };
            match fs::linkat(
                &self.dir.file,
                self.name.as_str(),
                &self.dir.file,
                dest.as_str(),
                AtFlags::empty(),
            ) {
                Ok(()) => return Ok(dest),
                Err(rustix::io::Errno::EXIST) => (),
                Err(e) => return Err(e.into()),
            }
        }
        Err(Error(axum::http::StatusCode::CONFLICT))
    }
}
pub(crate) async fn receive(
    State(s): State<StateData>,
    Extension(m): Extension<Meter>,
    Query(t): Query<Target>,
    req: axum::extract::Request,
) -> Result<Json<String>> {
    use axum::extract::FromRequest;
    if !s.upload || !s.root(t.root)?.allow_upload {
        return Err(DENIED);
    }
    let _permit = s.jobs.clone().try_acquire_owned().map_err(|_| BUSY)?;
    let cap = s.cap;
    let folder = format!("{}/{}", s.root(t.root)?.alias, t.path);
    if let Some(value) = req.headers().get("content-length") {
        let length: u64 = value.to_str().map_err(|_| BAD)?.parse().map_err(|_| BAD)?;
        if length > cap.saturating_add(65536) {
            return Err(LARGE);
        }
        m.total(Some(length));
    }
    let meter = m.clone();
    let dir = blocking(move || t.open(&s, &meter)).await?;
    let mut form = Multipart::from_request(req, &())
        .await
        .map_err(|e| Error(e.status()))?;
    let mut field = timed(form.next_field()).await?.ok_or(BAD)?;
    let name = field.file_name().ok_or(BAD)?.to_owned();
    if !component(&name) {
        return Err(BAD);
    }
    let folder = folder.trim_end_matches('/');
    m.path(format!("{folder}/{name}"));
    let (stage, mut file) = blocking(move || Stage::create(dir)).await?;
    let mut size = 0;
    while let Some(bytes) = timed(field.chunk()).await? {
        size += bytes.len() as u64;
        if size > cap {
            return Err(LARGE);
        }
        file.write_all(&bytes).await?;
        m.add(bytes.len());
    }
    drop(field);
    if timed(form.next_field()).await?.is_some() {
        return Err(BAD);
    }
    file.flush().await?;
    file.sync_all().await?;
    drop(file);
    m.total(Some(size));
    let saved = blocking(move || stage.publish(&name)).await?;
    m.path(format!("{folder}/{saved}"));
    Ok(Json(saved))
}
async fn timed<T>(
    f: impl Future<Output = std::result::Result<T, axum::extract::multipart::MultipartError>>,
) -> Result<T> {
    tokio::time::timeout(Duration::from_secs(60), f)
        .await
        .map_err(|_| Error(axum::http::StatusCode::REQUEST_TIMEOUT))?
        .map_err(|e| Error(e.status()))
}
