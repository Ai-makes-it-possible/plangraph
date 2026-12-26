//! Corroborate canary jobs with the runner inventory, then publish the short-lived pool.
use super::load::{self, LoadReading, LoadRejection, Sampling};
use super::{pool_label, Admitted, Gh, Github, Pool, Value, POOL_VARIABLE, TTL};
use crate::ci_watch::github::command;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const WORKFLOW: &str = ".github/workflows/ci-queue-support.yml";
/// The version of the canary's prerequisites. Raise it with every new check: a green run of another version
/// renews no place, and a pool record of another version places no job.
pub(super) const CANARY_VERSION: u32 = 2;
/// The canary's job name states the version.
pub(super) const CANARY_JOB: &str = "Queue Linux runner canary (prerequisites 2)";
const INVENTORY: &str = "actions/runners?per_page=100";

pub(super) trait PoolWriter: Github {
    /// Read the current load of the computers backing these authenticated labels; `None` without a host list.
    fn load_readings(
        &mut self,
        labels: &[&str],
        sampling: &mut Sampling,
    ) -> Option<BTreeMap<String, LoadReading>>;
    fn label(&mut self, id: u64, label: &str, add: bool) -> Result<(), String>;
    fn publish(&mut self, pool: &Pool) -> Result<(), String>;
}

impl PoolWriter for Gh {
    /// Sample the runner computers through the landing host's fleet registry.
    fn load_readings(
        &mut self,
        labels: &[&str],
        sampling: &mut Sampling,
    ) -> Option<BTreeMap<String, LoadReading>> {
        load::read(labels, sampling)
    }

    /// Change just the shared label, preserving the per-runner canary label.
    fn label(&mut self, id: u64, label: &str, add: bool) -> Result<(), String> {
        let path = format!("repos/{}/actions/runners/{id}/labels", self.repo);
        if add {
            command(
                "gh",
                &[
                    "api",
                    "--method",
                    "POST",
                    &path,
                    "-f",
                    &format!("labels[]={label}"),
                ],
            )?;
        } else {
            command(
                "gh",
                &["api", "--method", "DELETE", &format!("{path}/{label}")],
            )?;
        }
        Ok(())
    }

    /// Publish a single compact record under the repository's protected refresh credential.
    fn publish(&mut self, pool: &Pool) -> Result<(), String> {
        let body = serde_json::to_string(pool).map_err(|_| "cannot serialize queue pool")?;
        command(
            "gh",
            &[
                "variable",
                "set",
                POOL_VARIABLE,
                "--repo",
                &self.repo,
                "--body",
                &body,
            ],
        )?;
        Ok(())
    }
}

struct Proof {
    runner: u64,
    label: String,
    job: u64,
}

pub(super) struct Observation {
    pub pool: Pool,
    pub unavailable: Vec<u64>,
    pub excluded: Vec<Excluded>,
    /// False where the publisher has no host list and admits by canary alone.
    pub load_judged: bool,
}

impl Observation {
    /// A refresh fails when a pinned runner is missing, a load reading is, or an enabled pool has
    /// no enrollment. Load alone empties the pool without a failure.
    pub(super) fn failed(&self, enabled: bool) -> bool {
        !self.unavailable.is_empty()
            || self
                .excluded
                .iter()
                .any(|row| matches!(row.reason, LoadRejection::LoadUnavailable))
            || (enabled && self.pool.runners.is_empty() && self.excluded.is_empty())
    }
}

#[derive(Serialize)]
pub(super) struct Excluded {
    runner_id: u64,
    label: String,
    #[serde(flatten)]
    reason: LoadRejection,
}

/// Reconcile eligibility using authenticated canaries and fresh load, then publish readback.
pub(super) fn refresh(
    api: &mut impl PoolWriter,
    repo: u64,
    shared: &str,
    labels: &BTreeMap<String, String>,
    runs: &[u64],
    sampling: &mut Sampling,
    now: impl FnOnce() -> i64,
) -> Result<Observation, String> {
    if !pool_label(shared)
        || runs.len() > labels.len()
        || runs.contains(&0)
        || runs.iter().collect::<BTreeSet<_>>().len() != runs.len()
    {
        return Err("expected a plangraph-queue-* pool label and at most one canary run per configured slot".into());
    }
    let proofs = runs
        .iter()
        .map(|id| verify_canary(api, repo, labels, *id))
        .collect::<Result<Vec<_>, _>>()?;
    if proofs
        .iter()
        .map(|p| &p.label)
        .collect::<BTreeSet<_>>()
        .len()
        != proofs.len()
        || proofs
            .iter()
            .map(|p| p.runner)
            .collect::<BTreeSet<_>>()
            .len()
            != proofs.len()
    {
        return Err("multiple canary proofs name the same slot or registration".into());
    }
    let before = inventory(api)?;
    let qualified: Vec<_> = proofs
        .iter()
        .filter(|proof| matches(proof, &before))
        .collect();
    let labels: Vec<_> = qualified.iter().map(|p| p.label.as_str()).collect();
    let observed_at = now();
    let load = api.load_readings(&labels, sampling);
    let mut eligible = Vec::new();
    let mut excluded = Vec::new();
    for proof in qualified {
        let rejection = load
            .as_ref()
            .and_then(|load| load::rejection(load.get(&proof.label)));
        if let Some(reason) = rejection {
            excluded.push(Excluded {
                runner_id: proof.runner,
                label: proof.label.clone(),
                reason,
            });
        } else {
            eligible.push(proof);
        }
    }
    // Jobs of an earlier hand-out may still wait for the label. When load leaves no other runner,
    // the qualified runners keep it for those jobs; the empty record gives them no new ones.
    let keeps = |id: u64| {
        eligible.iter().any(|p| p.runner == id)
            || (eligible.is_empty() && excluded.iter().any(|row| row.runner_id == id))
    };
    for (id, runner) in &before {
        if has_label(runner, shared) && !keeps(*id) {
            api.label(*id, shared, false)?;
        }
    }
    for proof in &eligible {
        if !has_label(&before[&proof.runner], shared) {
            api.label(proof.runner, shared, true)?;
        }
    }
    let after = inventory(api)?;
    if after.iter().any(|(id, runner)| {
        has_label(runner, shared)
            && !(keeps(*id) && proofs.iter().any(|p| p.runner == *id && matches(p, &after)))
    }) {
        return Err("queue pool label still appears on an unqualified registration".into());
    }
    let mut runners = Vec::new();
    let mut unavailable = Vec::new();
    for proof in &proofs {
        let current = after.get(&proof.runner).filter(|_| matches(proof, &after));
        let admitted = current.is_some_and(|runner| has_label(runner, shared))
            && eligible.iter().any(|p| p.runner == proof.runner);
        let online = current.is_some_and(|runner| runner["status"] == "online");
        if admitted {
            runners.push(Admitted {
                id: proof.runner,
                online,
                canary_job_id: proof.job,
            });
        }
        if !online || (!admitted && !excluded.iter().any(|row| row.runner_id == proof.runner)) {
            unavailable.push(proof.runner);
        }
    }
    let pool = Pool {
        canary_version: CANARY_VERSION,
        repository_id: repo,
        label: shared.into(),
        observed_at,
        expires_at: observed_at + TTL,
        runners,
    };
    api.publish(&pool)?;
    Ok(Observation {
        pool,
        unavailable,
        excluded,
        load_judged: load.is_some(),
    })
}

