use super::{Backend, index::Index, schema::Args, stats::page};
use anyhow::{Context, Result};
use fs_events::{EventKind, Filter, LiveEvent, Origin, Source};
use fs_index::VolumeId;
use fs_query::executor::Generation;
use serde_json::{Value, json};

pub(super) fn denials(index: &Index<'_>, args: &Args, cancel: &Generation) -> Result<Value> {
    let mut items = Vec::new();
    let mut total = 0;
    for id in &index.enabled {
        let entries = index.catalog.volumes[id].coordinator.denials.entries();
        for chunk in entries.chunks(256) {
            cancel.check(0)?;
            for e in chunk {
                if !index.allows(&e.path) {
                    continue;
                }
                if total >= args.offset() && items.len() < args.limit() {
                    items.push(json!({
                        "path":e.path.to_string_lossy(), "reason":format!("{:?}", e.reason),
                        "missing":format!("{:?}", e.missing),"source":format!("{:?}", e.source),
                        "errno":e.errno_code(),"occurrences":e.occurrences,"last_seen_us":e.last_seen_us
                    }));
                }
                total += 1;
            }
        }
    }
    let (mut value, _) = page(args, total);
    value["items"] = Value::Array(items);
    Ok(value)
}

fn filter(args: &Args) -> Result<Filter> {
    let source = match args.text("source") {
        Some("journal") => Source::Journal,
        Some("io") => Source::Deep,
        _ => Source::Both,
    };
    let mask = if let Some(kind) = args.text("kind") {
        EventKind::ALL
            .iter()
            .find(|k| json!(k) == kind)
            .context("Unknown event kind.")?
            .bit()
    } else {
        0
    };
    Ok(Filter::new(
        source,
        mask,
        args.text("path").unwrap_or(""),
        args.flag("regex", false),
        args.text("process").unwrap_or(""),
    )?)
}

fn describe(sequence: u64, event: &LiveEvent) -> Value {
    let mut value = json!({"sequence":sequence,"timestamp_us":event.timestamp_us,
        "path":event.path.to_string_lossy(),"kind":event.kind});
    match &event.origin {
        Origin::Journal {
            before,
            after,
            replay,
            ..
        } => {
            value["source"] = "journal".into();
            value["before_bytes"] = json!(before);
            value["after_bytes"] = json!(after);
            value["replay"] = json!(replay);
        }
        Origin::Deep(process) => {
            value["source"] = "io".into();
            value["process"] = json!(process);
        }
    }
    value
}

pub(super) fn events(
    index: &Index<'_>,
    backend: &Backend,
    args: &Args,
    cancel: &Generation,
) -> Result<Value> {
    let filter = filter(args)?;
    let span = backend.events.read().expect("event store").retained();
    let mut before = args.number("before").map_or(span.end, |n| n.min(span.end));
    let start = args
        .number("after")
        .map_or(span.start, |seq| seq.saturating_add(1).max(span.start));
    let mut items = Vec::new();
    let mut gap = args
        .number("after")
        .is_some_and(|n| n.saturating_add(1) < span.start)
        || args.number("before").is_some_and(|n| n < span.start);
    let floor = start.max(before.saturating_sub(8192));
    while before > floor && items.len() < args.limit() {
        cancel.check(0)?;
        let store = backend.events.read().expect("event store");
        for _ in 0..128 {
            if before <= floor || items.len() >= args.limit() {
                break;
            }
            before -= 1;
            let Some(event) = store.get(before) else {
                gap = true;
                before = start;
                break;
            };
            if let Origin::Journal { volume, .. } = event.origin
                && !index.enabled.contains(&VolumeId(volume))
            {
                continue;
            }
            if !event
                .path
                .components()
                .any(|part| part == std::path::Component::ParentDir)
                && index.allows(&event.path)
                && filter.matches(&event)
            {
                items.push(describe(before, &event));
            }
        }
    }
    let mut response = json!({"items":items,"next_before":(before>start).then_some(before),
        "gap":gap,"incomplete":index.incomplete,"newest_sequence":items.first().map(|v|&v["sequence"]),
        "watching":!index.enabled.is_empty()});
    if index.access.folder.is_none() {
        response["journal_dropped"] = backend.journal.dropped().into();
    }
    Ok(response)
}
