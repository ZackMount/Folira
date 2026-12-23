use super::{
    API_TTL, AUTO_TTL, Failure, Reply, Request, Session, Source, Trigger, UpdateEvent, failures,
};
use crate::updater::{CURRENT_VERSION, tests::manifest};
use std::fs;

impl Session {
    fn via_feed(
        &mut self,
        trigger: Trigger,
        now: impl Fn() -> i64,
        mut fetch: impl FnMut(Source) -> anyhow::Result<Reply>,
    ) -> UpdateEvent {
        self.run(trigger, now, |request| match request {
            Request::Latest => Ok(status(404)),
            Request::Manifest(None) => fetch(Source::Manifest),
            Request::Api => fetch(Source::Api),
            _ => panic!("unexpected pinned download: {request:?}"),
        })
    }
}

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
        session.via_feed(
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
        let event = session.via_feed(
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
        let event = session.via_feed(
            Trigger::Manual,
            || 500 + API_TTL - 1,
            |source| {
                assert_eq!(source, Source::Manifest);
                Ok(status(404))
            },
        );
        available(event, "8.1.0");
        let event = session.via_feed(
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
        Session::new(home.path()).via_feed(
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
    let event = session.via_feed(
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
        session.via_feed(Trigger::Manual, || 499, blocked),
        UpdateEvent::Failed(Failure::Limited(500))
    );
    let next = session.via_feed(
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
    let event = session.via_feed(Trigger::Manual, || 100, |_| Ok(reply("8.2.0")));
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
            Session::new(home.path()).via_feed(Trigger::Automatic, || 101, |_| Ok(reply("8.2.1"))),
            "8.2.1",
        );
    }
    let mut session = Session::new(home.path());
    let event = session.via_feed(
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
        let event = session.via_feed(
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
        let event = Session::new(dir.path()).via_feed(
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
        Session::new(dir.path()).via_feed(Trigger::Automatic, || 1000, |_| Ok(reply("0.1.9"))),
        UpdateEvent::UpToDate(CURRENT_VERSION.into())
    );
}

fn page(tag: &str) -> Reply {
    Reply {
        redirect: Some(format!("{}/releases/tag/{tag}", super::REPO_URL)),
        ..status(302)
    }
}

fn sums(version: &str) -> Reply {
    let body = ["arm64", "x86_64"]
        .map(|arch| format!("{}  Folira-{version}-{arch}.dmg\n", "a".repeat(64)))
        .concat();
    Reply {
        body: body.into_bytes(),
        ..status(200)
    }
}

#[test]
fn current_or_older_release_only_needs_the_redirect_and_cached_startup_needs_nothing() {
    let home = tempfile::tempdir().unwrap();
    for version in ["0.1.9", "0.2.0", CURRENT_VERSION] {
        let mut requests = 0;
        let event = Session::new(home.path()).run(
            Trigger::Manual,
            || 1_000,
            |req| {
                assert_eq!(req, Request::Latest);
                requests += 1;
                Ok(page(&format!("v{version}")))
            },
        );
        assert_eq!(requests, 1);
        assert_eq!(event, UpdateEvent::UpToDate(CURRENT_VERSION.into()));
        assert_eq!(
            Session::new(home.path()).run(Trigger::Automatic, || 1_001, |_| panic!("cached")),
            event
        );
    }
}

#[test]
fn public_assets_are_pinned_to_the_tag_with_no_api_even_for_pre_manifest_releases() {
    for code in [200, 404, 410] {
        let home = tempfile::tempdir().unwrap();
        let mut count = 0;
        let event = Session::new(home.path()).run(
            Trigger::Manual,
            || 1_000,
            |req| {
                count += 1;
                Ok(match (count, req) {
                    (1, Request::Latest) => page("v8.1.0"),
                    (2, Request::Manifest(Some("v8.1.0"))) if code == 200 => reply("8.1.0"),
                    (2, Request::Manifest(Some("v8.1.0"))) => status(code),
                    (3, Request::Checksums("v8.1.0")) => sums("8.1.0"),
                    _ => panic!("unexpected request {req:?}"),
                })
            },
        );
        assert_eq!(count, if code == 200 { 2 } else { 3 });
        let UpdateEvent::Available(info) = &event else {
            panic!("{event:?}")
        };
        assert_eq!(info.version, "8.1.0");
        let files = info.files.as_ref().unwrap();
        assert!(files.dmg.sha256.is_some());
        assert!(
            files
                .dmg
                .download_url
                .ends_with(&format!("/v8.1.0/Folira-8.1.0-{}.dmg", super::ARCH))
        );
        assert!(
            files
                .checksums
                .download_url
                .ends_with("/v8.1.0/SHA256SUMS.txt")
        );
        assert_eq!(
            Session::new(home.path()).run(Trigger::Automatic, || 1_001, |_| panic!("cached")),
            event
        );
    }
}

#[test]
fn invalid_redirects_use_the_fixed_manifest_endpoint_and_never_follow_arbitrary_links() {
    for url in [
        "https://example.com/ZackMount/Folira/releases/tag/v1.0.0",
        "https://github.com/ZackMount/Another/releases/tag/v0.1.2",
        "https://github.com/ZackMount/Folira/releases/tag/v1.0.0-rc.1",
        "https://github.com/ZackMount/Folira/releases/tag/v01.0.0",
        "https://github.com/ZackMount/Folira/releases/tag/v1.2.0?foo=bar",
        "https://github.com/ZackMount/Folira/releases/tag/v0.1.2/extra",
        "https://github.com/ZackMount/Folira/releases/tag/v0.1.2%2f..",
        "https://github.com/ZackMount/Folira/releases/tag/v0.1.2+build",
        "",
    ] {
        let home = tempfile::tempdir().unwrap();
        available(
            Session::new(home.path()).run(
                Trigger::Manual,
                || 1_000,
                |req| {
                    Ok(match req {
                        Request::Latest => Reply {
                            redirect: Some(url.into()),
                            ..status(302)
                        },
                        Request::Manifest(None) => reply("8.0.0"),
                        _ => panic!("{url} => {req:?}"),
                    })
                },
            ),
            "8.0.0",
        );
    }
}

#[test]
fn different_release_or_bad_checksums_never_authorize_installation() {
    for missing in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let mut session = Session::new(home.path());
        let event = session.run(
            Trigger::Manual,
            || 100,
            |req| {
                Ok(match req {
                    Request::Latest => page("v8.0.0"),
                    Request::Manifest(_) if missing => status(404),
                    Request::Manifest(_) => reply("8.0.1"),
                    Request::Checksums(_) if missing => sums("8.0.2"),
                    Request::Api => legacy("8.0.3"),
                    Request::Checksums(_) => {
                        panic!("invalid metadata must not downgrade to checksums")
                    }
                })
            },
        );
        assert_eq!(event, UpdateEvent::Failed(Failure::Invalid));
        assert!(session.cache.as_ref().unwrap().latest.is_none());
    }
}

#[test]
fn fallback_failures_have_a_budget_across_restarts_but_never_block_the_public_page() {
    for code in [200, 403, 404, 502] {
        let home = tempfile::tempdir().unwrap();
        let mut calls = 0;
        let mut check = |at, recovered| {
            Session::new(home.path()).run(
                Trigger::Manual,
                || at,
                |req| {
                    Ok(match req {
                        Request::Latest if recovered => page("v8.1.0"),
                        Request::Manifest(Some("v8.1.0")) => reply("8.1.0"),
                        Request::Api => {
                            calls += 1;
                            status(code)
                        }
                        _ => status(404),
                    })
                },
            )
        };
        let original = check(1_000, false);
        for offset in 1..API_TTL {
            assert_eq!(check(1_000 + offset, false), original);
        }
        available(check(1_000 + API_TTL - 1, true), "8.1.0");
        assert_eq!(check(1_000 + API_TTL, false), original);
        assert_eq!(calls, 2);
    }
}

#[test]
fn interrupted_publication_expires_a_previous_tag_and_recovers_without_waiting_for_the_api() {
    let home = tempfile::tempdir().unwrap();
    let issue = |at, mode, tag, ready| {
        Session::new(home.path()).run(
            mode,
            || at,
            |req| {
                Ok(match req {
                    Request::Latest => page(tag),
                    Request::Manifest(Some("v8.0.0")) if ready => reply("8.0.0"),
                    Request::Api if at != 2 => panic!("unexpected API call on retry"),
                    _ => status(404),
                })
            },
        )
    };
    assert_eq!(
        issue(1, Trigger::Automatic, "v0.2.0", false),
        UpdateEvent::UpToDate(CURRENT_VERSION.into())
    );
    assert_eq!(
        issue(2, Trigger::Manual, "v8.0.0", false),
        UpdateEvent::Failed(Failure::NoAsset)
    );
    assert_eq!(
        issue(3, Trigger::Automatic, "v8.0.0", false),
        UpdateEvent::Failed(Failure::NoAsset)
    );
    available(issue(4, Trigger::Manual, "v8.0.0", true), "8.0.0");
}
