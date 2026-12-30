//! Verified landing membership sourced from bounded first-parent forge lookups.
use super::{
    database::{database_error, query, table_exists},
    git, plan_items,
    sources::{Source, State},
    timestamp, Arrival,
};
use crate::ci_watch::github::same_repository;
use crate::keeper_policy::merged_pr_batch::telemetry_associations;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant},
};

#[path = "landing_attempts.rs"]
mod attempts;
pub(super) use attempts::pending;
#[path = "page_landing_branch.rs"]
mod branch;
pub(super) use branch::{branches, move_envelopes};

pub(super) struct Observation {
    sha: String,
    at: i64,
    membership: Result<Value, &'static str>,
    times: Option<Times>,
}

/// When one pull request was opened, ready for review and merged.
struct Times {
    pr: u64,
    opened: i64,
    ready: i64,
    merged: i64,
}

/// Read the three times of a verified association; one missing time gives no measurement.
fn times(pr: &Value) -> Option<Times> {
    let at = |field: &str| pr[field].as_str().and_then(|value| timestamp(value).ok());
    Some(Times {
        pr: pr["number"].as_u64()?,
        opened: at("opened_at")?,
        ready: at("ready_at")?,
        merged: at("merged_at")?,
    })
}

/// Establish the branch measured by the protected main queue.
fn main_reference(reference: &str) -> bool {
    matches!(
        reference,
        "main" | "refs/heads/main" | "origin/main" | "refs/remotes/origin/main"
    ) || (reference == "HEAD"
        && git(&["symbolic-ref", "--quiet", "HEAD"])
            .is_ok_and(|head| head.trim() == "refs/heads/main"))
}

/// Resolve external evidence outside the database transaction.
pub(super) fn collect(
    repo: &str,
    project: &str,
    reference: &str,
    arrivals: &[Arrival],
    retries: &[Arrival],
) -> (Vec<Observation>, BTreeSet<&'static str>) {
    let (answers, reasons) = if main_reference(reference) {
        let mut seen = BTreeSet::new();
        let shas: Vec<_> = retries
            .iter()
            .chain(arrivals)
            .map(|row| row.sha.as_str())
            .filter(|sha| seen.insert(*sha))
            .collect();
        telemetry_associations(
            Path::new("gh"),
            repo,
            &shas,
            retries.len(),
            Instant::now() + Duration::from_secs(20),
        )
    } else {
        (BTreeMap::new(), BTreeSet::new())
    };
    (
        observations(repo, project, arrivals, retries, &answers),
        reasons,
    )
}

/// Match exact forge answers to the selected first-parent commits.
fn observations(
    repo: &str,
    project: &str,
    arrivals: &[Arrival],
    retries: &[Arrival],
    answers: &BTreeMap<String, Value>,
) -> Vec<Observation> {
    let mut seen = BTreeSet::new();
    retries
        .iter()
        .chain(arrivals)
        .filter(|row| seen.insert(&row.sha))
        .map(|arrival| {
            let answer = answers.get(&arrival.sha);
            Observation {
                sha: arrival.sha.clone(),
                at: arrival.at,
                membership: match answer {
                    None => Err("queue_association_unavailable"),
                    Some(row) if row.is_null() => Err("no_merged_pr"),
                    Some(row) => envelope(repo, project, arrival, row),
                },
                times: answer.and_then(times),
            }
        })
        .collect()
}

/// Whether the forge answered for any commit this tick asked about.
pub(super) fn state(reference: &str, observations: &[Observation]) -> Source {
    let failed = |row: &Observation| row.membership == Err("queue_association_unavailable");
    let state = if !main_reference(reference) {
        State::NotSet
    } else if !observations.is_empty() && observations.iter().all(failed) {
        State::Unreadable
    } else {
        State::Ok
    };
    Source::new("forge_lookup", state)
}

