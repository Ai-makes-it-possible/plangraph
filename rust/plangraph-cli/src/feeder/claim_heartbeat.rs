//! `plangraph claim-heartbeat --once`: renew the claims of this Keeper principal that have a live
//! run or a live writer session behind them. A claim without proof of life is left to lapse, and a
//! lapsed claim is never taken again here.
use super::adapters::{output_within, spawner_listing, Env, Keeper, Transport};
use super::lanes;
use super::sources::read_runs;
use super::Run;
use chrono::{DateTime, SecondsFormat, Utc};
use pg_worker_core::run::review_signal::is_origin_copy;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

/// The Keeper takes at most this many claims in one renewal.
const CHUNK: usize = 200;
/// A job state file that says `working` proves life only while it is this fresh.
const STATE_PROOF: Duration = Duration::from_secs(45 * 60);
/// The run listing may take this long before it counts as unavailable.
const LISTING_CAP: Duration = Duration::from_secs(120);
/// Names the TOML file whose `[projects]` table says which projects this profile renews.
const CONFIG: &str = "PLANGRAPH_CLAIM_HEARTBEAT_CONFIG";

/// The Keeper project slugs this profile renews.
fn projects(env: &Env) -> Result<BTreeSet<String>, String> {
    #[derive(serde::Deserialize)]
    struct Config {
        projects: BTreeMap<String, String>,
    }
    env.get(CONFIG)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| toml::from_str::<Config>(&text).ok())
        .filter(|config| !config.projects.is_empty())
        .map(|config| config.projects.into_keys().collect())
        .ok_or_else(|| format!("{CONFIG} must name a TOML file with a [projects] table"))
}

/// The runs that prove work, and the sources that could not be read completely.
#[derive(Default)]
struct Proof {
    runs: Vec<RunProof>,
    problems: Vec<String>,
    live_fleet: BTreeSet<String>,
}

struct RunProof {
    legacy_run: Option<Run>,
    owned_epochs: BTreeMap<String, u64>,
    claim_run_id: Option<String>,
}

/// Add the runs of a spawner listing that are running or queued and not stale. A mirror of a
/// remote run and a launcher registration without a process prove nothing.
fn listed_runs(listing: Result<Value, String>, proof: &mut Proof) {
    let Ok(Some(Value::Array(mut rows))) = listing.map(|listing| listing.get("runs").cloned())
    else {
        proof.problems.push("spawner listing unavailable".into());
        return;
    };
    pg_worker_core::run::roster::deduplicate(&mut rows);
    if rows.iter().any(|row| row["status"] == "unknown") {
        proof
            .problems
            .push("a host did not list all of its runs".into());
    }
    rows.retain(|row| {
        matches!(row["status"].as_str(), Some("running" | "queued"))
            && row["stale"] != true
            && !is_origin_copy(row)
    });
    let (legacy, mut admitted): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .partition(|row| !lanes::is_fleet_row(row) || row["pid"].is_u64());
    admitted.retain(|row| {
        row["run_id"]
            .as_str()
            .is_some_and(|id| proof.live_fleet.contains(id))
    });
    add_runs(legacy, proof, true);
    add_runs(admitted, proof, false);
}

/// Pair each live run with the epochs its launcher acquired.
fn add_runs(rows: Vec<Value>, proof: &mut Proof, legacy: bool) {
    match read_runs(&json!({ "runs": rows })) {
        Ok(runs) => proof
            .runs
            .extend(runs.into_iter().zip(rows).map(|(run, row)| {
                let owned_epochs =
                    serde_json::from_value(row["keeper_owned_epochs"].clone()).unwrap_or_default();
                let claim_run_id = match row.get("keeper_claim_run_id") {
                    None => Some(run.run_id.as_str()),
                    Some(id) if lanes::is_fleet_row(&row) => id.as_str(),
                    Some(_) => None,
                }
                .filter(|id| pg_worker_core::run::record::valid_run_id(id))
                .map(str::to_owned);
                RunProof {
                    legacy_run: legacy.then_some(run),
                    owned_epochs,
                    claim_run_id,
                }
            })),
        Err(error) => proof.problems.push(error),
    }
}

