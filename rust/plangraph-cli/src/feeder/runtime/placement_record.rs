//! Feeder readback of the existing native spawner placement decision.
use super::{Env, Policy, Run};
use pg_worker_core::{
    admission::{self, Request, RunClass},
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

/// Scope the operator's shared writer reading to the configured fleet.
pub(super) fn read(
    home: &Path,
    env: &Env,
    now: i64,
    runs: Option<&[Run]>,
    policy: &Policy,
) -> Value {
    let path = env
        .get("PLANGRAPH_SPAWN_STATE")
        .filter(|path| !path.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            env.get("XDG_STATE_HOME")
                .filter(|path| !path.is_empty())
                .map(|path| Path::new(path).join("plangraph"))
        })
        .unwrap_or_else(|| home.join(".local/state/plangraph"));
    let roster = HostRegistry::load(&crate::paths::config_from_env(home, env).join("hosts.json"))
        .ok()
        .map(|registry| {
            registry
                .hosts
                .into_iter()
                .filter(|row| row.roles.contains(&Role::Implement))
                .collect::<Vec<_>>()
        });
    let sample = || -> Option<Value> {
        let mut request: Request =
            serde_json::from_value(reading(&path.join("placement-shadow/implement.json"))?).ok()?;
        if request.class != RunClass::Writer {
            return None;
        }
        request.now = now.try_into().ok()?;
        if let Some(roster) = &roster {
            request.hosts.retain_mut(|reading| {
                let Some(host) = roster.iter().find(|host| host.id == reading.host) else {
                    return false;
                };
                reading.mem_floor_mb = reading.mem_floor_mb.max(host.caps.mem_floor_mb);
                reading.host_class = host.class;
                reading.placement_open &= host.caps.max_writers > 0;
                true
            });
        }
        evaluate(&request, runs, policy).ok()
    };
    let mut record = sample().unwrap_or_else(|| {
        json!({
            "winner":null,"evaluated":false,"reason":"placement readings unavailable","candidates":{}
        })
    });
    if let Some(roster) = roster {
        for host in roster {
            if record["candidates"].get(&host.id).is_none() {
                let ready = reading(
                    &home
                        .join(".local/state/plangraph/host-ready")
                        .join(format!("{}.json", host.id)),
                )
                .filter(|row| {
                    row["host"] == host.id
                        && row["checked_at"]
                            .as_str()
                            .and_then(|raw| chrono::DateTime::parse_from_rfc3339(raw).ok())
                            .is_some_and(|at| {
                                (now.saturating_sub(120)..=now).contains(&at.timestamp())
                            })
                });
                let series = pg_worker_core::fleet_series::read(
                    &path.join("fleet").join(format!("{}.ndjson", host.id)),
                )
                .ok();
                let sample = series.as_ref().and_then(|rows| {
                    rows.iter()
                        .filter(|row| {
                            row.host == host.id
                                && row.reachable
                                && (now.saturating_sub(120)..=now).contains(&(row.ts as i64))
                        })
                        .max_by_key(|row| row.ts)
                });
                let load = sample
                    .and_then(|row| CpuHeadroom::new(row.cpu_load, row.cores as u64, None))
                    .map(|cpu| cpu.load_per_core);
                record["candidates"][host.id.as_str()] = json!({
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
    let candidates: BTreeMap<_, _> = request.hosts.iter().map(|host| {
        let load = CpuHeadroom::new(host.load1, host.cpus.unwrap_or_default() as u64, None)
            .map(|cpu| cpu.load_per_core);
        let refusal = choice.refusals.iter().find(|item| item.host == host.host).map(|item| &item.reason);
        let rank = choice.ranking.iter().position(|id| id == &host.host).map(|index| index + 1);
        (&host.host, json!({
            "at":host.ts,"load_per_core":load,"free_memory_mb":host.mem_available_mb,
            "build_free_bytes":host.cargo_free_bytes,"running_writers":runs.map(|runs| occupancy(runs, &host.host, policy)),
            "rank":rank,"refusal":refusal
        }))
    }).collect();
    Ok(
        json!({"winner":choice.host,"evaluated":true,"reason":choice.reason,"candidates":candidates}),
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
fn report(input: impl BufRead, now: i64, hours: u32) -> Result<Value, String> {
    let from = now.saturating_sub(i64::from(hours) * 3600);
    let mut hosts: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for line in input.lines() {
        let line = line.map_err(|_| "cannot read feeder events")?;
        let row: Value = serde_json::from_str(&line).map_err(|_| "invalid feeder event")?;
        if row["dry_run"] == true {
            continue;
        }
        let at = row["at"]
            .as_str()
            .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
            .map(|time| time.timestamp())
            .ok_or("feeder event missing timestamp")?;
        if !(from..=now).contains(&at) {
            continue;
        }
        for start in row["started"].as_array().into_iter().flatten() {
            if start["decision"] != "spawned" {
                continue;
            }
            let run = &start["run"];
            let id = run["run_id"]
                .as_str()
                .ok_or("feeder start missing run ID")?;
            if seen.insert(id.to_owned()) {
                let host = run["placement_host"]
                    .as_str()
                    .or_else(|| run["host"].as_str())
                    .or_else(|| row["host"].as_str())
                    .ok_or("feeder start missing host")?;
                hosts
                    .entry(host.into())
                    .or_default()
                    .push(json!({"at":at,"run_id":id,
                    "placement": start.get("placement").unwrap_or(&row["placement"])}));
            }
        }
    }
    let hosts: BTreeMap<_, _> = hosts
        .into_iter()
        .map(|(host, starts)| (host, json!({"count":starts.len(),"starts":starts})))
        .collect();
    Ok(json!({"from":from,"through":now,"hosts":hosts}))
}

/// Read a bounded time window in the feeder's journal without touching feeder state.
pub(super) fn report_command(home: &Path, args: &[String]) -> i32 {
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
        match File::open(home.join(".local/state/plangraph/feeder/events.jsonl")) {
            Ok(file) => report(BufReader::new(file), now, hours),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                report(std::io::empty(), now, hours)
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