/// Keep original PR and landed identities separate and limit attribution to the observed topology.
fn envelope(
    repo: &str,
    project: &str,
    arrival: &Arrival,
    pr: &Value,
) -> Result<Value, &'static str> {
    let at = pr["merged_at"]
        .as_str()
        .and_then(|value| timestamp(value).ok())
        .filter(|at| *at >= 0)
        .ok_or("queue_merge_time_unobserved")?;
    let number = pr["number"].as_u64().ok_or("queue_pr_missing")?;
    let head = pr["head"]["sha"].as_str().ok_or("queue_head_missing")?;
    let parents = arrival
        .members
        .iter()
        .find(|(sha, _)| sha == &arrival.sha)
        .map_or(&[][..], |(_, parents)| parents.as_slice());
    let (mode, items, commits) = match parents {
        [base, second] if second == head => (
            "merge",
            plan_items(&format!("{base}..{head}"), project).ok(),
            arrival.commits.checked_sub(1),
        ),
        [_] if arrival.commits == 1 && pr["commit_count"] == 1 => {
            ("single_commit", Some(arrival.items.clone()), Some(1))
        }
        _ => ("topology_unknown", None, None),
    };
    let items = items.map(|keys| keys.into_iter().collect::<BTreeSet<_>>());
    // The review times live beside the envelope, so stored envelopes stay equal to new ones.
    let mut receipt = pr.clone();
    if let Some(fields) = receipt.as_object_mut() {
        fields.remove("opened_at");
        fields.remove("ready_at");
    }
    Ok(json!({
        "version":1,"repo":repo,"destination":"refs/heads/main","landed_sha":arrival.sha,
        "source":"protected_queue","mode":mode,"merged_at":pr["merged_at"],"landed_at":at,
        "base_sha":parents.first(),"tested_head":null,"part_count":1,
        "parts":[{"pr":number,"head":head,"items":items,"commits":commits,"source_receipt":receipt}],
        "queue_check":null,"queue_check_gap":"queue_check_unobserved",
    }))
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS throughput_landing_membership(
    repo TEXT NOT NULL, landed_sha TEXT NOT NULL, landed_at INTEGER NOT NULL,
    digest TEXT NOT NULL, envelope TEXT NOT NULL, PRIMARY KEY(repo,landed_sha)
);
CREATE TABLE IF NOT EXISTS throughput_landing_membership_gap(
    repo TEXT NOT NULL, landed_sha TEXT NOT NULL, observed_at INTEGER NOT NULL,
    reason TEXT NOT NULL, PRIMARY KEY(repo,landed_sha)
);
CREATE TABLE IF NOT EXISTS throughput_pr_time(
    repo TEXT NOT NULL, pr INTEGER NOT NULL, landed_sha TEXT NOT NULL,
    opened INTEGER NOT NULL, ready INTEGER NOT NULL, merged INTEGER NOT NULL,
    PRIMARY KEY(repo,pr)
);";

/// Sort object keys while preserving the ordered part roster and other arrays.
pub(super) fn canonical(envelope: &Value) -> String {
    let mut value = envelope.clone();
    value.sort_all_objects();
    value.to_string()
}

/// Retain earlier immutable exports serialized with different JSON map ordering.
fn equivalent(old: &str, current: &Value) -> bool {
    let Ok(mut old) = serde_json::from_str::<Value>(old) else {
        return false;
    };
    let mut current = current.clone();
    branch::omit(&mut old);
    if let (Some(old_name), Some(current_name)) = (old["repo"].as_str(), current["repo"].as_str()) {
        if same_repository(old_name, current_name) {
            current["repo"] = old["repo"].clone();
        }
    }
    if old["source"] == "protected_queue"
        && old["parts"][0]["source_receipt"]["commit_count"].is_null()
        && current["parts"][0]["source_receipt"].is_object()
    {
        current["parts"][0]["source_receipt"]
            .as_object_mut()
            .unwrap()
            .remove("commit_count");
        omit_unproved_linear_attribution(&mut old);
        omit_unproved_linear_attribution(&mut current);
    }
    canonical(&old) == canonical(&current)
}

/// An older one-parent receipt without the original PR's size leaves its range unknown.
fn omit_unproved_linear_attribution(row: &mut Value) {
    if row["mode"] == "single_commit"
        && row["parts"][0]["source_receipt"]["commit_count"] != 1
        && row["parts"][0].is_object()
    {
        row["mode"] = json!("topology_unknown");
        row["parts"][0]["items"] = Value::Null;
        row["parts"][0]["commits"] = Value::Null;
    }
}

