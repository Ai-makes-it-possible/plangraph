use super::adapters::{output, spawner_listing, Env, Keeper, Transport};
use super::deadline::{check_source, source_deadline};
use super::lanes;
use super::*;
use pg_worker_core::work_disks;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
pub(super) fn read_json(path: &Path) -> Result<Value, String> {
    serde_json::from_str(&fs::read_to_string(path).map_err(|_| "JSON file unreadable")?)
        .map_err(|_| "invalid JSON file".into())
}
pub(super) fn host_override(env: &Env) -> Option<&str> {
    env.get("PLANGRAPH_HOST_NAME")
        .map(String::as_str)
        .filter(|host| !host.trim().is_empty())
}

pub(super) fn registry_policy(home: &Path, p: &mut Policy) -> Result<Option<String>, String> {
    let path = home.join(".config/plangraph/hosts.json");
    let r = match read_json(&path) {
        Ok(r) => r,
        Err(_) if !path.exists() => return Ok(None),
        Err(e) => return Err(e),
    };
    for host in r["hosts"].as_array().ok_or("invalid host registry")? {
        let id = host["id"]
            .as_str()
            .ok_or("invalid registry host id")?
            .to_ascii_lowercase();
        p.host_aliases.entry(id.clone()).or_insert(id.clone());
        if let Some(aliases) = host["aliases"].as_array() {
            for a in aliases {
                p.host_aliases
                    .entry(
                        a.as_str()
                            .ok_or("invalid registry alias")?
                            .to_ascii_lowercase(),
                    )
                    .or_insert(id.clone());
            }
        }
    }
    Ok(r["self"]
        .as_str()
        .filter(|host| !host.trim().is_empty())
        .map(str::to_owned))
}

/// Explicit registry roles exclude a host before any Keeper or capacity reads.
pub(super) fn non_writer_host(home: &Path, name: &str, policy: &Policy) -> Result<bool, String> {
    let path = home.join(".config/plangraph/hosts.json");
    if !path.exists() {
        return Ok(false);
    }
    let registry = read_json(&path)?;
    let hosts = registry["hosts"]
        .as_array()
        .ok_or("invalid host registry")?;
    Ok(hosts.iter().any(|host| {
        host["id"]
            .as_str()
            .is_some_and(|id| same_host(id, name, policy))
            && host["roles"]
                .as_array()
                .is_some_and(|roles| !roles.iter().any(|role| role == "implement"))
    }))
}
// Older run producers stored the identity only in the launch card.
pub(super) fn read_runs(data: &Value) -> Result<Vec<Run>, String> {
    let rows = data.get("runs").ok_or("ps missing runs")?;
    let mut runs: Vec<Run> =
        serde_json::from_value(rows.clone()).map_err(|_| "invalid runs JSON")?;
    for (run, row) in runs.iter_mut().zip(rows.as_array().expect("decoded runs")) {
        if run.leg_id.is_empty() {
            run.leg_id = row["chosen_leg"]["id"]
                .as_str()
                .or_else(|| row["leg"].as_str())
                .or_else(|| row["plan"]["static_v0"].as_str())
                .or_else(|| (row["run_kind"] == "native-codex").then_some("native-codex"))
                .unwrap_or_default()
                .into();
        }
        if run.item_key.is_empty() {
            run.item_key = row["card"]["item_key"].as_str().unwrap_or("").into();
        }
        if run.item_keys.is_empty() {
            run.item_keys =
                serde_json::from_value(row["card"]["item_keys"].clone()).unwrap_or_default();
        }
        if lanes::is_fleet_row(row) && row["lane_card"] != true {
            // Registration can reach ps before fleet-launch publishes its session record.
            let card = std::mem::take(&mut run.item_key);
            let keys = lanes::item_keys(&card)
                .into_iter()
                .map(str::to_owned)
                .chain(std::mem::take(&mut run.item_keys));
            let mut seen = BTreeSet::new();
            let mut keys = keys.filter(|key| seen.insert(key.clone()));
            run.item_key = keys.next().unwrap_or_default();
            run.item_keys = keys.collect();
        }
    }
    Ok(runs)
}
fn decode_runs(
    data: &Value,
    ready: &Value,
    snapshot: &Value,
    receipts: &[Value],
) -> Result<Vec<Run>, String> {
    let mut runs = read_runs(data)?;
    let rows = data["runs"].as_array().expect("decoded runs");
    for (run, row) in runs.iter_mut().zip(rows).filter(|(run, _)| run.active()) {
        if let Some(receipt) = receipts
            .iter()
            .find(|v| v["run_id"].as_str() == Some(&run.run_id) && !run.run_id.is_empty())
        {
            if run.item_key.is_empty() {
                run.item_key = receipt["item_key"].as_str().unwrap_or("").into();
            }
            if run.item_keys.is_empty() {
                run.item_keys =
                    serde_json::from_value(receipt["item_keys"].clone()).unwrap_or_default();
            }
            if run.host.is_empty() {
                run.host = receipt["host"].as_str().unwrap_or("").into();
            }
            if run.started.is_none() {
                run.started = receipt["started"].as_f64();
            }
        }
        if !run.writer() {
            continue;
        }
        // Unknown scope consumes host capacity through apply_facts; it cannot
        // establish a project/file conflict with every candidate in the fleet.
        if run.item_key.is_empty() {
            continue;
        }
        if run.host.is_empty() {
            return Err("unknown_writer_host".into());
        }
        if !run.item_key.starts_with("plangraph:") {
            continue;
        }
        let find = |key: &str| {
            [ready, snapshot]
                .iter()
                .flat_map(|r| {
                    ["items", "in_progress", "needs_reconcile"]
                        .into_iter()
                        .filter_map(move |k| r.get(k).and_then(Value::as_array))
                        .flatten()
                })
                .find(|i| i["key"].as_str() == Some(key))
        };
        let lane = row["lane_card"] == true || lanes::is_fleet_row(row);
        // A hand lane can list items absent from the keeper's current response. It
        // still holds those keys, and any other members can supply their file scope.
        run.files.clear();
        for key in std::iter::once(&run.item_key).chain(&run.item_keys) {
            match find(key) {
                Some(member) => run.files.extend(decode_task(member)?.files),
                None if lane => {}
                None => return Err("writer_item_missing".into()),
            }
        }
        let mut seen = BTreeSet::new();
        run.files.retain(|file| seen.insert(file.clone()));
    }
    Ok(runs)
}