/// The hand writer sessions of this host with a live process, roster entry or fresh job state.
fn hand_runs(home: &Path, env: &Env, proof: &mut Proof) {
    let roster_failed = std::cell::Cell::new(false);
    let evidence = lanes::Evidence {
        sessions: &lanes::sessions_dir(home, env),
        jobs: &lanes::jobs_dir(home, env),
        now: std::time::SystemTime::now(),
        listed: &BTreeSet::new(),
        roster: &|| {
            let roster = lanes::claude_roster(env).ok().flatten();
            roster_failed.set(roster_failed.get() || roster.is_none());
            roster
        },
        pid_alive: &lanes::pid_alive,
        state_fresh: STATE_PROOF,
    };
    let rows = lanes::live_lane_runs_with_admission(
        &evidence,
        Some(&mut |id| {
            proof.live_fleet.insert(id.to_owned());
        }),
    );
    if roster_failed.get() {
        proof.problems.push("session roster unavailable".into());
    }
    proof.live_fleet.extend(
        rows.iter()
            .filter_map(|row| row["run_id"].as_str().map(str::to_owned)),
    );
    add_runs(rows, proof, true);
}

struct Claim {
    key: String,
    epoch: u64,
    lapsed: bool,
}

/// The claims the snapshot shows under this principal in the configured projects, in key order.
fn held(
    snapshot: &Value,
    principal: &str,
    projects: &BTreeSet<String>,
    now: DateTime<Utc>,
) -> Option<Vec<Claim>> {
    let mut claims: Vec<Claim> = snapshot["items"]
        .as_array()?
        .iter()
        .filter(|item| item["state"] == "claimed" && item["claimed_by"] == principal)
        .filter(|item| {
            item["project"]
                .as_str()
                .is_some_and(|project| projects.contains(project))
        })
        .filter_map(|item| {
            let lease = item["lease_until"]
                .as_str()
                .and_then(|text| DateTime::parse_from_rfc3339(text).ok());
            Some(Claim {
                key: item["key"].as_str()?.to_owned(),
                epoch: item["epoch"].as_u64().filter(|epoch| *epoch > 0)?,
                lapsed: lease.is_none_or(|lease| lease <= now),
            })
        })
        .collect();
    claims.sort_by(|a, b| a.key.cmp(&b.key));
    Some(claims)
}

/// The per-item results of one reply, only when it answers exactly the submitted keys, each with a
/// refusal or with the renewed lease of the submitted epoch.
fn results<'a>(reply: &'a Value, chunk: &[&Claim]) -> Option<&'a Vec<Value>> {
    let rows = reply["results"].as_array()?;
    (rows.len() == chunk.len()
        && rows.iter().zip(chunk).all(|(row, claim)| {
            row["key"] == claim.key.as_str()
                && (row["error"].is_string()
                    || (row["epoch"] == claim.epoch
                        && row["lease_until"]
                            .as_str()
                            .is_some_and(|text| DateTime::parse_from_rfc3339(text).is_ok())))
        }))
    .then_some(rows)
}

/// Send the live claims in chunks. A chunk without a usable reply ends the tick: its outcome is
/// unknown, the later chunks are not sent, and the next tick reads everything again.
fn renew(
    keeper: &impl Transport,
    live: BTreeMap<Option<&str>, Vec<&Claim>>,
    outcomes: &mut BTreeMap<String, String>,
) -> Option<String> {
    let mut failure = None;
    let chunks = live
        .iter()
        .flat_map(|(run_id, claims)| claims.chunks(CHUNK).map(move |chunk| (*run_id, chunk)));
    for (run_id, chunk) in chunks {
        if failure.is_some() {
            for claim in chunk {
                outcomes.insert(claim.key.clone(), "unattempted".into());
            }
            continue;
        }
        let claims: Vec<Value> = chunk
            .iter()
            .map(|claim| json!({"key":claim.key,"epoch":claim.epoch}))
            .collect();
        let mut body = json!({"claims":claims});
        if let Some(run_id) = run_id {
            body["run_id"] = json!(run_id);
        }
        let reply = keeper.call("heartbeat_batch", Some(body));
        let rows = match &reply {
            Ok(reply) => results(reply, chunk).ok_or("malformed renewal reply".to_owned()),
            Err(error) => Err(error.clone()),
        };
        match rows {
            Ok(rows) => {
                for (claim, row) in chunk.iter().zip(rows) {
                    let outcome = row["error"].as_str().unwrap_or("renewed");
                    outcomes.insert(claim.key.clone(), outcome.into());
                }
            }
            Err(error) => {
                for claim in chunk {
                    outcomes.insert(claim.key.clone(), "unknown".into());
                }
                failure = Some(error);
            }
        }
    }
    failure
}