/// Accept only a successful attempt of the exact same-repository canary workflow on main.
fn verify_canary(
    api: &mut impl Github,
    repo: u64,
    labels: &BTreeMap<String, String>,
    id: u64,
) -> Result<Proof, String> {
    let refusal = || format!("run {id} has no verified successful queue runner canary");
    let run = api.value(&format!("actions/runs/{id}"))?;
    let attempt = positive(&run["run_attempt"]).ok_or_else(refusal)?;
    if run["id"] != id
        || run["repository"]["id"] != repo
        || run["head_repository"]["id"] != repo
        || run["head_branch"] != "main"
        || run["event"] != "workflow_dispatch"
        || run["path"] != WORKFLOW
        || !green(&run)
    {
        return Err(refusal());
    }
    let jobs = api.pages(
        &format!("actions/runs/{id}/attempts/{attempt}/jobs?per_page=100"),
        Some("jobs"),
    )?;
    let canaries: Vec<_> = jobs
        .iter()
        .filter(|job| job["name"] == CANARY_JOB)
        .collect();
    let [job] = canaries.as_slice() else {
        return Err(refusal());
    };
    let [label] = job["labels"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    else {
        return Err(refusal());
    };
    let label = label
        .as_str()
        .filter(|s| labels.values().any(|label| label == *s))
        .ok_or_else(refusal)?;
    if job["run_id"] != id
        || job
            .get("run_attempt")
            .is_some_and(|value| *value != attempt)
        || job["runner_name"] != label
        || !green(job)
    {
        return Err(refusal());
    }
    Ok(Proof {
        runner: positive(&job["runner_id"]).ok_or_else(refusal)?,
        job: positive(&job["id"]).ok_or_else(refusal)?,
        label: label.into(),
    })
}

/// Reject a partial identity or a duplicate registration in authenticated inventory.
fn inventory(api: &mut impl Github) -> Result<BTreeMap<u64, Value>, String> {
    let mut inventory = BTreeMap::new();
    for runner in api.pages(INVENTORY, Some("runners"))? {
        let id = positive(&runner["id"]).ok_or("invalid runner ID in repository inventory")?;
        if !runner["labels"].is_array() || inventory.insert(id, runner).is_some() {
            return Err(
                "invalid runner labels or duplicate runner ID in repository inventory".into(),
            );
        }
    }
    Ok(inventory)
}

/// Bind the proof to a unique current registration and its current per-runner label.
fn matches(proof: &Proof, runners: &BTreeMap<u64, Value>) -> bool {
    runners.get(&proof.runner).is_some_and(|r| {
        r["name"] == proof.label
            && r["ephemeral"] != true
            // GitHub derives `os` from the default labels. A registration without them reads
            // `unknown`; the canary job has shown there that the listener runs on Linux.
            && r["os"].as_str().is_some_and(|os| {
                os.eq_ignore_ascii_case("linux") || os.eq_ignore_ascii_case("unknown")
            })
            && has_label(r, &proof.label)
            && runners
                .values()
                .filter(|r| has_label(r, &proof.label))
                .count()
                == 1
    })
}

/// GitHub matches custom labels case-insensitively when assigning jobs.
fn has_label(runner: &Value, label: &str) -> bool {
    runner["labels"].as_array().is_some_and(|ls| {
        ls.iter().any(|l| {
            l["name"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(label))
        })
    })
}

/// Accept only completed successful runs/jobs.
fn green(row: &Value) -> bool {
    row["status"] == "completed" && row["conclusion"] == "success"
}

/// Forge IDs and attempts are strictly positive.
fn positive(value: &Value) -> Option<u64> {
    value.as_u64().filter(|id| *id > 0)
}
