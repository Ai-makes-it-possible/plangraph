//! Replay authorized landing facts without inventing missing timings or work mode.
#[path = "landing_report_telemetry/read.rs"]
mod read;
use crate::feeder::SlowKeeper;
use chrono::{DateTime, Utc};
use read::{attempts, bound_head, ci_path, Envelope, Reference, Trace};
use serde_json::{json, Value};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

/// Render a live or offline version-one telemetry replay.
pub(super) fn run(keeper: &SlowKeeper<'_>, repo: &str, flags: &[String]) -> Result<Value, String> {
    let facts = read::load(keeper, repo, flags)?;
    let mut traces = facts
        .index
        .traces
        .iter()
        .map(|trace| replay(&facts, trace))
        .collect::<Result<Vec<_>, _>>()?;
    traces.sort_by_key(|trace| {
        (
            Reverse(stamp(&trace["landed_at"])),
            trace["batch_key"].as_str().unwrap_or("").to_owned(),
            trace["train_pr"].as_u64(),
            trace["heads"].to_string(),
        )
    });
    let latest: Vec<_> = traces
        .iter()
        .filter(|trace| !trace["merged_head"].is_null() && !trace["landed_at"].is_null())
        .take(10)
        .collect();
    let mut totals: BTreeMap<&str, i64> = BTreeMap::new();
    for trace in &latest {
        for (stage, ms) in trace["stage_ms"].as_object().into_iter().flatten() {
            *totals.entry(stage).or_default() += ms.as_i64().unwrap_or_default();
        }
    }
    let mut totals: Vec<_> = totals.into_iter().collect();
    totals.sort_by_key(|(stage, ms)| (Reverse(*ms), *stage));
    let observed: BTreeSet<_> = traces
        .iter()
        .filter_map(|row| row["work_mode"].as_str())
        .collect();
    let uncovered: Vec<_> = ["batch", "piecewise"]
        .into_iter()
        .filter(|mode| !observed.contains(mode))
        .collect();
    Ok(
        json!({"version":1,"repo":facts.repo,"actor":facts.index.actor,
        "since":facts.index.since,"until":facts.index.until,"traces":traces,
        "uncovered_modes":uncovered,"latest_landed_count":latest.len(),
        "latest_landed_stage_ms":totals,"latest_landed_slowest":totals.first()}),
    )
}

