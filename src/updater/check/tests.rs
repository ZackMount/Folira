use super::{API_TTL, AUTO_TTL, Failure, Reply, Session, Source, Trigger, UpdateEvent, failures};
use crate::updater::{CURRENT_VERSION, tests::manifest};
use std::fs;

fn status(code: u16) -> Reply {
    Reply {
        status: code,
        ..Reply::default()
    }
}

fn reply(version: &str) -> Reply {
    Reply {
        body: serde_json::to_vec(&manifest(version)).unwrap(),
        ..status(200)
    }
}

fn legacy(version: &str) -> Reply {
    let mut obj = manifest(version);
    obj.as_object_mut().unwrap().remove("schema_version");
    for item in obj["assets"].as_array_mut().unwrap() {
        item.as_object_mut().unwrap().remove("digest");
    }
    Reply {
        body: serde_json::to_vec(&obj).unwrap(),
        ..status(200)
    }
}

fn limited(until: i64) -> Reply {
    Reply {
        remaining: Some(0),
        reset: Some(until),
        ..status(403)
    }
}

fn available(event: UpdateEvent, name: &str) {
    let UpdateEvent::Available(info) = event else {
        panic!("unexpected event {event:?}")
    };
    assert_eq!(info.version, name);
    assert!(info.files.is_some());
}

#[test]
fn primary_success_avoids_api_across_restarts_and_manual_refresh_is_immediate() {
    let home = tempfile::tempdir().unwrap();
    let trigger = Trigger::Automatic;
    let run = |now, mode, version: &str| {
        let mut session = Session::new(home.path());
        session.run(
            mode,
            || now,
            |source| {
                assert_eq!(source, Source::Manifest, "successful feed used API");
                assert_ne!(version, "CACHE", "unexpected download");
                Ok(reply(version))
            },
        )
    };
    available(run(1000, trigger, "8.0.0"), "8.0.0");
    available(run(1000 + AUTO_TTL - 1, trigger, "CACHE"), "8.0.0");
    available(run(1000 + AUTO_TTL, trigger, "8.0.1"), "8.0.1");
    available(run(1001 + AUTO_TTL, Trigger::Manual, "8.0.2"), "8.0.2");
    // Clock moved backwards. A future cache entry must not suppress a live check.
    available(run(1, trigger, "8.0.3"), "8.0.3");
}

#[test]
fn missing_invalid_and_offline_manifest_fall_back_to_legacy_api() {
    for status_code in [0, 200, 404, 410, 502] {
        let home = tempfile::tempdir().unwrap();
        let mut session = Session::new(home.path());
        let mut order = Vec::new();
        let event = session.run(
            Trigger::Manual,
            || 500,
            |source| {
                order.push(source);
                match source {
                    Source::Api => Ok(legacy("8.1.0")),
                    Source::Manifest if status_code == 0 => anyhow::bail!("network error"),
                    Source::Manifest if status_code == 200 => Ok(Reply {
                        body: b"<html>".to_vec(),
                        ..status(200)
                    }),
                    Source::Manifest => Ok(status(status_code)),
                }
            },
        );
        available(event, "8.1.0");
        assert_eq!(order, [Source::Manifest, Source::Api]);
        let event = session.run(
            Trigger::Manual,
            || 500 + API_TTL - 1,
            |source| {
                assert_eq!(source, Source::Manifest);
                Ok(status(404))
            },
        );
        available(event, "8.1.0");
        let event = session.run(
            Trigger::Manual,
            || 500 + API_TTL,
            |source| {
                Ok(match source {
                    Source::Manifest => status(404),
                    Source::Api => legacy("8.1.1"),
                })
            },
        );
        available(event, "8.1.1");
    }
}

