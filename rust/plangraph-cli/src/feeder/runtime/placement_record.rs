//! Feeder readback of the existing native spawner placement decision.
use super::{Env, Policy, Run};
use crate::feeder::{by_current_name, host_id, known_names, names_of, KnownNames};
use chrono::{DateTime, Utc};
use pg_worker_core::{
    admission::{self, Request},
    host_probe::CpuHeadroom,
    hosts::{HostRegistry, Role},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufRead, BufReader, ErrorKind},
    path::Path,
};

/// Read placement for an early-return tick. The caller's seconds are tick metadata.
pub(super) fn read(
    home: &Path,
    env: &Env,
    _tick_now: i64,
    runs: Option<&[Run]>,
    policy: &Policy,
) -> Value {
    read_current(home, env, runs, policy)
}

/// Read the full wall clock at placement evaluation.
fn placement_time() -> DateTime<Utc> {
    #[cfg(test)]
    if let Some(now) = tests::CLOCK.get() {
        return now;
    }
    Utc::now()
}

/// Scope the collected shared writer readings to the configured fleet.
pub(super) fn read_current(home: &Path, env: &Env, runs: Option<&[Run]>, policy: &Policy) -> Value {
    let path = pg_worker_core::fleet_collect::state_path(home, |key| {
        env.get(key).map(|value| value.as_str().into())
    });
    let registry = HostRegistry::load(&crate::paths::config_from_env(home, env).join("hosts.json"))
        .map_err(|_| "fleet host registry unavailable or invalid".to_owned());
    let roster = registry.as_ref().ok().map(|registry| {
        registry
            .hosts
            .iter()
            .filter(|host| host.roles.contains(&Role::Implement))
    });
    let sample = || -> Option<Value> {
        let request =
            admission::shadow::read_for_feeder(&path, || registry.clone(), placement_time)
                .ok()??;
        evaluate(&request, runs, policy).ok()
    };
    let mut record = sample().unwrap_or_else(|| {
        json!({
            "winner":null,"evaluated":false,"reason":"placement readings unavailable","candidates":{}
        })
    });
    let known = &policy.host_aliases;
    if let Some(roster) = roster {
        for host in roster {
            let id = host_id(&host.id, known);
            if record["candidates"].get(&id).is_none() {
                // A renamed computer's files may still carry its former name.
                let mut names = names_of(&id, known);
                names.push(host.id.clone());
                names.retain(|name| !name.is_empty() && !name.contains(['/', '\\', ':']));
                names.sort();
                names.dedup();
                let ready = names
                    .iter()
                    .filter_map(|name| {
                        reading(
                            &home
                                .join(".local/state/plangraph/host-ready")
                                .join(format!("{name}.json")),
                        )
                    })
                    .filter(|row| {
                        row["host"]
                            .as_str()
                            .map(|host| host_id(host, known))
                            .as_ref()
                            == Some(&id)
                    })
                    .filter_map(|row| {
                        let at = DateTime::parse_from_rfc3339(row["checked_at"].as_str()?).ok()?;
                        (at.timestamp() >= 0 && at.timestamp_subsec_nanos() < 1_000_000_000)
                            .then_some((at, row))
                    })
                    .collect::<Vec<_>>();
                let series: Vec<_> = names
                    .iter()
                    .filter_map(|name| {
                        let file = path.join("fleet").join(format!("{name}.ndjson"));
                        pg_worker_core::fleet_series::read(&file).ok()
                    })
                    .flatten()
                    .collect();
                let now = placement_time();
                let ready = ready
                    .into_iter()
                    .filter(|(at, _)| *at <= now)
                    .max_by_key(|(at, _)| *at)
                    .map(|(_, row)| row)
                    .filter(|row| {
                        row["host"].as_str().is_some_and(|name| {
                            admission::check_host_ready(row, name, now, None).is_ok()
                        })
                    });
                let sample = series
                    .iter()
                    .filter(|row| host_id(&row.host, known) == id)
                    .max_by_key(|row| row.ts)
                    .filter(|row| {
                        row.reachable
                            && u64::try_from(now.timestamp())
                                .is_ok_and(|now| admission::reading_age(now, row.ts).is_ok())
                    });
                let load = sample
                    .and_then(|row| CpuHeadroom::new(row.cpu_load, row.cores as u64, None))
                    .map(|cpu| cpu.load_per_core);
                record["candidates"][id.as_str()] = json!({
                    "load_per_core":load,
                    "free_memory_mb":ready.as_ref().and_then(|row| row["mem_available_mb"].as_u64())
                        .or_else(|| sample.and_then(|row| row.mem_avail_mb)),
                    "build_free_bytes":ready.as_ref().and_then(|row| row["cargo_build"]["free_bytes"].as_u64()),
                    "running_writers":runs.map(|runs| occupancy(runs, &host.id, policy)),
                    "rank":null,"refusal":"shared placement reading unavailable"
                });
            }
        }
    }
    record
}