fn merge_hand_lanes(data: &mut Value, home: &Path, env: &Env) -> Result<(), String> {
    let rows = data["runs"].as_array().ok_or("ps missing runs")?;
    let listed = rows
        .iter()
        .filter_map(|row| row["run_id"].as_str().map(str::to_owned))
        .collect();
    let sessions = lanes::sessions_dir(home, env);
    lanes::mark_lane_cards(data, &lanes::lane_cards(&sessions));
    let roster_failure = std::cell::Cell::new(None);
    let extra = lanes::live_lane_runs(&lanes::Evidence {
        sessions: &sessions,
        jobs: &lanes::jobs_dir(home, env),
        now: std::time::SystemTime::now(),
        listed: &listed,
        roster: &|| {
            lanes::claude_roster(env).unwrap_or_else(|expired| {
                roster_failure.set(Some(expired));
                None
            })
        },
        pid_alive: &lanes::pid_alive,
        state_fresh: lanes::STATE_FRESH,
    });
    if let Some(expired) = roster_failure.into_inner() {
        return Err(expired.into());
    }
    check_source()?;
    data["runs"]
        .as_array_mut()
        .expect("checked runs")
        .extend(extra);
    Ok(())
}

/// Read run ownership and the same committed snapshot used for prerequisite admission.
pub(super) fn runs(
    env: &Env,
    repo: &Path,
    ready: &Value,
    state: &Path,
    home: &Path,
    read_only: bool,
) -> Result<(Vec<Run>, Value), String> {
    let mut data = output(spawner_listing(env, repo))?;
    pg_worker_core::run::roster::deduplicate(data["runs"].as_array_mut().ok_or("ps missing runs")?);
    merge_hand_lanes(&mut data, home, env)?;
    // Snapshot is the existing API with full persisted notes, including claimed
    // items. Show omits note; brief only includes its final line and truncates it.
    read_runs(&data)?;
    check_source()?;
    let receipts = super::receipts::associations(
        state,
        data["runs"].as_array().expect("decoded runs"),
        read_only,
        &Keeper { env },
    )?;
    if !read_only {
        let rows = data["runs"].as_array().expect("decoded runs");
        super::backoff::reconcile(&Keeper { env }, state, rows, source_deadline());
    }
    check_source()?;
    let snapshot = Keeper { env }.call("snapshot?fmt=json", None)?;
    let runs = decode_runs(&data, ready, &snapshot, &receipts)?;
    Ok((runs, snapshot))
}
#[allow(clippy::too_many_arguments)]
/// Merge per-tick accounting and the available quota observation into the host sample.
fn apply_facts(
    mut f: HostFacts,
    runs: &[Run],
    p: &Policy,
    now: i64,
    off: bool,
    local: Option<&str>,
    quota: Option<&Value>,
) -> Result<HostFacts, String> {
    if local.is_some_and(|local| !same_host(local, &f.host, p)) {
        return Err("facts_host_mismatch".into());
    }
    f.now = now;
    f.kill_switch = off;
    let occupying = runs
        .iter()
        .filter(|r| r.writer() && !r.writer_place_released && same_host(&r.host, &f.host, p));
    f.running_writers = occupying.clone().count();
    let unmeasured = occupying
        .filter(|r| r.started.is_none_or(|at| at >= f.observed_at as f64))
        .count() as u64;
    f.free_ram_bytes = f
        .free_ram_bytes
        .saturating_sub(p.ram_per_run_bytes.saturating_mul(unmeasured));
    if let Some(rows) = quota {
        f.quota_remaining_percent = super::quota::remaining(rows, now, p.quota_max_age_seconds)
            .or(f.quota_remaining_percent);
    }
    Ok(f)
}
pub(super) type LocalQuota = fn(&Env, &Path) -> Result<Value, String>;
/// Read the space of one configured work mount.
pub(super) type DiskSample =
    fn(&Env, &Path) -> std::io::Result<pg_worker_core::disk_runtime::DiskSpace>;

