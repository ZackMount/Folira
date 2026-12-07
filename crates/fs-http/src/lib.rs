#![forbid(unsafe_code)]
mod access;
mod api;
mod archive;
mod auth;
mod download;
mod log;
mod server;
mod upload;
pub use access::SharedRoot;
pub use api::{Item, SearchRequest, finish_search, search_candidates, search_index};
pub use auth::{AuthMode, generate_pin};
pub use log::{Outcome, Record, TransferLog};
pub use server::{Config, QrMatrix, Server, lan_address};

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::io;
#[derive(Debug, Clone, Copy)]
pub struct Error(pub StatusCode);
pub(crate) type Result<T> = std::result::Result<T, Error>;
const BAD: Error = Error(StatusCode::BAD_REQUEST);
const DENIED: Error = Error(StatusCode::FORBIDDEN);
const MISSING: Error = Error(StatusCode::NOT_FOUND);
pub const BUSY: Error = Error(StatusCode::SERVICE_UNAVAILABLE);
const LARGE: Error = Error(StatusCode::PAYLOAD_TOO_LARGE);
const INTERNAL: Error = Error(StatusCode::INTERNAL_SERVER_ERROR);
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::NotFound => MISSING,
            io::ErrorKind::PermissionDenied
            | io::ErrorKind::NotADirectory
            | io::ErrorKind::IsADirectory => DENIED,
            io::ErrorKind::InvalidInput => BAD,
            io::ErrorKind::StorageFull => Self(StatusCode::INSUFFICIENT_STORAGE),
            _ => {
                eprintln!("Folira HTTP I/O: {e}");
                INTERNAL
            }
        }
    }
}
impl From<rustix::io::Errno> for Error {
    fn from(e: rustix::io::Errno) -> Self {
        if e == rustix::io::Errno::LOOP {
            DENIED
        } else {
            io::Error::from(e).into()
        }
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, self.0.as_str().to_owned()).into_response()
    }
}