/// One renewal pass. The exit code is 1 when a source or a whole renewal call failed.
fn tick(
    keeper: &impl Transport,
    proof: Proof,
    projects: &BTreeSet<String>,
    now: DateTime<Utc>,
) -> (Value, i32) {
    let mut problems = proof.problems;
    let complete = problems.is_empty();
    let mut report =
        json!({"at":now.to_rfc3339_opts(SecondsFormat::Secs, true),"principal":null,"items":[]});
    let read = keeper.call("whoami?fmt=json", None).and_then(|who| {
        let name = who["name"]
            .as_str()
            .ok_or("whoami names no principal")?
            .to_owned();
        let snapshot = keeper.call("snapshot?fmt=json", None)?;
        let claims = held(&snapshot, &name, projects, now).ok_or("snapshot has no items")?;
        Ok((name, who["role"] == "spawner", claims))
    });
    match read {
        Ok((name, spawner, claims)) => {
            let mut outcomes = BTreeMap::new();
            let mut live = BTreeMap::<Option<&str>, Vec<&Claim>>::new();
            for claim in &claims {
                let outcome = if claim.lapsed {
                    "lapsed"
                } else if let Some(run_id) = renewal_run(&proof.runs, claim, spawner) {
                    live.entry(run_id).or_default().push(claim);
                    continue;
                } else if complete {
                    "inactive"
                } else {
                    "unproven"
                };
                outcomes.insert(claim.key.clone(), outcome.to_owned());
            }
            problems.extend(renew(keeper, live, &mut outcomes));
            report["principal"] = name.into();
            report["items"] = claims
                .iter()
                .map(|c| json!({"key":c.key,"epoch":c.epoch,"outcome":outcomes[&c.key]}))
                .collect();
        }
        Err(error) => problems.push(error),
    }
    let code = i32::from(!problems.is_empty());
    report["problems"] = json!(problems);
    (report, code)
}

/// Find proof of the live epoch for a spawner login, or ordinary liveness for a legacy login.
fn renewal_run<'a>(runs: &'a [RunProof], claim: &Claim, spawner: bool) -> Option<Option<&'a str>> {
    if !spawner {
        return runs
            .iter()
            .any(|entry| {
                entry
                    .legacy_run
                    .as_ref()
                    .is_some_and(|run| run.holds(&claim.key))
            })
            .then_some(None);
    }
    let mut bound = runs
        .iter()
        .filter(|entry| entry.owned_epochs.get(&claim.key) == Some(&claim.epoch))
        .filter_map(|entry| entry.claim_run_id.as_deref());
    let owner = bound.next()?;
    bound
        .all(|candidate| candidate == owner)
        .then_some(Some(owner))
}

/// The command: read the proof of life first, then the claims, and print one JSON report.
pub fn run(home: &Path, env: &Env, args: &[String]) -> i32 {
    if args != ["--once"] {
        eprintln!("usage: plangraph claim-heartbeat --once");
        return 2;
    }
    let projects = match projects(env) {
        Ok(projects) => projects,
        Err(error) => {
            println!("{}", json!({"items":[],"problems":[error]}));
            return 1;
        }
    };
    let mut proof = Proof::default();
    hand_runs(home, env, &mut proof);
    match std::env::current_dir() {
        Ok(repo) => listed_runs(
            output_within(spawner_listing(env, &repo), LISTING_CAP),
            &mut proof,
        ),
        Err(_) => proof.problems.push("spawner listing unavailable".into()),
    }
    let (report, code) = tick(&Keeper { env }, proof, &projects, Utc::now());
    println!("{report}");
    code
}

#[cfg(test)]
mod tests;
