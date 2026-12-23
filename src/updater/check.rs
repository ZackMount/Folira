use super::{
    ARCH, CURRENT_VERSION, REPO_URL, UpdateEvent, UpdateFailureKind as Failure,
    http::{self, Reply, Request},
    release::{self, Release, Source},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

const AUTO_TTL: i64 = 3600;
const API_TTL: i64 = 300;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trigger {
    Automatic,
    Manual,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Evidence {
    Release(Release),
    Page { tag: String, sums: Option<String> },
}

impl Evidence {
    fn matches_tag(&self, tag: &str) -> bool {
        match self {
            Self::Release(release) => release.matches_tag(tag),
            Self::Page { tag: observed, .. } => observed == tag,
        }
    }

    fn resolve(&self, source: Source, expected: Option<&str>) -> Result<UpdateEvent> {
        anyhow::ensure!(
            expected.is_none_or(|tag| self.matches_tag(tag)),
            "release tag changed"
        );
        match self {
            Self::Release(release) => release.resolve(source, CURRENT_VERSION, ARCH),
            Self::Page { tag, sums } => {
                anyhow::ensure!(source == Source::Manifest, "invalid page source");
                release::from_page(tag, sums.as_deref(), CURRENT_VERSION, ARCH)
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
struct ApiFailure {
    at: i64,
    status: Option<u16>,
}

impl ApiFailure {
    fn new(at: i64, reason: Failure) -> Self {
        Self {
            at,
            status: match reason {
                Failure::Http(code) => Some(code),
                Failure::Invalid => Some(200),
                _ => None,
            },
        }
    }
    fn reason(&self) -> Failure {
        match self.status {
            Some(200) => Failure::Invalid,
            Some(code) => Failure::Http(code),
            None => Failure::Check,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    checked_at: i64,
    source: Source,
    release: Evidence,
}

#[derive(Default, Serialize, Deserialize)]
struct Cache {
    latest: Option<Saved>,
    manifest_until: i64,
    api_until: i64,
    failed_api: Option<ApiFailure>,
}

impl Cache {
    fn load(path: &Path) -> Result<Self> {
        let file = match File::open(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            other => other?,
        };
        let mut bytes = Vec::new();
        file.take(2 * http::MAX_BYTES + 1).read_to_end(&mut bytes)?;
        anyhow::ensure!(
            bytes.len() as u64 <= 2 * http::MAX_BYTES,
            "oversized update cache"
        );
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn save(&self, path: &Path) -> Result<()> {
        crate::persistence::replace(path, &serde_json::to_vec(self)?)?;
        Ok(())
    }

    fn hit(&self, now: i64, api_only: bool, expected: Option<&str>) -> Option<UpdateEvent> {
        let saved = self.latest.as_ref()?;
        let lifetime = if api_only { API_TTL } else { AUTO_TTL };
        if (api_only && saved.source != Source::Api)
            || !(0..lifetime).contains(&now.saturating_sub(saved.checked_at))
        {
            return None;
        }
        match saved.release.resolve(saved.source, expected) {
            Ok(UpdateEvent::Available(info)) if !api_only && info.files.is_none() => None,
            Ok(event) => Some(event),
            Err(error) => {
                crate::logging::warn(
                    "updater",
                    &format!("Ignoring invalid cached release: {error}"),
                );
                None
            }
        }
    }
}

pub(super) struct Session {
    path: PathBuf,
    cache: Option<Cache>,
}

impl Session {
    pub fn new(home: &Path) -> Self {
        Self {
            path: home.join("Library/Caches/Folira/updates-v1.json"),
            cache: None,
        }
    }

    pub fn check(&mut self, trigger: Trigger) -> UpdateEvent {
        self.run(trigger, || chrono::Utc::now().timestamp(), http::fetch)
    }

    fn run(
        &mut self,
        trigger: Trigger,
        now: impl Fn() -> i64,
        mut fetch: impl FnMut(Request<'_>) -> Result<Reply>,
    ) -> UpdateEvent {
        let cache = self
            .cache
            .get_or_insert_with(|| match Cache::load(&self.path) {
                Ok(c) => c,
                Err(err) => {
                    crate::logging::warn(
                        "updater",
                        &format!("Ignoring unreadable update cache: {err}"),
                    );
                    Cache::default()
                }
            });
        if trigger == Trigger::Automatic
            && let Some(event) = cache.hit(now(), false, None)
        {
            return event;
        }

        let mut check = Check {
            cache,
            fetch: &mut fetch,
            now: &now,
            changed: false,
            tag: None,
        };
        let result = match check.public() {
            Ok(event) => event,
            Err(first) => match check.fallback() {
                Ok(event) => event,
                Err(Failure::Http(404))
                    if check.tag.is_some() && matches!(first, Failure::Http(404 | 410)) =>
                {
                    UpdateEvent::Failed(Failure::NoAsset)
                }
                Err(second) => failures(first, second),
            },
        };
        // Even a read-only profile keeps the retry deadline in this session.
        if check.changed
            && let Err(e) = cache.save(&self.path)
        {
            crate::logging::warn("updater", &format!("Unable to save update cache: {e}"));
        }
        result
    }
}

struct Check<'a> {
    cache: &'a mut Cache,
    fetch: &'a mut dyn FnMut(Request<'_>) -> Result<Reply>,
    now: &'a dyn Fn() -> i64,
    changed: bool,
    tag: Option<String>,
}

fn invalid(err: impl std::fmt::Display) -> Failure {
    crate::logging::warn("updater", &format!("Rejected release metadata: {err}"));
    Failure::Invalid
}

impl Check<'_> {
    fn get(&mut self, request: Request<'_>) -> Result<Reply, Failure> {
        let stamp = (self.now)();
        let until = if request == Request::Api {
            &mut self.cache.api_until
        } else {
            &mut self.cache.manifest_until
        };
        if (1..=http::MAX_COOLDOWN).contains(&until.saturating_sub(stamp)) {
            return Err(Failure::Limited(*until));
        }
        let reply = (self.fetch)(request).map_err(|err| {
            crate::logging::warn("updater", &format!("{request:?} request failed: {err}"));
            Failure::Check
        })?;
        if let Some(deadline) = reply.cooldown((self.now)()) {
            *until = deadline;
            self.changed = true;
            if reply.status != 200 {
                crate::logging::warn(
                    "updater",
                    &format!(
                        "{request:?} HTTP {}, limited until {deadline}",
                        reply.status
                    ),
                );
                return Err(Failure::Limited(deadline));
            }
        }
        Ok(reply)
    }

    fn save(&mut self, source: Source, release: Evidence) -> Result<UpdateEvent, Failure> {
        let event = release
            .resolve(source, self.tag.as_deref())
            .map_err(invalid)?;
        self.cache.latest = Some(Saved {
            source,
            checked_at: (self.now)(),
            release,
        });
        self.changed = true;
        Ok(event)
    }

    fn public(&mut self) -> Result<UpdateEvent, Failure> {
        let page = self.get(Request::Latest)?;
        let tag = page_tag(&page);
        if let Some(tag) = tag {
            self.tag = Some(tag.to_owned());
            // A restart after a failed asset fetch must not resurrect the
            // previous tag's cached "up to date" or installer.
            if self
                .cache
                .latest
                .as_ref()
                .is_some_and(|saved| !saved.release.matches_tag(tag))
            {
                self.cache.latest = None;
                self.changed = true;
            }
            let latest = release::stable_tag(tag).map_err(invalid)?;
            if latest
                .cmp_precedence(&release::version(CURRENT_VERSION).map_err(invalid)?)
                .is_le()
            {
                return self.save(
                    Source::Manifest,
                    Evidence::Page {
                        tag: tag.into(),
                        sums: None,
                    },
                );
            }
        }
        // Pin all requests to the observed tag, even if another release
        // is published between the version check and the asset download.
        let manifest = self.get(Request::Manifest(tag))?;
        let evidence = if matches!(manifest.status, 404 | 410)
            && let Some(tag) = tag
        {
            let sums = self.get(Request::Checksums(tag))?;
            let body = success(&sums)?;
            if body.len() > 8192 {
                return Err(invalid("oversized checksums"));
            }
            Evidence::Page {
                tag: tag.into(),
                sums: Some(std::str::from_utf8(body).map_err(invalid)?.to_owned()),
            }
        } else {
            Evidence::Release(serde_json::from_slice(success(&manifest)?).map_err(invalid)?)
        };
        self.save(Source::Manifest, evidence)
    }

    fn fallback(&mut self) -> Result<UpdateEvent, Failure> {
        let now = (self.now)();
        if let Some(event) = self.cache.hit(now, true, self.tag.as_deref()) {
            return Ok(event);
        }
        if let Some(last) = &self.cache.failed_api
            && (0..API_TTL).contains(&now.saturating_sub(last.at))
        {
            return Err(last.reason());
        }
        let result = self.get(Request::Api).and_then(|reply| {
            let release = serde_json::from_slice(success(&reply)?).map_err(invalid)?;
            self.save(Source::Api, Evidence::Release(release))
        });
        match result {
            Ok(_) => self.cache.failed_api = None,
            Err(Failure::Limited(_)) => (),
            Err(reason) => {
                self.cache.failed_api = Some(ApiFailure::new((self.now)(), reason));
                self.changed = true;
            }
        }
        result
    }
}

fn page_tag(page: &Reply) -> Option<&str> {
    if !matches!(page.status, 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let tag = page
        .redirect
        .as_deref()?
        .strip_prefix(REPO_URL)?
        .strip_prefix("/releases/tag/")?;
    release::stable_tag(tag).is_ok().then_some(tag)
}

fn success(reply: &Reply) -> Result<&[u8], Failure> {
    if reply.status == 200 {
        return Ok(&reply.body);
    }
    if reply.status != 404 {
        crate::logging::warn("updater", &format!("HTTP {}", reply.status));
    }
    Err(Failure::Http(reply.status))
}

fn failures(first: Failure, second: Failure) -> UpdateEvent {
    match (first, second) {
        (Failure::Http(404), Failure::Http(404)) => UpdateEvent::NotPublished,
        (Failure::Limited(a), Failure::Limited(b)) => {
            UpdateEvent::Failed(Failure::Limited(a.min(b)))
        }
        (_, limited @ Failure::Limited(_)) | (limited @ Failure::Limited(_), _) => {
            UpdateEvent::Failed(limited)
        }
        (f, Failure::Http(404)) | (_, f) => UpdateEvent::Failed(f),
    }
}

#[cfg(test)]
mod tests;
