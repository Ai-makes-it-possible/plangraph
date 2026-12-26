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

/// The launch order shared by admission and new-format marker projection.
pub(crate) fn launch_order(rec: &Record) -> (u64, String, String) {
    order(rec.u64("ts"), rec.label(), rec.str("run_id"))
}

/// Order genuine launches without using the time a predecessor happened to stop.
fn order(ts: Option<u64>, name: String, run: Option<&str>) -> (u64, String, String) {
    (ts.unwrap_or(0), name, run.unwrap_or_default().to_owned())
}

/// Resolve the runtime's host identity for launch records that did not save it.
fn local_host() -> Option<String> {
    std::env::var("FLEET_LOCAL_HOST")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let host = std::fs::read_to_string("/proc/sys/kernel/hostname").ok()?;
            let host = host.trim();
            (!host.is_empty()).then(|| host.to_owned())
        })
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
        "host": rec.str("host").map(str::to_owned).or_else(local_host),
        "handle": handle, "head": rec.resume_str("head"), "round": rec.resume_round(),
        "stopped_ts": rec.resume_u64("stopped_ts").or_else(|| rec.u64("stopped_ts")),
        "launch_ts": rec.u64("ts"), "launch_run": rec.str("run_id"),
        "sequence": rec.sequence(), "ts": now
    }))
}

/// A newer launch wins; within one launch the lifecycle sequence orders even same-second writes.
fn should_write(theirs: &Value, ours: &Value) -> bool {
    let legacy = theirs["sequence"].is_null() && theirs["launch_run"].is_null();
    let same = ["launch_ts", "session_name", "handle"]
        .into_iter()
        .all(|key| ours[key] == theirs[key])
        && (ours["launch_run"] == theirs["launch_run"] || legacy);
    if same {
        let old = theirs["sequence"].as_u64().unwrap_or(0);
        let current = ours["sequence"].as_u64().unwrap_or(0);
        let changed = ["state", "round", "head"]
            .into_iter()
            .any(|key| theirs[key] != ours[key]);
        let recovered_host = theirs["host"].is_null() && ours["host"].is_string();
        return legacy || old < current || (old == current && (changed || recovered_host));
    }
    let comparable_launches = theirs["sequence"].is_number()
        || (ours["state"] == "running" && theirs["launch_ts"].is_number());
    if comparable_launches {
        let marker_order = |row: &Value| {
            order(
                row["launch_ts"].as_u64(),
                row["session_name"].as_str().unwrap_or_default().to_owned(),
                row["launch_run"].as_str(),
            )
        };
        return marker_order(ours) > marker_order(theirs);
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
