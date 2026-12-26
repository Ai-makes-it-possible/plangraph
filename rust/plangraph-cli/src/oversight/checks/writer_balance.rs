//! Detect an unused worker while another worker is at its writer limit.
use crate::feeder::{host_id, known_names};
use crate::oversight::inbox::{entries, read_json};
use pg_worker_core::{admission::host_ready_age, host_profile::HostProfile, hosts::HostRegistry};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

struct Sample {
    host: String,
    at: i64,
    live_runs: u64,
    writers: u64,
    places: u64,
}

/// Observe fresh readiness and writer ceilings using the configured host registry.
pub(super) fn observe(
    config: &Path,
    repo: &Path,
    host_ready: &Path,
    starts: &BTreeMap<String, i64>,
    prior: &Value,
    now: i64,
) -> Result<(BTreeMap<String, Value>, usize), String> {
    let registry = config.join("hosts.json");
    if !registry.try_exists().map_err(|error| error.to_string())? {
        return Ok((BTreeMap::new(), 0));
    }
    let known = known_names(&registry)?;
    let registry = HostRegistry::load(&registry).map_err(|error| error.to_string())?;
    let fresh = |now, at| {
        let (Ok(now), Ok(at)) = (u64::try_from(now), u64::try_from(at)) else {
            return false;
        };
        host_ready_age(now, at).is_ok()
    };
    let mut samples = Vec::new();
    let mut invalid = 0;
    // One computer may still report under a former name too. Its newest record is chosen first,
    // and only that one says whether it is ready.
    let mut newest = BTreeMap::new();
    for path in entries(host_ready, false)? {
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        let host = host_id(name, &known);
        let Some(entry) = registry
            .hosts
            .iter()
            .find(|row| host_id(&row.id, &known) == host)
        else {
            continue;
        };
        if entry.orchestration_only || !(entry.remote_placement || entry.id == registry.self_host) {
            continue;
        }
        let row = match read_json::<Value>(&path) {
            Ok(Some(row)) => row,
            Ok(None) => continue,
            Err(_) => {
                invalid += 1;
                continue;
            }
        };
        let Some(at) = row["checked_at"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        else {
            continue;
        };
        let other = |named: &str| host_id(named, &known) != host;
        if row["host"].as_str().is_some_and(other) {
            continue;
        }
        if newest.get(&host).is_none_or(|(seen, _, _)| at > *seen) {
            newest.insert(host, (at, row, entry));
        }
    }
    for (host, (at, row, entry)) in newest {
        let at = at.timestamp();
        if row["ok"] != true || !row["host"].is_string() || !fresh(now, at) {
            continue;
        }
        let (Some(live_runs), Some(writers)) = (
            row["live_runs"].as_u64(),
            row["live_native_writers"]
                .as_array()
                .map(|rows| rows.len() as u64),
        ) else {
            continue;
        };
        let profile = HostProfile::path_in(repo, &host);
        let places = match profile
            .try_exists()
            .map_err(|error| error.to_string())
            .and_then(|exists| {
                if exists {
                    HostProfile::load(&profile).map(Some)
                } else {
                    Ok(None)
                }
            }) {
            Ok(profile) => profile.and_then(|profile| profile.writer_limit().map(u64::from)),
            Err(_) => {
                invalid += 1;
                continue;
            }
        };
        if let Some(places) = places.or(entry.writer_places).filter(|places| *places > 0) {
            samples.push(Sample {
                host,
                at,
                live_runs,
                writers,
                places,
            });
        }
    }
    let Some(loaded) = samples
        .iter()
        .filter(|row| row.writers >= row.places)
        .min_by_key(|row| &row.host)
    else {
        return Ok((BTreeMap::new(), invalid));
    };
    let stored = prior.as_object().into_iter().flatten();
    let stored = stored.map(|(host, row)| (host.clone(), row.clone()));
    let prior = super::current_idle_rows(stored, &known);
    Ok((samples.iter().filter(|row| row.live_runs == 0 && row.writers == 0).map(|row| {
        let old = prior.get(&row.host).unwrap_or(&Value::Null);
        let since = old["at"].as_i64()
            .filter(|at| fresh(row.at, *at))
            .and_then(|_| old["since"].as_i64())
            .unwrap_or(row.at)
            .max(starts.get(&row.host).copied().unwrap_or_default());
        (row.host.clone(), json!({"at":row.at,"since":since,"ready":true,"free":row.places,"host":row.host,"loaded_host":loaded.host}))
    }).collect(), invalid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A profile-limited worker enables idle tracking on a second ready worker.
    #[test]
    fn idle_span_carries_forward_only_while_another_worker_is_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let hosts = ["fixture-idle", "fixture-loaded"];
        let config = root.join("xdg/plangraph");
        let registry = config.join("hosts.json");
        fs::create_dir_all(registry.parent().unwrap()).unwrap();
        let os = if cfg!(windows) { "windows" } else { "linux" };
        let rows = hosts.map(|host| json!({
            "id":host, "aliases":[], "transport":"local", "remote_placement":true,
            "os":os, "state_dir":root, "writer_places":3,
            "caps":{"max_runs":3,"max_writers":3,"max_seats":3,"max_sessions":3,"mem_floor_mb":1},
            "warmup":{"warmup_s":1,"ramp_mb":{"implement":1,"session":1}},
            "session_mb":1, "roles":["implement"], "repos":{}
        }));
        fs::write(
            &registry,
            json!({"self":hosts[0],"version":1,"hosts":rows}).to_string(),
        )
        .unwrap();
        let profile = HostProfile::path_in(root, hosts[1]);
        fs::create_dir_all(profile.parent().unwrap()).unwrap();
        fs::write(&profile, "host = 'fixture-loaded'\nmax_writers = 1\n").unwrap();
        let ready = root.join("ready");
        fs::create_dir(&ready).unwrap();
        let now = 2_000;
        let at = chrono::DateTime::from_timestamp(now, 0)
            .unwrap()
            .to_rfc3339();
        let write_ready = |host, live_runs, writers: &[&str]| {
            let row = json!({"host":host,"ok":true,"checked_at":at,
                "live_runs":live_runs,"live_native_writers":writers});
            fs::write(ready.join(format!("{host}.json")), row.to_string()).unwrap();
        };
        write_ready(hosts[0], 0, &[]);
        write_ready(hosts[1], 1, &["run-one"]);
        let mut starts = BTreeMap::new();
        let prior = json!({(hosts[0]):{"since":1000,"at":now - 60}});
        let (observed, invalid) = observe(&config, root, &ready, &starts, &prior, now).unwrap();
        assert_eq!(invalid, 0);
        assert_eq!(observed.len(), 1);
        assert_eq!(observed[hosts[0]]["since"], 1000);
        assert_eq!(observed[hosts[0]]["loaded_host"], hosts[1]);
        starts.insert(hosts[0].into(), 1500);
        let (observed, invalid) = observe(&config, root, &ready, &starts, &prior, now).unwrap();
        assert_eq!(invalid, 0);
        assert_eq!(observed[hosts[0]]["since"], 1500);
        write_ready(hosts[1], 0, &[]);
        assert!(observe(&config, root, &ready, &starts, &prior, now)
            .unwrap()
            .0
            .is_empty());
        fs::write(&profile, "broken profile").unwrap();
        write_ready(hosts[1], 1, &["run-one"]);
        let (observed, invalid) = observe(&config, root, &ready, &starts, &prior, now).unwrap();
        assert!(observed.is_empty());
        assert_eq!(invalid, 1);
    }

    /// Readiness written under a former name belongs to the registry's computer.
    #[test]
    fn a_former_host_name_in_a_readiness_record_is_the_current_computer() {
        let [_, (former, here), (other_former, other), _] = crate::feeder::FORMER_HOST_NAMES;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let os = if cfg!(windows) { "windows" } else { "linux" };
        let rows = [here, other].map(|host| json!({
            "id":host, "aliases":[], "transport":"local", "remote_placement":true,
            "os":os, "state_dir":root, "writer_places":3,
            "caps":{"max_runs":3,"max_writers":3,"max_seats":3,"max_sessions":3,"mem_floor_mb":1},
            "warmup":{"warmup_s":1,"ramp_mb":{"implement":1,"session":1}},
            "session_mb":1, "roles":["implement"], "repos":{}
        }));
        let hosts = json!({"self":here,"version":1,"hosts":rows});
        fs::write(root.join("hosts.json"), hosts.to_string()).unwrap();
        let ready = root.join("ready");
        fs::create_dir(&ready).unwrap();
        let at = chrono::DateTime::from_timestamp(2_000, 0)
            .unwrap()
            .to_rfc3339();
        for (former, writers) in [(former, vec![]), (other_former, vec!["a", "b", "c"])] {
            let row = json!({"host":former,"ok":true,"checked_at":at,
                "live_runs":writers.len(),"live_native_writers":writers});
            fs::write(ready.join(format!("{former}.json")), row.to_string()).unwrap();
        }
        let (observed, invalid) =
            observe(root, root, &ready, &BTreeMap::new(), &Value::Null, 2_000).unwrap();
        assert_eq!(invalid, 0);
        assert_eq!(observed[here]["free"], 3, "{observed:?}");
        assert_eq!(observed[here]["loaded_host"], other);
        let prior = json!({former:{"since":1_000,"at":1_950}});
        let (observed, _) = observe(root, root, &ready, &BTreeMap::new(), &prior, 2_000).unwrap();
        assert_eq!(observed[here]["since"], 1_000, "{observed:?}");
        // The newer record under the id says the computer is not ready; the older one
        // under the former name does not answer for it.
        let later = chrono::DateTime::from_timestamp(2_010, 0)
            .unwrap()
            .to_rfc3339();
        let report = |name: &str, ok: bool, at: &str| {
            let row = json!({"host":name,"ok":ok,"checked_at":at,
                "live_runs":0,"live_native_writers":[]});
            fs::write(ready.join(format!("{name}.json")), row.to_string()).unwrap();
        };
        report(here, false, &later);
        let (observed, _) =
            observe(root, root, &ready, &BTreeMap::new(), &Value::Null, 2_010).unwrap();
        assert!(observed.is_empty(), "{observed:?}");
        // Of two records of one second the fraction says which is newer.
        for (older, newer) in [(here, former), (former, here)] {
            report(older, true, "1970-01-01T00:33:40.100Z");
            report(newer, false, "1970-01-01T00:33:40.900Z");
            let (observed, _) =
                observe(root, root, &ready, &BTreeMap::new(), &Value::Null, 2_020).unwrap();
            assert!(observed.is_empty(), "{newer}: {observed:?}");
        }
    }
}
