use super::adapters::{claim_env, output, Env, Logins, Transport};
use super::deadline::{check_source, source_deadline, DEADLINE};
use super::lanes;
use super::places;
use super::*;
use pg_worker_core::run::ended_runs::Wanted;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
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
    super::host_names::add_names(&r, &mut p.host_aliases)?;
    Ok(r["self"]
        .as_str()
        .filter(|host| !host.trim().is_empty())
        .map(str::to_owned))
}

/// The computer names the feeder takes for one: those of the policy and of the registry. A
/// file that cannot be read adds none.
pub(crate) fn names_policy(policy: &Path, home: &Path) -> Policy {
    let mut names = super::runtime::load_policy(policy).unwrap_or_default();
    let _ = registry_policy(home, &mut names);
    names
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

/// Whether the registry lists a writer computer other than `name`, which a controller can start on.
pub(super) fn has_other_writer(home: &Path, name: &str, policy: &Policy) -> Result<bool, String> {
    let registry = read_json(&home.join(".config/plangraph/hosts.json"))?;
    let hosts = registry["hosts"]
        .as_array()
        .ok_or("invalid host registry")?;
    Ok(hosts.iter().any(|host| {
        host["id"]
            .as_str()
            .is_some_and(|id| !same_host(id, name, policy))
            && host["roles"]
                .as_array()
                .is_some_and(|roles| roles.iter().any(|role| role == "implement"))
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

/// `ended` names the runs of this computer that the listing leaves out as ended.
fn merge_hand_lanes(
    data: &mut Value,
    home: &Path,
    env: &Env,
    mut ended: BTreeSet<String>,
) -> Result<(), String> {
    let rows = data["runs"].as_array().ok_or("ps missing runs")?;
    ended.extend(
        rows.iter()
            .filter_map(|row| row["run_id"].as_str().map(str::to_owned)),
    );
    let listed = ended;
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

/// What one tick reads before it judges: the writers, the ready items and the snapshot.
pub(super) struct Inventory {
    pub runs: Vec<Run>,
    pub ready: Value,
    pub snapshot: Value,
    /// Why this computer's writers were not listed.
    pub writers_unread: Option<Unread>,
}

/// Why this computer's writers were not listed.
pub(super) struct Unread {
    pub reason: &'static str,
    /// Whether that is a fault of this computer.
    pub fault: bool,
    /// The record or probe that could not be read, and the kind of the error.
    pub source: Option<String>,
}

/// The writers of the computer `here` as the strict reader lists them. A tick that may write
/// lists them under the spawner's admission lock, so that no admission is half written.
pub(super) fn strict_writers(
    env: &Env,
    home: &Path,
    repo: &Path,
    (computer, names): (&str, &Policy),
    read_only: bool,
    keep: bool,
) -> Result<Vec<Value>, Unread> {
    let busy = Unread {
        reason: "writer_admission_busy",
        fault: false,
        source: None,
    };
    let _lock = match read_only {
        true => None,
        false => Some(places::admission_lock(env, home).ok_or(busy)?),
    };
    places::writers(env, home, repo, (computer, names), read_only, keep).map_err(|source| Unread {
        reason: "writers_unreadable",
        fault: true,
        source: Some(source),
    })
}

/// The listing with this computer's writers as the strict reader has them.
fn with_strict_writers(
    data: &mut Value,
    here: Vec<Value>,
    (computer, names): (&str, &Policy),
) -> Result<(), String> {
    let listed = read_runs(data)?;
    let ids: BTreeSet<&str> = here
        .iter()
        .filter_map(|row| row["run_id"].as_str())
        .collect();
    let rows = data["runs"].as_array_mut().ok_or("ps missing runs")?;
    let mut runs = listed.iter();
    rows.retain(|_| {
        runs.next().is_some_and(|run| {
            let local = !run.host.is_empty() && same_host(&run.host, computer, names);
            !(ids.contains(run.run_id.as_str()) || run.writer() && local)
        })
    });
    rows.extend(here);
    Ok(())
}

/// Read, in this order, this computer's writers, the fleet and the Keeper's items. The strict
/// list decides the places and the scopes of this computer's writers. `keep` stores which run
/// records have ended.
#[allow(clippy::too_many_arguments)]
pub(super) fn runs(
    env: &Env,
    repo: &Path,
    state: &Path,
    home: &Path,
    read_only: bool,
    keep: bool,
    here: Option<(&str, &Policy)>,
) -> Result<Inventory, String> {
    let writers = here.map(|here| strict_writers(env, home, repo, here, read_only, keep));
    let (mut listing, _empty) = super::records::others(env, repo)?;
    let _read_only = match read_only {
        true => super::read_only_ssh::apply(&mut listing, env)?,
        false => None,
    };
    let mut data = output(listing).map_err(|error| {
        if error == DEADLINE {
            error
        } else {
            format!("plangraph.spawner.cli ps: {error}")
        }
    })?;
    let rows = data["runs"].as_array_mut().ok_or("ps missing runs")?;
    // An ended record of this computer is read for a row that another computer lists.
    let mut wanted = Wanted::default();
    let listed = rows.iter().filter_map(|row| row["run_id"].as_str());
    wanted.ids.extend(listed.map(str::to_owned));
    super::records::want_receipts(state, &mut wanted);
    if !read_only {
        super::backoff::want_open_starts(state, &mut wanted);
    }
    // The strict list has reconciled this computer's records just now.
    let reconciled = read_only || matches!(writers, Some(Ok(_)));
    let own = super::records::settled(env, home, &wanted, keep, reconciled);
    rows.splice(0..0, own.rows);
    pg_worker_core::run::roster::deduplicate(rows);
    merge_hand_lanes(&mut data, home, env, own.ids)?;
    read_runs(&data)?;
    check_source()?;
    let claiming = claim_env(env);
    let keeper = Logins::new(env, &claiming);
    let receipts = super::receipts::associations(
        state,
        data["runs"].as_array().expect("decoded runs"),
        read_only,
        &keeper,
    )?;
    let ready = super::form::ready(&keeper)?;
    super::validate_ready(&ready)?;
    // Snapshot is the existing API with full persisted notes, including claimed
    // items. Show carries one item's note; brief only includes its final line and truncates it.
    let query = super::backoff::discovery::inventory_query(state, read_only);
    let snapshot = keeper.call(query, None)?;
    if !read_only {
        let rows = data["runs"].as_array().expect("decoded runs");
        // A missing record proves nothing while a record of this computer cannot be read.
        let complete = matches!(writers, Some(Ok(_))).then_some(&snapshot);
        super::backoff::reconcile(&keeper, state, rows, complete, source_deadline());
    }
    check_source()?;
    let mut writers_unread = None;
    match (writers, here) {
        (Some(Ok(rows)), Some(here)) => with_strict_writers(&mut data, rows, here)?,
        (Some(Err(unread)), _) => writers_unread = Some(unread),
        _ => {}
    }
    let runs = decode_runs(&data, &ready, &snapshot, &receipts)?;
    Ok(Inventory {
        runs,
        ready,
        snapshot,
        writers_unread,
    })
}
mod facts;
#[cfg(test)]
use facts::{apply_facts, finish_facts};
pub(super) use facts::{facts, FactsOutcome, LocalQuota, TickFacts};

#[cfg(test)]
mod tests;