/// Parse observed RFC 3339 instants into UTC.
fn stamp(value: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

/// Add overlapping observations once and quarantine inconsistent terminal projections.
fn fold<K: Ord>(
    rows: impl IntoIterator<Item = Value>,
    identity: impl Fn(&Value) -> Option<K>,
    pending: impl Fn(&Value) -> bool,
    compatible: impl Fn(&Value, &Value) -> bool,
) -> (Vec<Value>, usize) {
    let mut current = BTreeMap::<K, Option<Value>>::new();
    for row in rows {
        let Some(id) = identity(&row) else {
            continue;
        };
        current
            .entry(id)
            .and_modify(|old| {
                let Some(prior) = old else {
                    return;
                };
                if prior == &row {
                    return;
                }
                if compatible(prior, &row) && pending(prior) != pending(&row) {
                    if pending(prior) {
                        *prior = row.clone();
                    }
                } else {
                    *old = None;
                }
            })
            .or_insert(Some(row));
    }
    let count = current.values().filter(|row| row.is_none()).count();
    (current.into_values().flatten().collect(), count)
}

/// Scope a timeline to the exact train and included parts.
fn replay(facts: &Envelope, trace: &Trace) -> Result<Value, String> {
    let show = trace
        .train_pr
        .and_then(|pr| facts.landing.get(&pr.to_string()));
    if let (Some(pr), Some(show)) = (trace.train_pr, show) {
        if !show["train"].is_null() && show["train"]["pr"].as_u64() != Some(pr) {
            return Err("landing train identity mismatch".into());
        }
        check_repo(facts, &show["train"])?;
    }
    let batch = trace
        .batch_key
        .as_deref()
        .or_else(|| show.and_then(|row| row["train"]["batch_key"].as_str()));
    let timeline = batch.and_then(|key| facts.landing.get(key));
    let train = timeline
        .map(|row| &row["train"])
        .filter(|row| !row.is_null())
        .or_else(|| show.map(|row| &row["train"]))
        .unwrap_or(&Value::Null);
    check_repo(facts, train)?;
    if train["batch_key"]
        .as_str()
        .is_some_and(|key| Some(key) != batch)
        || trace
            .train_pr
            .is_some_and(|pr| train["pr"].as_u64().is_some_and(|seen| seen != pr))
        || show.is_some_and(|row| {
            !row["train"].is_null()
                && !train.is_null()
                && ["head", "merge", "pr"]
                    .iter()
                    .any(|field| row["train"][field] != train[field])
        })
    {
        return Err("landing timeline identity mismatch".into());
    }
    let integration = train["head"].as_str();
    let merged = train["merge"].as_str();
    let parts = included_parts(train);
    if !parts.is_empty() && parts.iter().any(|part| !bound_head(trace, &part["head"]))
        || parts.is_empty() && integration.is_some_and(|head| !trace.heads.contains(head))
    {
        return Err("landing trace head mismatch".into());
    }
    let in_scope = |row: &Value| {
        row["head"].as_str().is_some_and(|head| {
            if row["batch_key"].as_str() == batch {
                trace.heads.contains(head) || Some(head) == integration || Some(head) == merged
            } else {
                parts.iter().any(|part| {
                    part["head"] == head
                        && part["items"]
                            .as_array()
                            .is_some_and(|items| items.contains(&row["batch_key"]))
                })
            }
        })
    };

    let refs: BTreeSet<_> = trace.receipts.iter().collect();
    let selected: Vec<_> = facts
        .receipts
        .iter()
        .filter(|row| refs.contains(&row.reference))
        .collect();
    for row in &selected {
        if row.facts["repo"]
            .as_str()
            .is_none_or(|repo| !repo.eq_ignore_ascii_case(&facts.repo))
            || !row.facts["head"].as_str().is_some_and(|head| {
                trace.heads.contains(head) || integration == Some(head) || merged == Some(head)
            })
        {
            return Err("landing receipt repository or head mismatch".into());
        }
    }
    let (owners, attempt_rows, modes) = attempts(facts, &selected, &parts, trace, timeline)?;
    let stage_receipts = selected
        .iter()
        .filter(|row| row.reference.kind == "stage")
        .map(|row| &row.facts);
    let job_receipts = selected
        .iter()
        .filter(|row| row.reference.kind == "ci")
        .flat_map(|row| rows(&row.facts, "jobs"));
    let stages = timeline
        .into_iter()
        .flat_map(|row| rows(row, "stages"))
        .chain(stage_receipts);
    let jobs = timeline
        .into_iter()
        .flat_map(|row| rows(row, "jobs"))
        .chain(job_receipts);
    let scoped = |observations: Vec<&Value>| -> Result<Vec<Value>, String> {
        for row in &observations {
            check_repo(facts, row)?;
        }
        Ok(observations
            .into_iter()
            .filter(|row| in_scope(row))
            .cloned()
            .collect())
    };
    let (stages, stage_conflicts) = fold(
        scoped(stages.collect())?,
        |row| {
            Some((
                row["batch_key"].as_str()?.to_owned(),
                row["head"].as_str()?.to_owned(),
                row["stage"].as_str()?.to_owned(),
                row["attempt"].as_u64()?,
            ))
        },
        |row| row["ended_at_ms"].is_null(),
        |left, right| left["started_at_ms"] == right["started_at_ms"],
    );
    let (jobs, job_conflicts) = fold(
        scoped(jobs.collect())?,
        |row| {
            Some((
                row["run_id"].as_u64()?,
                row["attempt"].as_u64()?,
                row["head"].as_str()?.to_owned(),
                row["job_id"].as_u64()?,
            ))
        },
        |row| row["conclusion"].is_null(),
        |left, right| {
            left["name"] == right["name"] && left["started_at_ms"] == right["started_at_ms"]
        },
    );

    let mode = (modes.len() == 1 && owners > 0).then(|| *modes.first().unwrap());
    let ready = ready_time(timeline, &stages, mode);
    let green = super::green_main(&json!({"train":train,"jobs":jobs}), &stages);
    let elapsed = ready
        .zip(green)
        .and_then(|(start, end)| end.checked_sub(start))
        .filter(|ms| *ms >= 0);
    let (stage_ms, covered, idle, unresolved) = stage_times(&stages, ready, green);
    let alerts: Vec<_> = selected.iter().filter(|receipt| receipt.reference.kind == "alert" &&
        (attempt_rows.iter().any(|row| row["attempt_id"] == receipt.facts["run_id"] && row["attempt_id"].is_string())
            || stages.iter().any(|row| row["producer_run"].is_string()
                && row["producer_run"] == receipt.facts["producer_run"]
                && row["producer"] == receipt.facts["producer"])))
        .map(|row| json!({"source":row.reference,"outcome":row.facts["outcome"],"action":row.facts["action"],
            "refusal":row.facts["refusal"],"at":row.facts["at"]})).collect();
    let conflicts = stage_conflicts + job_conflicts;
    let mut missing = BTreeSet::new();
    for (absent, reason) in [
        (mode.is_none(), "work_mode_unobserved"),
        (ready.is_none(), "ready_unobserved"),
        (green.is_none(), "main_green_unobserved"),
        (merged.is_none(), "merge_unobserved"),
        (covered.is_none(), "stage_timing_unobserved"),
        (idle.is_none(), "idle_unobserved"),
        (
            attempt_rows.iter().all(|row| row["usage"].is_null()),
            "usage_unobserved",
        ),
        (alerts.is_empty(), "alert_outcome_unobserved"),
        (conflicts > 0, "conflicting_terminal_observations"),
    ] {
        if absent {
            missing.insert(reason);
        }
    }
    let sources: Vec<&Reference> = refs.into_iter().collect();
    let slowest = stage_ms
        .iter()
        .max_by_key(|(name, ms)| (**ms, Reverse(*name)));
    let landed_at = stamp(&train["landed_at"]);
    Ok(json!({
        "batch_key":batch,"train_pr":trace.train_pr.or_else(|| train["pr"].as_u64()),
        "heads":trace.heads,"integration_head":integration,"merged_head":merged,"landed_at":landed_at,
        "included_parts":parts,"state":if merged.is_some() {"landed"} else if train["abandoned"] == true {"blocked"} else {"unlanded"},
        "work_mode":mode,"ready_at_ms":ready,"main_green_at_ms":green,"ready_to_green_ms":elapsed,
        "stages":stages,"jobs":jobs,"attempts":attempt_rows,"stage_ms":stage_ms,
        "known_stage_ms":covered,"idle_ms":idle,"unresolved_ms":unresolved,"slowest_stage":slowest,
        "ci_critical_path":ci_path(&jobs),"decision_wait_ms":decision_wait(&stages, ready),
        "deploy":train["deploy"],"alerts":alerts,"missing":missing,"conflicts":conflicts,"sources":sources
    }))
}

/// Reject contradictory repository identities before rendering any evidence.
fn check_repo(facts: &Envelope, value: &Value) -> Result<(), String> {
    if value["repo"]
        .as_str()
        .is_some_and(|repo| !repo.eq_ignore_ascii_case(&facts.repo))
    {
        return Err("landing telemetry repository mismatch".into());
    }
    Ok(())
}

/// Read a list from a producer's projection.
fn rows<'a>(value: &'a Value, name: &str) -> impl Iterator<Item = &'a Value> {
    value[name].as_array().into_iter().flatten()
}