#[test]
fn anonymous_quota_is_remembered_but_never_blocks_the_release_page() {
    let home = tempfile::tempdir().unwrap();
    let run = |now, manifest_ready| {
        Session::new(home.path()).run(
            Trigger::Manual,
            || now,
            |source| {
                Ok(match source {
                    Source::Manifest if manifest_ready => reply("8.1.1"),
                    Source::Manifest => status(404),
                    Source::Api if now == 500 => limited(900),
                    Source::Api if now >= 900 => legacy("8.1.2"),
                    Source::Api => panic!("API retried before reset"),
                })
            },
        )
    };
    for now in [500, 501, 815, 899] {
        assert_eq!(run(now, false), UpdateEvent::Failed(Failure::Limited(900)));
    }
    available(run(899, true), "8.1.1");
    available(run(900, false), "8.1.2");
}

#[test]
fn exhausted_last_success_and_independent_cdn_limits() {
    let home = tempfile::tempdir().unwrap();
    let mut session = Session::new(home.path());
    let blocked = |_: Source| -> anyhow::Result<Reply> { panic!("still cooling down") };
    let event = session.run(
        Trigger::Manual,
        || 100,
        |source| {
            Ok(match source {
                Source::Manifest => limited(900),
                Source::Api => Reply {
                    remaining: Some(0),
                    reset: Some(500),
                    ..legacy("8.0.0")
                },
            })
        },
    );
    available(event, "8.0.0");
    assert_eq!(
        session.run(Trigger::Manual, || 499, blocked),
        UpdateEvent::Failed(Failure::Limited(500))
    );
    let next = session.run(
        Trigger::Manual,
        || 500,
        |source| {
            assert_eq!(source, Source::Api);
            Ok(legacy("8.0.1"))
        },
    );
    available(next, "8.0.1");
}

#[test]
fn corrupted_truncated_forged_or_stale_cache_cannot_override_live_metadata() {
    let home = tempfile::tempdir().unwrap();
    let mut session = Session::new(home.path());
    let event = session.run(Trigger::Manual, || 100, |_| Ok(reply("8.2.0")));
    available(event, "8.2.0");
    let path = &session.path;
    let mut forged: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    forged["latest"]["release"]["assets"][0]["browser_download_url"] = "https://example.com".into();
    for bytes in [
        serde_json::to_vec(&forged).unwrap(),
        b"not json".to_vec(),
        vec![0; 1_100_000],
    ] {
        fs::write(path, bytes).unwrap();
        available(
            Session::new(home.path()).run(Trigger::Automatic, || 101, |_| Ok(reply("8.2.1"))),
            "8.2.1",
        );
    }
    let mut session = Session::new(home.path());
    let event = session.run(
        Trigger::Automatic,
        || 101 + AUTO_TTL,
        |_| anyhow::bail!("offline"),
    );
    assert_eq!(event, UpdateEvent::Failed(Failure::Check));
}

#[test]
fn read_only_profile_keeps_cooldown_in_memory() {
    let home = tempfile::tempdir().unwrap();
    fs::write(home.path().join("Library"), "blocked").unwrap();
    let mut session = Session::new(home.path());
    for stamp in [100, 101] {
        let event = session.run(
            Trigger::Manual,
            || stamp,
            |source| {
                Ok(match source {
                    Source::Manifest => status(404),
                    Source::Api if stamp == 100 => limited(300),
                    Source::Api => panic!("rate limit forgotten"),
                })
            },
        );
        assert_eq!(event, UpdateEvent::Failed(Failure::Limited(300)));
    }
}

#[test]
fn distinguish_unpublished_forbidden_corrupt_and_rate_limited() {
    assert_eq!(
        failures(Failure::Http(404), Failure::Http(404)),
        UpdateEvent::NotPublished
    );
    for (code, expected) in [
        (403, Failure::Http(403)),
        (429, Failure::Limited(260)),
        (200, Failure::Invalid),
        (503, Failure::Http(503)),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let event = Session::new(dir.path()).run(
            Trigger::Manual,
            || 200,
            |source| {
                Ok(match source {
                    Source::Manifest => status(404),
                    Source::Api => status(code),
                })
            },
        );
        assert_eq!(event, UpdateEvent::Failed(expected));
    }
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        Session::new(dir.path()).run(Trigger::Automatic, || 1000, |_| Ok(reply("0.1.9"))),
        UpdateEvent::UpToDate(CURRENT_VERSION.into())
    );
}