/// Read bounded local projection files without following a final symlink or opening a pipe.
fn reading(path: &Path) -> Option<Value> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    let metadata = file.metadata().ok()?;
    const MAX_BYTES: u64 = 4 * 1024 * 1024;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_BYTES)
        .then(|| serde_json::from_slice(&bytes).ok())
        .flatten()
}

/// Expose numeric values from the exact request used by the shared chooser.
fn evaluate(
    request: &Request,
    runs: Option<&[Run]>,
    policy: &Policy,
) -> Result<Value, &'static str> {
    let choice = admission::decide(request)?;
    let known = &policy.host_aliases;
    let candidates: BTreeMap<_, _> = request.hosts.iter().map(|host| {
        let current = (host.reachable && admission::reading_age(request.now, host.ts).is_ok())
            .then_some(host);
        let disk_current = current.filter(|host| {
            host.readiness_refusal.is_none() && host.capabilities.as_ref().is_some_and(|ready| {
                admission::host_ready_age(request.now, ready.checked_at).is_ok()
            })
        });
        let load = current.and_then(|host| CpuHeadroom::new(host.load1, host.cpus.unwrap_or_default() as u64, None))
            .map(|cpu| cpu.load_per_core);
        let refusal = choice.refusals.iter().find(|item| item.host == host.host).map(|item| &item.reason);
        let rank = choice.ranking.iter().position(|id| id == &host.host).map(|index| index + 1);
        let running_writers = current.and_then(|host| host.running_writers)
            .or_else(|| {
                if host.writer_occupancy_refusal.is_some() {
                    return None;
                }
                runs.map(|runs| occupancy(runs, &host.host, policy) as u64)
            });
        (host_id(&host.host, known), json!({
            "at":host.ts,"load_per_core":load,"free_memory_mb":current.and_then(|host| host.mem_available_mb),
            "build_free_bytes":disk_current.and_then(|host| host.cargo_free_bytes),"running_writers":running_writers,
            "state_disk_free_bytes":disk_current.and_then(|host| host.state_disk_free_bytes),
            "observation_error":host.observation_error,
            "rank":rank,"refusal":refusal
        }))
    }).collect();
    Ok(
        json!({"winner":choice.host.as_deref().map(|host| host_id(host, known)),
            "evaluated":true,"reason":choice.reason,"candidates":candidates}),
    )
}

/// Count occupied writer places from the same run inventory as local admission.
fn occupancy(runs: &[Run], host: &str, policy: &Policy) -> usize {
    runs.iter()
        .filter(|run| {
            run.writer()
                && !run.writer_place_released
                && super::super::same_host(&run.host, host, policy)
        })
        .count()
}

/// Keep identical observations on the tick and every emitted start or proposal.
pub(super) fn attach(row: &mut Value, placement: &Value) {
    for field in ["started", "would_start"] {
        if let Some(batches) = row[field].as_array_mut() {
            for batch in batches {
                batch["placement"] = placement.clone();
            }
        }
    }
    row["placement"] = placement.clone();
}

/// Count unique admitted runs in the requested window and include their placement readings.
fn report(input: impl BufRead, known: &KnownNames, now: i64, hours: u32) -> Result<Value, String> {
    let from = now.saturating_sub(i64::from(hours) * 3600);
    let mut hosts: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut skipped_lines = 0;
    for line in input.split(b'\n') {
        let line = line.map_err(|_| "cannot read feeder events")?;
        let Some((at, row)) = journal_event(&line) else {
            skipped_lines += 1;
            continue;
        };
        if row["dry_run"] == true || !(from..=now).contains(&at) {
            continue;
        }
        let starts = row["started"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|start| start["decision"] == "spawned");
        for start in starts {
            let (id, host) = start_identity(start, &row).expect("validated journal start");
            if seen.insert(id.to_owned()) {
                let placement = start.get("placement").unwrap_or(&row["placement"]);
                hosts.entry(host_id(host, known)).or_default().push(json!({
                    "at":at,"run_id":id,
                    "placement":current_placement(placement, known)
                }));
            }
        }
    }
    let hosts: BTreeMap<_, _> = hosts
        .into_iter()
        .map(|(host, starts)| (host, json!({"count":starts.len(),"starts":starts})))
        .collect();
    Ok(json!({"from":from,"through":now,"hosts":hosts,"skipped_lines":skipped_lines}))
}

