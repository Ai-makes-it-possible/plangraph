//! The land-queue tick cannot read a source, or does not run.
use super::{Context, Observation, Severity, Signal};
use serde_json::{json, Value};

pub(super) const ID: &str = "landing.queue";
/// A tick older than this many seconds means the timer does not run.
const SILENT: i64 = 600;

/// One alarm while the last tick names an unreadable source or is missing, damaged or old.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let last = crate::land_queue::state::dir(ctx.home).join("last.json");
    let tick = std::fs::read(&last)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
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
            signal.evidence =
                json!({"at": at, "unreadable": unread, "file": "land-queue/last.json"});
            signal
        })
        .into_iter()
        .collect();
    Ok(Observation {
        signals,
        data: Value::Null,
        complete: true,
        blind: None,
    })
}
