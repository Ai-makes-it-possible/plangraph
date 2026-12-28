//! Bind a PR-less return to the original run before settling any of its claims.
use super::{job_dir, parameter, report, save, Ports, ToolError};
use pg_worker_core::run::{
    chain_record::{self, Admission},
    record::{run_dir, valid_run_id},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Queue a PR-less return without consulting the current claim holder.
pub(crate) fn enqueue_return(
    state: &Path,
    batch: &str,
    item: &str,
    reason: &str,
    findings: &[String],
) -> Result<bool, ToolError> {
    enqueue_return_job(state, batch, item, reason, findings, None)
}

/// Bind a native return to its known writer, which can still be saving its terminal record.
pub(crate) fn enqueue_native_return(
    state: &Path,
    batch: &str,
    item: &str,
    reason: &str,
    findings: &[String],
    run: &str,
) -> Result<bool, ToolError> {
    enqueue_return_job(state, batch, item, reason, findings, Some(run))
}

/// Save one return job, optionally pinning the original writer as part of the job.
fn enqueue_return_job(
    state: &Path,
    batch: &str,
    item: &str,
    reason: &str,
    findings: &[String],
    origin: Option<&str>,
) -> Result<bool, ToolError> {
    if !super::TRIGGERS.contains(&reason) {
        return Ok(false);
    }
    let dir = job_dir(state);
    std::fs::create_dir_all(&dir)
        .map_err(|_| parameter("replan_state_unavailable: job directory missing"))?;
    let id = Sha256::digest(format!("{batch}\nreturn\n{reason}").as_bytes());
    let path = dir.join(format!("replan-{id:x}.json"));
    let _lock = pg_worker_core::lockfile::try_lock(&path.with_extension("lock"))
        .map_err(|_| parameter("replan_state_unavailable: return job lock"))?
        .ok_or_else(|| parameter("replan_return_busy: return job lock held"))?;
    if path.exists() {
        return Ok(false);
    }
    save(
        &path,
        &json!({"item":item,"batch_key":batch,"pr":"","kind":"return","reason":reason,
        "queued_at":pg_worker_core::run::finalize::now(), "origin_run_id":origin,
        "plan":{"findings":findings},"report":"pending","error":null}),
    )?;
    Ok(true)
}

fn original_receipts(state: &Path, job: &Value) -> Result<Value, ToolError> {
    let missing = || parameter("replan_claims_unbound: no verified original run claim receipts");
    let batch = crate::round_progress::ledger_identity(job)
        .or_else(|| job["item"].as_str())
        .ok_or_else(missing)?;
    let queued = job["queued_at"].as_f64();
    let runs = crate::round_progress::batch_runs(state, batch)?;
    let mut candidates = runs.into_iter().filter(|record| {
        record["round_cause"] == "initial"
            && record["overflow_remote"] != true
            && record["origin_receipt"] != true
            && match job["origin_run_id"].as_str() {
                Some(id) => record["run_id"] == id,
                None => queued
                    .zip(record["ended"].as_f64())
                    .is_some_and(|(queued, ended)| ended <= queued),
            }
    });
    let original = candidates.next().ok_or_else(missing)?;
    if candidates.next().is_some() || !crate::round_progress::released(&original) {
        return Err(missing());
    }
    let run_id = original["run_id"]
        .as_str()
        .filter(|run| valid_run_id(run))
        .ok_or_else(missing)?;
    let acquiring_run = original["keeper_claim_run_id"].as_str().unwrap_or(run_id);
    if !valid_run_id(acquiring_run) {
        return Err(missing());
    }
    let directory = run_dir(state, run_id).map_err(|_| missing())?;
    let mut owned = pg_spawnd::lane_claim::saved_epochs(&directory);
    owned.extend(
        pg_spawnd::lane_claim::presented(&original["keeper_owned_epochs"])
            .map_err(|_| missing())?,
    );
    let mut bound: std::collections::BTreeSet<_> = owned.keys().cloned().collect();
    if let Some(admission) =
        chain_record::read::<Admission>(state, run_id).map_err(|_| missing())?
    {
        for key in admission.detail.launch_claimed.unwrap_or_default() {
            let epoch = admission
                .detail
                .epochs
                .get(&key)
                .copied()
                .ok_or_else(missing)?;
            if admission.detail.run_bound {
                bound.insert(key.clone());
            } else {
                bound.remove(&key);
            }
            owned.insert(key, epoch);
        }
    }
    let mut receipts = original["claim_epochs"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    receipts.extend(owned.iter().map(|(key, epoch)| (key.clone(), json!(epoch))));
    if receipts.is_empty() {
        return Err(missing());
    }
    let mut claims = serde_json::Map::new();
    for (key, epoch) in receipts {
        if !crate::records::valid_item(&key) || !epoch.as_u64().is_some_and(|e| e > 0) {
            return Err(missing());
        }
        let owner = bound.contains(&key).then_some(acquiring_run);
        let previous = &job["claims"][&key];
        claims.insert(
            key,
            json!({"epoch":epoch,"run_id":owner,
            "released":job["origin_run_id"] == original["run_id"]
                && previous["epoch"] == epoch && previous["released"] == true}),
        );
    }
    Ok(json!({"run_id":original["run_id"],"claims":claims}))
}

pub(super) fn drive(
    state: &Path,
    path: &Path,
    job: &mut Value,
    ports: &dyn Ports,
) -> Result<(), ToolError> {
    let original = original_receipts(state, job)?;
    if job["claims"] != original["claims"] || job["origin_run_id"] != original["run_id"] {
        job["origin_run_id"] = original["run_id"].clone();
        job["claims"] = original["claims"].clone();
        save(path, job)?;
    }
    for (key, receipt) in original["claims"].as_object().unwrap() {
        if receipt["released"] != true {
            ports.release_claim(
                key,
                receipt["epoch"].as_u64().unwrap(),
                receipt["run_id"].as_str(),
            )?;
            job["claims"][key]["released"] = json!(true);
            save(path, job)?;
        }
    }
    job["release_verified"] = json!(true);
    if job["report"] == "sent" {
        return save(path, job);
    }
    let pending = (job["report"] == "pending").then(|| {
        let findings: Vec<_> = job["plan"]["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|finding| finding.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        format!(
            "REPLAN {} {} | no PR, original claims settled | findings {}",
            job["item"].as_str().unwrap_or(""),
            job["reason"].as_str().unwrap_or(""),
            if findings.is_empty() {
                "none".into()
            } else {
                findings.join(" ; ")
            }
        )
    });
    report::deliver(path, job, ports, pending)
}