/// Restrict included scope to recorded outcomes when present.
fn included_parts(train: &Value) -> Vec<&Value> {
    rows(train, "parts")
        .filter(|part| {
            train["included"].as_array().is_none_or(|included| {
                included.iter().any(|entry| {
                    entry == &part["pr"] || entry["pr"] == part["pr"] && part["pr"].is_number()
                })
            })
        })
        .collect()
}

/// Use explicit ready or the complete acceptance projection for the observed mode.
fn ready_time(timeline: Option<&Value>, stages: &[Value], mode: Option<&str>) -> Option<i64> {
    stages
        .iter()
        .filter(|row| row["stage"] == "ready")
        .filter_map(|row| row["ended_at_ms"].as_i64())
        .max()
        .or_else(|| {
            mode?;
            rows(timeline?, "accepts")
                .map(Value::as_i64)
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .max()
        })
}

/// Compute a union in milliseconds, preserving unknown timing separately.
fn union(mut ranges: Vec<(i64, i64)>) -> Option<i64> {
    ranges.sort_unstable();
    let (mut left, mut right) = *ranges.first()?;
    let mut sum = 0;
    for (start, end) in ranges.into_iter().skip(1) {
        if start > right {
            sum += right - left;
            (left, right) = (start, end);
        } else {
            right = right.max(end);
        }
    }
    Some(sum + right - left)
}

type StageTimes = (BTreeMap<String, i64>, Option<i64>, Option<i64>, Option<i64>);

/// Measure observed occupancy while retaining unexplained time inside the ready-to-green interval.
fn stage_times(stages: &[Value], ready: Option<i64>, green: Option<i64>) -> StageTimes {
    let mut by_stage = BTreeMap::<String, Vec<(i64, i64)>>::new();
    let mut within = Vec::new();
    for row in stages {
        let Some((start, end)) = interval(row) else {
            continue;
        };
        by_stage
            .entry(row["stage"].as_str().unwrap().to_owned())
            .or_default()
            .push((start, end));
        if let Some((ready, green)) = ready.zip(green) {
            let (left, right) = (start.max(ready), end.min(green));
            if left <= right {
                within.push((left, right));
            }
        }
    }
    let covered = union(by_stage.values().flatten().copied().collect());
    let idle = union(by_stage.get("idle").cloned().unwrap_or_default());
    let unresolved = ready.zip(green).and_then(|(start, end)| {
        (end >= start).then(|| end - start - union(within).unwrap_or_default())
    });
    let measured = by_stage
        .into_iter()
        .filter_map(|(name, spans)| union(spans).map(|ms| (name, ms)))
        .collect();
    (measured, covered, idle, unresolved)
}

/// Convert only complete, nonnegative interval observations.
fn interval(row: &Value) -> Option<(i64, i64)> {
    let start = row["started_at_ms"].as_i64()?;
    let end = row["ended_at_ms"].as_i64()?;
    (start >= 0 && end >= start).then_some((start, end))
}

/// Report an observed acceptance-to-GO wait when both boundaries exist.
fn decision_wait(stages: &[Value], ready: Option<i64>) -> Option<i64> {
    let ready = ready?;
    stages
        .iter()
        .filter(|row| row["stage"] == "go")
        .filter_map(|row| row["started_at_ms"].as_i64()?.checked_sub(ready))
        .filter(|ms| *ms >= 0)
        .min()
}
