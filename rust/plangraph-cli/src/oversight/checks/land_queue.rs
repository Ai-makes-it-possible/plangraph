//! The land-queue tick cannot read a source, or does not run.
use super::{Context, Observation, Severity, Signal};
use crate::land_queue::state;
use serde_json::{json, Value};

pub(super) const ID: &str = "landing.queue";
/// A tick older than this many seconds means the timer does not run.
const SILENT: i64 = 600;

/// Resolve the landing service environment in the order of its EnvironmentFile entries.
pub(super) fn settings(ctx: &Context<'_>) -> std::collections::BTreeMap<String, String> {
    let directory = ctx.home.join(".config/plangraph");
    let mut settings = ctx.env.clone();
    for name in ["render.env", "land-queue.env"] {
        if let Some(file) = ctx
            .probe
            .read_file(&directory.join(name))
            .ok()
            .flatten()
            .and_then(|bytes| crate::env::parse(std::str::from_utf8(&bytes).ok()?).ok())
        {
            settings.extend(file);
        }
    }
    settings
}

/// Raise one alarm when the configured timer is silent or names an unreadable source.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let settings = settings(ctx);
    let act = settings
        .get("PG_LAND_QUEUE_MODE")
        .is_some_and(|mode| mode == "act");
    let dir = state::dir(ctx.home);
    let (file, tick, malformed) = if act {
        (state::LIVE_TICK, state::live_observation(&dir), 0)
    } else {
        let (tick, malformed) = state::shadow_observation(&dir);
        (state::SHADOW_TICKS, tick, malformed)
    };
    let at = tick.as_ref().and_then(|tick| tick["at"].as_i64());
    let unread: Vec<&str> = tick
        .as_ref()
        .and_then(|tick| tick["unreadable"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let summary = match at {
        None => Some("land-queue has no readable record of a last tick".to_owned()),
        Some(at) if ctx.now.saturating_sub(at) > SILENT => Some(format!(
            "land-queue last ran {}s ago",
            ctx.now.saturating_sub(at)
        )),
        Some(_) if !unread.is_empty() => Some(format!(
            "land-queue queues nothing: cannot read {}",
            unread.join(", ")
        )),
        Some(_) => None,
    };
    let signals = summary
        .map(|summary| {
            let mut signal = Signal::new("", Severity::Warn, &summary);
            signal.evidence = json!({"at": at, "unreadable": unread, "file": format!("land-queue/{file}"),
                "malformed_lines": malformed});
            signal
        })
        .into_iter()
        .collect();
    Ok(Observation {
        signals,
        data: if malformed == 0 {
            Value::Null
        } else {
            json!({"not_checked":{"malformed_lines": malformed}})
        },
        complete: true,
        blind: None,
    })
}
