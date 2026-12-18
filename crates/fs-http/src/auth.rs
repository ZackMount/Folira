use crate::{BAD, DENIED, Error, Result, server::StateData};
use axum::{
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rand::{Rng, rngs::OsRng};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::Mutex,
    time::Instant,
};
use subtle::ConstantTimeEq;
pub enum AuthMode {
    None,
    Pin(String),
    Basic { username: String, password: String },
}
#[must_use]
pub fn generate_pin() -> String {
    format!("{:06}", OsRng.gen_range(0..1_000_000))
}
pub(crate) fn random() -> String {
    blake3::Hash::from(OsRng.r#gen::<[u8; 32]>())
        .to_hex()
        .to_string()
}
pub(crate) struct Auth {
    mode: AuthMode,
    cookie: String,
    failures: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}
fn same(a: &str, b: &str) -> bool {
    blake3::hash(a.as_bytes())
        .as_bytes()
        .ct_eq(blake3::hash(b.as_bytes()).as_bytes())
        .into()
}
fn value<'a>(h: &'a HeaderMap, k: &str) -> Result<Option<&'a str>> {
    h.get(k).map(|v| v.to_str().map_err(|_| BAD)).transpose()
}
impl AuthMode {
    pub(crate) fn validate(&self) -> std::io::Result<()> {
        let valid = match self {
            AuthMode::None => true,
            AuthMode::Pin(p) => p.len() == 6 && p.bytes().all(|b| b.is_ascii_digit()),
            AuthMode::Basic { username, password } => {
                !username.trim().is_empty() && !username.contains(':') && !password.is_empty()
            }
        };
        if !valid {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Invalid HTTP credentials",
            ));
        }
        Ok(())
    }
}
impl Auth {
    pub fn new(mode: AuthMode) -> Self {
        Self {
            mode,
            cookie: format!("folira={}", random()),
            failures: Mutex::default(),
        }
    }
    fn verify(&self, h: &HeaderMap, ip: IpAddr) -> Result<bool> {
        let (pass, issue) = match &self.mode {
            AuthMode::None => return Ok(false),
            AuthMode::Basic { username, password } => (
                value(h, "authorization")?.is_some_and(|v| {
                    same(
                        v,
                        &format!(
                            "Basic {}",
                            STANDARD.encode(format!("{username}:{password}"))
                        ),
                    )
                }),
                false,
            ),
            AuthMode::Pin(pin) => {
                if value(h, "cookie")?
                    .is_some_and(|v| v.split(';').any(|p| same(p.trim(), &self.cookie)))
                {
                    return Ok(false);
                }
                (
                    value(h, "x-folira-pin")?.is_some_and(|v| same(v, pin)),
                    true,
                )
            }
        };
        let mut f = self.failures.lock().expect("attempts");
        f.retain(|_, v| v.0.elapsed().as_secs() < 60);
        if f.get(&ip).is_some_and(|v| v.1 >= 8) || f.len() >= 4096 {
            return Err(Error(StatusCode::TOO_MANY_REQUESTS));
        }
        if pass {
            f.remove(&ip);
            return Ok(issue);
        }
        if h.contains_key("authorization") || h.contains_key("x-folira-pin") {
            f.entry(ip).or_insert((Instant::now(), 0)).1 += 1;
        }
        Err(Error(StatusCode::UNAUTHORIZED))
    }
}
pub(crate) async fn guard(
    State(s): State<StateData>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_owned();
    let upload = path == "/api/upload";
    let head = req.method() == "HEAD";
    let ticket = s
        .log
        .begin(peer.ip(), req.method().to_string(), path.clone());
    let h = req.headers();
    let check = if h.get("host").is_none_or(|v| v != s.host.as_str()) {
        Err(BAD)
    } else if h
        .get("origin")
        .is_some_and(|v| v.as_bytes() != format!("http://{}", s.host).as_bytes())
        || h.get("sec-fetch-site")
            .is_some_and(|v| v != "same-origin" && v != "none")
    {
        Err(DENIED)
    } else if path == "/" || path == "/icon.svg" {
        Ok(false)
    } else {
        s.auth.verify(h, peer.ip())
    };
    req.extensions_mut().insert(ticket.meter.clone());
    let mut response = match check {
        Ok(issue) => {
            let mut r = next.run(req).await;
            if issue {
                r.headers_mut().insert(
                    header::SET_COOKIE,
                    format!("{}; Path=/api; HttpOnly; SameSite=Strict", s.auth.cookie)
                        .parse()
                        .expect("hex cookie"),
                );
            }
            r
        }
        Err(e) => {
            let mut r = e.into_response();
            if e.0 == StatusCode::UNAUTHORIZED && matches!(s.auth.mode, AuthMode::Basic { .. }) {
                r.headers_mut().insert(
                    header::WWW_AUTHENTICATE,
                    "Basic realm=\"Folira\", charset=\"UTF-8\""
                        .parse()
                        .expect("challenge"),
                );
            }
            r
        }
    };
    let h = response.headers_mut();
    for (k, v) in [
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
        (
            "content-security-policy",
            if path == "/" {
                "default-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'"
            } else if path == "/icon.svg" {
                "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'"
            } else {
                "default-src 'none'; sandbox; frame-ancestors 'none'"
            },
        ),
    ] {
        h.insert(k, v.parse().expect("static policy"));
    }
    ticket.track(response, upload, head)
}
