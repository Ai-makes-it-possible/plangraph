//! The feeder projection of canonical lifecycle state.

use crate::engine::Config;
use crate::host::Host;
use crate::record::{load_all, write_durable, Record};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// The existing ordering of legacy stops with no complete launch identity.
fn legacy_order(row: &Value) -> (u64, u64, &str) {
    (
        row["stopped_ts"].as_u64().unwrap_or(0),
        row["launch_ts"].as_u64().unwrap_or(0),
        row["session_name"].as_str().unwrap_or_default(),
    )
}

/// The canonical order used to select the newest stopped launch of a lane.
pub(crate) fn record_order(rec: &Record) -> (u64, u64, String) {
    (
        rec.resume_u64("stopped_ts")
            .or_else(|| rec.u64("stopped_ts"))
            .unwrap_or(0),
        rec.u64("ts").unwrap_or(0),
        rec.label(),
    )
}

/// Resolve compatible lane projections from the same canonical record.
fn body(rec: &Record, lane: &str, now: u64) -> Option<Value> {
    let state = if rec.stopped() {
        "stopped"
    } else if rec.resume_boundary_ns().is_some() {
        "running"
    } else {
        return None;
    };
    let handle = rec.resume_str("handle")?;
    Some(json!({
        "lane": lane, "state": state, "session_name": rec.label(), "agent": rec.agent().name(),
        "host": rec.str("host").map(str::to_owned).or_else(|| std::env::var("FLEET_LOCAL_HOST").ok()),
        "handle": handle, "head": rec.resume_str("head"), "round": rec.resume_round(),
        "stopped_ts": rec.resume_u64("stopped_ts").or_else(|| rec.u64("stopped_ts")),
        "launch_ts": rec.u64("ts"), "launch_run": rec.str("run_id"),
        "sequence": rec.sequence(), "ts": now
    }))
}

/// A newer launch wins; within one launch the lifecycle sequence orders even same-second writes.
fn should_write(theirs: &Value, ours: &Value) -> bool {
    let same = ["launch_ts", "launch_run", "session_name", "handle"]
        .into_iter()
        .all(|key| ours[key] == theirs[key]);
    if same {
        let old = theirs["sequence"].as_u64().unwrap_or(0);
        let current = ours["sequence"].as_u64().unwrap_or(0);
        return old < current
            || (old == current
                && ["state", "round", "head"]
                    .into_iter()
                    .any(|key| theirs[key] != ours[key]));
    }
    if theirs["sequence"].is_number() && ours["sequence"].is_number() {
        let (their_stop, their_launch, their_name) = legacy_order(theirs);
        let (our_stop, our_launch, our_name) = legacy_order(ours);
        return (our_launch, our_stop, our_name) > (their_launch, their_stop, their_name);
    }
    legacy_order(ours) > legacy_order(theirs)
}

/// Publish a changed stop or running receipt without overwriting a newer transition.
pub fn write_lane_resume(host: &mut dyn Host, cfg: &Config, rec: &Record, lane: &str) -> bool {
    let Some(body) = body(rec, lane, host.now()) else {
        return true;
    };
    let path = cfg.pr_dir.join(format!("{lane}.resume.json"));
    let previous = read(&path);
    if previous
        .as_ref()
        .is_some_and(|theirs| !should_write(theirs, &body))
    {
        return true;
    }
    let done = write_durable(&path, body.to_string().as_bytes());
    if let Err(e) = &done {
        host.log(&format!(
            "event=lane-record-failed name={} lane={lane} error={e}",
            rec.label()
        ));
    }
    done.is_ok()
}

/// Read a projection as JSON, leaving corrupt projections eligible for repair.
fn read(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Repair the latest eligible projection for every lane from stopped and acknowledged launches.
pub fn repair_lane_copies(host: &mut dyn Host, cfg: &Config) -> u32 {
    let mut latest = BTreeMap::<String, (Record, Value)>::new();
    for rec in load_all(&cfg.launch_dir) {
        let Some(lane) = rec.lane() else {
            continue;
        };
        let Some(next) = body(&rec, &lane, host.now()) else {
            continue;
        };
        if latest
            .get(&lane)
            .is_none_or(|(_, old)| should_write(old, &next))
        {
            latest.insert(lane, (rec, next));
        }
    }
    latest
        .into_iter()
        .filter(|(lane, (rec, _))| !write_lane_resume(host, cfg, rec, lane))
        .count() as u32
}
