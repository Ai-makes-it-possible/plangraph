//! Detect projection outages from the already published Keeper snapshot.
use super::{Context, Observation, Severity, Signal};
use crate::site::config::{expand, SiteConfig};
use serde::{de::IgnoredAny, Deserialize};
use serde_json::json;

pub(super) const ID: &str = "keeper.fleet-projection";
const SNAPSHOT_CAP: u64 = 256 * 1024 * 1024;

#[derive(Deserialize)]
struct Snapshot {
    generated: String,
    fleet_error: Option<String>,
    #[serde(rename = "items")]
    _items: Vec<IgnoredAny>,
}

/// Read a named, well-formed local publication before judging its projection.
fn snapshot(ctx: &Context<'_>) -> Result<(String, Snapshot, i64), String> {
    let site = SiteConfig::load(ctx.home)?;
    let path = expand(ctx.home, &site.paths.keeper_snapshot);
    let name = path
        .file_name()
        .and_then(|part| part.to_str())
        .ok_or("Keeper snapshot path is unreadable")?;
    let unreadable = || format!("Keeper snapshot {name} is unreadable");
    let bytes = ctx
        .probe
        .read_file_bounded(&path, SNAPSHOT_CAP)
        .map_err(|_| unreadable())?
        .ok_or_else(unreadable)?;
    let snapshot: Snapshot = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
    let published = chrono::DateTime::parse_from_rfc3339(&snapshot.generated)
        .map_err(|_| unreadable())?
        .timestamp_micros();
    if snapshot
        .fleet_error
        .as_deref()
        .is_some_and(|code| code != "projection_failed")
    {
        return Err(format!("{}: unknown fleet_error", unreadable()));
    }
    Ok((name.to_owned(), snapshot, published))
}

/// A readable publication is one complete observation of the same projection.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let (name, snapshot, _) = snapshot(ctx)?;
    let data =
        json!({"snapshot":name,"generated":snapshot.generated,"fleet_error":snapshot.fleet_error});
    let signals = if snapshot.fleet_error.is_some() {
        let mut signal = Signal::new(
            "projection_failed",
            Severity::Warn,
            &format!(
                "Keeper fleet projection failed in {name} at {}",
                snapshot.generated
            ),
        );
        signal.evidence = data.clone();
        vec![signal]
    } else {
        Vec::new()
    };
    Ok(Observation {
        signals,
        data,
        complete: true,
        blind: None,
    })
}

/// Hand off only the fixed projection log line to a scheduled, readable snapshot check.
pub(super) fn dedup_journal(ctx: &Context<'_>, rows: &mut Vec<Signal>) {
    if rows.iter().any(projection_log)
        && ctx
            .config
            .check
            .iter()
            .any(|check| check.id == ID && check.period > 0 && check.applies(ctx.roles))
    {
        if let Ok((_, observed, published)) = snapshot(ctx) {
            rows.retain(|signal| {
                !projection_log(signal)
                    || (observed.fleet_error.is_none()
                        && signal.evidence["latest_micros"]
                            .as_i64()
                            .is_none_or(|latest| latest > published))
            });
        }
    }
}

/// Match the warning that is emitted alongside the persisted failure marker.
fn projection_log(signal: &Signal) -> bool {
    let Some(line) = signal.evidence["text"].as_str() else {
        return false;
    };
    let line = line
        .strip_prefix("WARNING:plangraph.keeper.snapshot_io:")
        .unwrap_or(line);
    line.strip_prefix("Fleet snapshot projection failed: ")
        .and_then(|rest| rest.strip_suffix(": projection unavailable"))
        .is_some_and(|kind| {
            !kind.is_empty()
                && kind
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
}
