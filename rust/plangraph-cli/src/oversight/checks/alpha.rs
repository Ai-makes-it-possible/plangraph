//! Findings for writer intake and capacity left unused despite ready work.
use super::{Context, Observation};
use crate::feeder::KnownNames;
use crate::land::git;
use crate::oversight::{
    finding::{Severity, Signal},
    inbox::{entries, read_json},
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

#[path = "writer_balance.rs"]
mod writer_balance;

pub(in crate::oversight) const ID: &str = "alpha.intake";
const FIFTEEN_MINUTES: i64 = 900;

/// Project terminal writer rows and the feeder's latest continuous idle span into findings.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let repo = ctx
        .env
        .get("PG_ALPHA_REPO")
        .map_or(Path::new("."), Path::new);
    let state = ctx.home.join(".local/state/plangraph");
    let common = git::out(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let local_alpha = git::out(repo, &["rev-parse", "--verify", "refs/heads/alpha"]).ok();
    let remote_alpha = git::out(
        repo,
        &["rev-parse", "--verify", "refs/remotes/origin/alpha"],
    )
    .ok();
    // A registry that cannot be read is counted by the writer balance below.
    let known = ctx.known_names().unwrap_or_default();
    let mut signals = Vec::new();
    let mut starts = BTreeMap::<String, i64>::new();
    let mut invalid = 0;
    for path in entries(&state.join("runs"), true)? {
        let record = match read_json::<Value>(&path.join("record.json")) {
            Ok(Some(record)) => record,
            Ok(None) => continue,
            Err(_) => {
                invalid += 1;
                continue;
            }
        };
        if let (Some(host), Some(start)) = (record["host"].as_str(), record["started"].as_f64()) {
            let start = start as i64;
            let latest = starts
                .entry(crate::feeder::host_id(host, &known))
                .or_default();
            *latest = (*latest).max(start);
        }
        let intake = &record["alpha"];
        if intake.is_null() {
            continue;
        }
        let Some(head) = intake["writer"].as_str() else {
            invalid += 1;
            continue;
        };
        let verified = &intake["verification"];
        if verified["state"] == "red" {
            if let Some(check_head) = verified["head"].as_str() {
                let mut signal =
                    Signal::new(check_head, Severity::Warn, "joined alpha checks regressed");
                signal.evidence = verified.clone();
                signals.push(signal);
            } else {
                invalid += 1;
            }
        }
        let alpha = if intake["publication_error"].is_null() {
            remote_alpha.as_ref().or(local_alpha.as_ref())
        } else {
            remote_alpha.as_ref()
        };
        if alpha.is_some_and(|tip| git::is_ancestor(repo, head, tip).unwrap_or(false)) {
            continue;
        }
        let mut event = intake.clone();
        event["at"] = json!(record["ended"].as_f64().unwrap_or(0.0) as i64);
        if event["state"] != "conflict" {
            event["state"] = json!("pending");
        }
        if let Some(signal) = head_alarm(&event, ctx.now) {
            signals.push(signal);
        }
    }
    let pending = Path::new(&common).join("plangraph/alpha");
    for path in entries(&pending, false)? {
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let row = match read_json::<Value>(&path) {
            Ok(row) => row,
            Err(_) => {
                invalid += 1;
                continue;
            }
        };
        if let Some(row) = row {
            if row["state"] == "conflict" {
                let already_integrated = row["writer"]
                    .as_str()
                    .zip(local_alpha.as_deref())
                    .is_some_and(|(head, tip)| git::is_ancestor(repo, head, tip).unwrap_or(false));
                if !already_integrated {
                    signals.extend(head_alarm(&row, ctx.now));
                }
            }
        }
    }
    let idle = match writer_balance::observe(
        &crate::paths::config_from_env(ctx.home, ctx.env),
        repo,
        &state.join("host-ready"),
        &starts,
        &ctx.prior["idle_hosts"],
        ctx.now,
    ) {
        Ok((idle, missing)) => {
            invalid += missing;
            signals.extend(idle.values().filter_map(|row| idle_alarm(row, ctx.now)));
            json!(idle)
        }
        Err(_) => {
            invalid += 1;
            ctx.prior["idle_hosts"].clone()
        }
    };
    Ok(Observation {
        data: json!({"signals":signals.len(),"idle_hosts":idle}),
        signals,
        complete: invalid == 0,
        blind: (invalid > 0).then(|| format!("{invalid} malformed alpha intake observations")),
    })
}

/// Conflicts are immediate findings. Other pending writer heads get fifteen minutes.
fn head_alarm(row: &Value, now: i64) -> Option<Signal> {
    let writer = row["writer"].as_str()?;
    let reason = match row["state"].as_str()? {
        "conflict" => format!("writer {writer} conflicts with alpha {}", row["before"]),
        "pending" => {
            let age = now.saturating_sub(row["at"].as_i64().filter(|at| *at > 0)?);
            if age < FIFTEEN_MINUTES {
                return None;
            }
            format!("writer {writer} has spent {} min outside alpha", age / 60)
        }
        _ => return None,
    };
    let mut signal = Signal::new(writer, Severity::Warn, &reason);
    signal.evidence = row.clone();
    Some(signal)
}

/// Stored idle rows under the computers' current names, taken oldest sample first. Of the rows of
/// one computer the newest stays, and keeps the start of an older span that it continues: one
/// whose last sample is close enough to where the newer span starts.
pub(super) fn current_idle_rows(
    stored: impl IntoIterator<Item = (String, Value)>,
    known: &KnownNames,
) -> BTreeMap<String, Value> {
    let at = |row: &Value| row["at"].as_i64().unwrap_or(i64::MIN);
    let mut oldest_first: Vec<_> = stored.into_iter().collect();
    oldest_first.sort_by_key(|(_, row)| at(row));
    let mut rows = BTreeMap::<String, Value>::new();
    for (name, mut row) in oldest_first {
        let host = crate::feeder::host_id(&name, known);
        if let Some(older) = rows.get(&host) {
            let fresh = if row["loaded_host"].is_string() {
                600
            } else {
                300
            };
            if let (Some(since), Some(before)) = (row["since"].as_i64(), older["since"].as_i64()) {
                if since.saturating_sub(at(older)) <= fresh {
                    row["since"] = json!(since.min(before));
                }
            }
        }
        rows.insert(host, row);
    }
    for (host, row) in &mut rows {
        if row["host"].is_string() {
            row["host"] = json!(host);
        }
        if let Some(loaded) = row["loaded_host"].as_str() {
            row["loaded_host"] = json!(crate::feeder::host_id(loaded, known));
        }
    }
    rows
}

/// Use only a fresh capacity sample and raise a finding once idle capacity persists.
pub(super) fn idle_alarm(row: &Value, now: i64) -> Option<Signal> {
    let age = now.saturating_sub(row["since"].as_i64()?);
    let freshness = now.saturating_sub(row["at"].as_i64()?);
    let free = row["free"].as_u64()?;
    let loaded = row["loaded_host"].as_str();
    let (minimum_age, maximum_freshness) = loaded.map_or((FIFTEEN_MINUTES, 300), |_| (1800, 600));
    if age < minimum_age
        || !(0..=maximum_freshness).contains(&freshness)
        || row["ready"] != true
        || free == 0
    {
        return None;
    }
    let subject = row["host"].as_str().map_or_else(
        || "writer-places".into(),
        |host| format!("writer-places:{host}"),
    );
    let minutes = age / 60;
    let summary = loaded.map_or_else(
        || format!("{free} writer places idle with ready work for {minutes} min"),
        |host| format!("{free} writer places idle for {minutes} min while {host} is at capacity"),
    );
    let mut signal = Signal::new(&subject, Severity::Warn, &summary);
    signal.evidence = row.clone();
    Some(signal)
}

#[cfg(test)]
#[path = "alpha_tests.rs"]
mod tests;
