use super::{
    ARCH, CURRENT_VERSION, UpdateEvent, UpdateFailureKind as Failure,
    http::{self, Reply},
    release::{Release, Source},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

const AUTO_TTL: i64 = 3600;
const API_TTL: i64 = 60;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trigger {
    Automatic,
    Manual,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    checked_at: i64,
    source: Source,
    release: Release,
}

#[derive(Default, Serialize, Deserialize)]
struct Cache {
    latest: Option<Saved>,
    manifest_until: i64,
    api_until: i64,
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

    fn hit(&self, now: i64, api_only: bool) -> Option<UpdateEvent> {
        let saved = self.latest.as_ref()?;
        let lifetime = if api_only { API_TTL } else { AUTO_TTL };
        if (api_only && saved.source != Source::Api)
            || !(0..lifetime).contains(&now.saturating_sub(saved.checked_at))
        {
            return None;
        }
        match saved.release.resolve(saved.source, CURRENT_VERSION, ARCH) {
            Ok(UpdateEvent::Available(info)) if info.files.is_none() => None,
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
        mut fetch: impl FnMut(Source) -> Result<Reply>,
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
            && let Some(event) = cache.hit(now(), false)
        {
            return event;
        }

        // A manual check always gets a chance to see a newly published manifest.
        // Only the API fallback shares a short cache across repeated clicks.
        let mut changed = false;
        let mut request = |source: Source| -> std::result::Result<UpdateEvent, Failure> {
            let stamp = now();
            if source == Source::Api
                && let Some(event) = cache.hit(stamp, true)
            {
                return Ok(event);
            }
            let until = match source {
                Source::Manifest => &mut cache.manifest_until,
                Source::Api => &mut cache.api_until,
            };
            if (1..=http::MAX_COOLDOWN).contains(&until.saturating_sub(stamp)) {
                return Err(Failure::Limited(*until));
            }

            let reply = fetch(source).map_err(|err| {
                crate::logging::warn("updater", &format!("{source:?} request failed: {err}"));
                Failure::Check
            })?;
            let stamp = now();
            if let Some(deadline) = reply.cooldown(stamp) {
                *until = deadline;
                changed = true;
                if reply.status != 200 {
                    crate::logging::warn(
                        "updater",
                        &format!("{source:?} HTTP {}, limited until {deadline}", reply.status),
                    );
                    return Err(Failure::Limited(deadline));
                }
            }
            if reply.status != 200 {
                if reply.status != 404 {
                    crate::logging::warn("updater", &format!("{source:?} HTTP {}", reply.status));
                }
                return Err(Failure::Http(reply.status));
            }
            let (release, event) = decode(source, &reply.body).map_err(|err| {
                crate::logging::warn("updater", &format!("{source:?} response rejected: {err}"));
                Failure::Invalid
            })?;
            cache.latest = Some(Saved {
                source,
                checked_at: stamp,
                release,
            });
            changed = true;
            Ok(event)
        };

        let result = match request(Source::Manifest) {
            Ok(event) => event,
            Err(first) => match request(Source::Api) {
                Ok(event) => event,
                Err(second) => failures(first, second),
            },
        };
        // Even a read-only profile keeps the retry deadline in this session.
        if changed && let Err(e) = cache.save(&self.path) {
            crate::logging::warn("updater", &format!("Unable to save update cache: {e}"));
        }
        result
    }
}

fn decode(source: Source, body: &[u8]) -> Result<(Release, UpdateEvent)> {
    let release: Release = serde_json::from_slice(body)?;
    let event = release.resolve(source, CURRENT_VERSION, ARCH)?;
    Ok((release, event))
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