/// A journalled placement with its winner and candidates under the computers' current names.
fn current_placement(stored: &Value, known: &KnownNames) -> Value {
    let mut placement = stored.clone();
    if let Some(winner) = stored["winner"].as_str() {
        placement["winner"] = json!(host_id(winner, known));
    }
    if let Some(candidates) = stored["candidates"].as_object() {
        let rows = candidates
            .iter()
            .map(|(name, row)| (name.clone(), row.clone()));
        placement["candidates"] = json!(by_current_name(rows, known, |_, _| {}));
    }
    placement
}

/// Validate the parts of a journal line needed to count starts.
fn journal_event(line: &[u8]) -> Option<(i64, Value)> {
    let row: Value = serde_json::from_slice(line).ok()?;
    let at = chrono::DateTime::parse_from_rfc3339(row["at"].as_str()?)
        .ok()?
        .timestamp();
    if row["dry_run"] != true
        && row["started"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|start| start["decision"] == "spawned" && start_identity(start, &row).is_none())
    {
        return None;
    }
    Some((at, row))
}

/// Identify a counted run and its actual host, including old event formats.
fn start_identity<'a>(start: &'a Value, tick: &'a Value) -> Option<(&'a str, &'a str)> {
    let run = &start["run"];
    let id = run["run_id"].as_str()?;
    let host = run["placement_host"]
        .as_str()
        .or_else(|| run["host"].as_str())
        .or_else(|| tick["host"].as_str())?;
    Some((id, host))
}

/// Read a bounded time window in the feeder's journal without touching feeder state.
pub(super) fn report_command(home: &Path, env: &Env, args: &[String]) -> i32 {
    let parsed = (|| {
        let hours = match args {
            [] => 24,
            [flag, value] if flag == "--hours" => value
                .parse::<u32>()
                .ok()
                .filter(|hours| (1..=168).contains(hours))
                .ok_or("hours must be 1 through 168")?,
            _ => return Err("usage: plangraph feed placement-report [--hours HOURS]".into()),
        };
        let now = chrono::Utc::now().timestamp();
        let known = known_names(&crate::paths::config_from_env(home, env).join("hosts.json"))?;
        match File::open(home.join(".local/state/plangraph/feeder/events.jsonl")) {
            Ok(file) => report(BufReader::new(file), &known, now, hours),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                report(BufReader::new(std::io::empty()), &known, now, hours)
            }
            Err(_) => Err("cannot open feeder events".into()),
        }
    })();
    match parsed {
        Ok(row) => {
            println!("{row}");
            0
        }
        Err(error) => {
            eprintln!("{error}");
            2
        }
    }
}

#[cfg(test)]
mod tests;

/// A subsecond readiness update wins regardless of the two spellings' filename order.
#[cfg(test)]
#[test]
fn placement_selects_the_newest_fractional_readiness_sample() {
    let (former, id) = crate::feeder::FORMER_HOST_NAMES[1];
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    let ready = home.path().join(".local/state/plangraph/host-ready");
    for path in [&config, &ready] {
        std::fs::create_dir_all(path).unwrap();
    }
    let host = json!({"id":id,"class":"worker","roles":["implement"],"aliases":[],
        "transport":"local","os":"linux","state_dir":home.path(),
        "caps":{"max_runs":1,"max_writers":1,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
        "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":1,"repos":{}});
    let registry = json!({"version":1,"self":id,"hosts":[host]});
    std::fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    for [older, newer] in [[former, id], [id, former]] {
        for (name, nanos, free) in [(older, 100_000_000, 1), (newer, 900_000_000, 10)] {
            let at = chrono::DateTime::from_timestamp(1_000, nanos)
                .unwrap()
                .to_rfc3339();
            let row = json!({"host":name,"checked_at":at,"ok":true,"mem_available_mb":free,
                "cargo_build":{"free_bytes":free}});
            std::fs::write(ready.join(format!("{name}.json")), row.to_string()).unwrap();
        }
        tests::CLOCK.set(Some(DateTime::from_timestamp(1_001, 0).unwrap()));
        let record = read(home.path(), &Env::new(), 1_001, None, &Policy::default());
        let row = &record["candidates"][id];
        assert_eq!(row["free_memory_mb"], 10, "{newer}: {record}");
        assert_eq!(row["build_free_bytes"], 10, "{newer}: {record}");
    }
}
