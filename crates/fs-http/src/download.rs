use crate::{
    BAD, Result,
    api::{Target, blocking},
    log::Meter,
    server::StateData,
};
use axum::{
    Extension,
    body::Body,
    extract::{Query, State},
    http::{
        HeaderMap, Method, StatusCode,
        header::{
            ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG,
            IF_RANGE, RANGE,
        },
    },
    response::{IntoResponse, Response},
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;
fn number(s: &str) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    let mut n = 0u64;
    for b in s.bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        n = n.saturating_mul(10).saturating_add(u64::from(b - b'0'));
    }
    Some(n)
}
fn range(h: &HeaderMap, len: u64) -> Option<(u64, u64)> {
    if h.get_all(RANGE).iter().count() != 1 || len == 0 {
        return None;
    }
    let Ok(header) = h.get(RANGE)?.to_str() else {
        return None;
    };
    let (unit, spec) = header.split_once('=')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (a, b) = spec.split_once('-')?;
    let start = if a.is_empty() {
        len.saturating_sub(number(b)?)
    } else {
        number(a)?
    };
    let end = if a.is_empty() || b.is_empty() {
        len - 1
    } else {
        number(b)?.min(len - 1)
    };
    (start <= end).then_some((start, end + 1))
}
pub(crate) async fn send(
    State(state): State<StateData>,
    Extension(meter): Extension<Meter>,
    Query(target): Query<Target>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response> {
    use std::os::unix::fs::MetadataExt;
    let file_path = blocking(move || target.open(&state, &meter)).await?;
    if !file_path.meta.is_file() {
        return Err(BAD);
    }
    let len = file_path.meta.len();
    let etag = format!(
        "\"{:x}-{:x}-{:x}-{:x}\"",
        file_path.meta.ino(),
        len,
        file_path.meta.mtime(),
        file_path.meta.mtime_nsec()
    );
    let partial =
        headers.contains_key(RANGE) && headers.get(IF_RANGE).is_none_or(|v| v == etag.as_str());
    let mut response = Response::builder()
        .header(ACCEPT_RANGES, "bytes")
        .header(ETAG, etag);
    let (start, end) = if partial {
        let Some((a, b)) = range(&headers, len) else {
            return Ok((
                StatusCode::RANGE_NOT_SATISFIABLE,
                [
                    (CONTENT_RANGE, format!("bytes */{len}")),
                    (ACCEPT_RANGES, "bytes".into()),
                ],
            )
                .into_response());
        };
        response = response
            .status(StatusCode::PARTIAL_CONTENT)
            .header(CONTENT_RANGE, format!("bytes {a}-{}/{len}", b - 1));
        (a, b)
    } else {
        (0, len)
    };
    let mime = mime_guess::from_path(&file_path.relative).first_or_octet_stream();
    let name = utf8_percent_encode(
        file_path.relative.rsplit('/').next().expect("file"),
        NON_ALPHANUMERIC,
    );
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        let mut file = tokio::fs::File::from_std(file_path.file);
        file.seek(std::io::SeekFrom::Start(start)).await?;
        Body::from_stream(ReaderStream::with_capacity(file.take(end - start), 131_072))
    };
    Ok(response
        .header(CONTENT_TYPE, mime.as_ref())
        .header(CONTENT_LENGTH, end - start)
        .header(
            CONTENT_DISPOSITION,
            format!("attachment; filename*=UTF-8''{name}"),
        )
        .body(body)
        .expect("encoded headers"))
}