pub(super) fn mounted_sample(
    env: &Env,
    mount: &Path,
) -> std::io::Result<pg_worker_core::disk_runtime::DiskSpace> {
    work_disks::mounted_space_before(mount, source_deadline(), env.get("PATH").map(OsStr::new))
}

#[derive(Debug)]
pub(super) struct TickFacts {
    pub outcome: FactsOutcome,
    pub windows: Vec<Value>,
    pub accounts: std::collections::BTreeMap<String, quota::AccountQuota>,
}

/// Collect live inputs with independent affirmative quota evidence and pool telemetry.
#[allow(clippy::too_many_arguments)]
pub(super) fn facts(
    env: &Env,
    repo: &Path,
    mut f: HostFacts,
    runs: &[Run],
    home: &Path,
    p: &Policy,
    local: Option<&str>,
    now: i64,
    off: bool,
    read_quota: LocalQuota,
    sample: DiskSample,
) -> Result<TickFacts, String> {
    check_source()?;
    let disk = placeable_disk(env, f.free_disk_bytes, |mount| sample(env, mount));
    check_source()?;
    f.free_disk_bytes = disk?;
    let center = env
        .get("PLANGRAPH_QUOTA_FACTS")
        .filter(|path| !path.is_empty())
        .map_or_else(
            || home.join(".config/plangraph/quota-facts.json"),
            PathBuf::from,
        );
    let local_rows = read_quota(env, repo);
    check_source()?;
    let rows = quota::rows_for_host(
        local_rows.ok(),
        f.quota_remaining_percent,
        &center,
        now,
        p.quota_facts_max_age_seconds,
        p.quota_max_age_seconds,
    );
    let quota_rows = match &rows {
        Ok(rows) => rows.as_ref(),
        Err(quota::StaleQuota(_, partial)) => partial.as_ref(),
    };
    let accounts = quota_rows.map_or_else(Default::default, |rows| {
        quota::account_quota(rows, "codex", now, p.quota_max_age_seconds)
    });
    let windows = rows
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .map_or_else(Vec::new, |rows| {
            super::pool::pool_use_samples(
                rows,
                "codex",
                i128::from(now) * 1_000_000_000,
                p.quota_max_age_seconds,
            )
        });
    let outcome = finish_facts(f, runs, p, now, off, host_override(env).or(local), rows)?;
    Ok(TickFacts {
        outcome,
        windows,
        accounts,
    })
}

/// A missing observation preserves the sample and carries its quota diagnostic.
#[derive(Debug)]
pub(super) enum FactsOutcome {
    Ready(HostFacts),
    QuotaStale { reason: String, facts: HostFacts },
}

/// Keep the host facts usable even when quota completeness checks fail.
fn finish_facts(
    sample: HostFacts,
    runs: &[Run],
    policy: &Policy,
    now: i64,
    off: bool,
    local: Option<&str>,
    quota: Result<Option<Value>, quota::StaleQuota>,
) -> Result<FactsOutcome, String> {
    match quota {
        Ok(rows) => apply_facts(sample, runs, policy, now, off, local, rows.as_ref())
            .map(FactsOutcome::Ready),
        Err(quota::StaleQuota(reason, _)) => {
            let facts = apply_facts(sample, runs, policy, now, off, local, None)?;
            Ok(FactsOutcome::QuotaStale { reason, facts })
        }
    }
}

/// The disk a new placement may count on: no more than the work drive has free. A host whose
/// work drives are all above the high-water mark has none, and gets no new placement.
fn placeable_disk(
    env: &Env,
    reported: u64,
    sample: impl Fn(&Path) -> std::io::Result<pg_worker_core::disk_runtime::DiskSpace>,
) -> Result<u64, String> {
    let disk = work_disks::placement_disk_with_policy(
        env.get(work_disks::WORKTREE_MOUNTS).map(OsStr::new),
        env.get("PLANGRAPH_DISK_MIN_FREE_PERCENT").map(OsStr::new),
        env.get(pg_worker_core::host_profile::WORKTREE_POLICY)
            .map(OsStr::new),
        sample,
    );
    disk_limit(reported, disk)
}

fn disk_limit(
    reported: u64,
    work_disk: std::io::Result<Option<(PathBuf, pg_worker_core::disk_runtime::DiskSpace)>>,
) -> Result<u64, String> {
    let disk = work_disk.map_err(|error| error.to_string())?;
    Ok(disk.map_or(reported, |(_, space)| reported.min(space.free)))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "sources/high_water_tests.rs"]
mod high_water_tests;