/// Keep the first immutable envelope and expose subsequent contradictions as gaps.
pub(super) fn store(
    db: &Connection,
    repo: &str,
    observations: &[Observation],
    selected: &[String],
) -> rusqlite::Result<()> {
    db.execute_batch(SCHEMA)?;
    db.execute_batch(branch::SCHEMA)?;
    attempts::ensure_schema(db)?;
    for table in [
        "throughput_landing_membership",
        "throughput_landing_membership_gap",
        "throughput_pr_time",
    ] {
        super::repository_move::index_keys(db, table)?;
    }
    let mut legacy = db.prepare(
        "SELECT EXISTS(SELECT 1 FROM landing WHERE repo COLLATE NOCASE=?1 AND landed_sha=?2
        AND json_array_length(parts)>1)",
    )?;
    let mut insert =
        db.prepare("INSERT OR IGNORE INTO throughput_landing_membership VALUES(?1,?2,?3,?4,?5)")?;
    let mut prior = db.prepare(
        "SELECT envelope,digest FROM throughput_landing_membership WHERE repo COLLATE NOCASE=?1 AND landed_sha=?2",
    )?;
    let mut gap = db.prepare(
        "INSERT INTO throughput_landing_membership_gap VALUES(?1,?2,?3,?4)
        ON CONFLICT DO UPDATE SET observed_at=excluded.observed_at,reason=excluded.reason
        WHERE throughput_landing_membership_gap.reason!='membership_conflict'",
    )?;
    let mut clear = db.prepare(
        "DELETE FROM throughput_landing_membership_gap
        WHERE repo COLLATE NOCASE=?1 AND landed_sha=?2 AND reason!='membership_conflict'",
    )?;
    let mut time =
        db.prepare("INSERT OR IGNORE INTO throughput_pr_time VALUES(?1,?2,?3,?4,?5,?6)")?;
    for observation in observations {
        let sha = &observation.sha;
        // One pull request has one set of times, however often and for however many items.
        if let Some(t) = &observation.times {
            time.execute(params![repo, t.pr, sha, t.opened, t.ready, t.merged])?;
        }
        if legacy.query_row(params![repo, sha], |row| row.get::<_, bool>(0))? {
            gap.execute(params![repo, sha, observation.at, "membership_unknown"])?;
            continue;
        }
        match &observation.membership {
            Ok(verified) => {
                use rusqlite::OptionalExtension;
                let mut envelope = verified.clone();
                branch::omit(&mut envelope);
                let bytes = canonical(&envelope);
                let digest = format!("{:x}", Sha256::digest(bytes.as_bytes()));
                let stored: Option<(String, String)> = prior
                    .query_row(params![repo, sha], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()?;
                let Some((stored, stored_digest)) = stored else {
                    insert.execute(params![
                        repo,
                        sha,
                        envelope["landed_at"].as_i64(),
                        digest,
                        bytes
                    ])?;
                    branch::enrich(db, repo, sha, verified)?;
                    clear.execute(params![repo, sha])?;
                    continue;
                };
                if stored_digest == digest || equivalent(&stored, &envelope) {
                    branch::enrich(db, repo, sha, verified)?;
                    clear.execute(params![repo, sha])?;
                } else {
                    gap.execute(params![repo, sha, observation.at, "membership_conflict"])?;
                }
            }
            Err(reason) => {
                if !prior.exists(params![repo, sha])? {
                    gap.execute(params![repo, sha, observation.at, reason])?;
                }
            }
        }
    }
    attempts::record(
        db,
        repo,
        selected
            .iter()
            .chain(observations.iter().map(|row| &row.sha)),
    )?;
    Ok(())
}

/// Read immutable envelopes and coverage gaps, including from databases predating the migration.
pub(super) fn report(db: &Connection, repo: &str) -> Result<(Vec<Value>, Vec<Value>), String> {
    within(db, repo, i64::MIN, i64::MAX)
}

/// Read only captured observations in the requested merge-time window.
pub(super) fn within(
    db: &Connection,
    repo: &str,
    start: i64,
    until: i64,
) -> Result<(Vec<Value>, Vec<Value>), String> {
    if !table_exists(db, "throughput_landing_membership").map_err(database_error)? {
        return Ok((Vec::new(), Vec::new()));
    }
    let rows = query(
        db,
        &format!("SELECT m.envelope,m.digest FROM throughput_landing_membership m
        WHERE m.repo COLLATE NOCASE=?1 AND m.landed_at >= {start} AND m.landed_at < {until} AND EXISTS(SELECT 1 FROM throughput_hourly h
            WHERE h.repo COLLATE NOCASE=m.repo AND h.bucket=(m.landed_at/3600)*3600 AND m.landed_at<h.through)
        ORDER BY m.landed_at,m.landed_sha"),
        repo,
    )?;
    let gaps = query(
        db,
        &format!(
            "WITH gaps AS (
            SELECT g.landed_sha,COALESCE(m.landed_at,g.observed_at) AS observed_at,g.reason
            FROM throughput_landing_membership_gap g
            LEFT JOIN throughput_landing_membership m
              ON m.repo COLLATE NOCASE=g.repo AND m.landed_sha=g.landed_sha
            WHERE g.repo COLLATE NOCASE=?1
        )
        SELECT g.landed_sha,g.observed_at,g.reason FROM gaps g
        WHERE g.observed_at >= {start} AND g.observed_at < {until}
        AND EXISTS(SELECT 1 FROM throughput_hourly h
            WHERE h.repo COLLATE NOCASE=?1 AND h.bucket=(g.observed_at/3600)*3600 AND g.observed_at<h.through)
        ORDER BY g.observed_at,g.landed_sha"
        ),
        repo,
    )?;
    let rows = rows
        .into_iter()
        .map(|row| {
            let mut envelope: Value = serde_json::from_str(row["envelope"].as_str().unwrap_or(""))
                .map_err(|_| "invalid stored landing membership")?;
            let fields = envelope
                .as_object_mut()
                .ok_or("invalid stored landing membership")?;
            fields.insert("stored_envelope_digest".into(), row["digest"].clone());
            fields.insert("membership_status".into(), json!("membership_unknown"));
            omit_unproved_linear_attribution(&mut envelope);
            for part in envelope["parts"].as_array_mut().into_iter().flatten() {
                let fields = part
                    .as_object_mut()
                    .ok_or("invalid stored landing membership part")?;
                fields.insert("review_status".into(), json!("unknown"));
            }
            Ok(envelope)
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok((rows, gaps))
}
#[cfg(test)]
#[path = "landing_retry_tests.rs"]
mod retry_tests;
