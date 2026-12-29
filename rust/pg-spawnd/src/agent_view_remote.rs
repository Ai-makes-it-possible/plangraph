//! The configured other hosts: their collection over SSH and the rows kept for a silent one.
use super::agent_view::{clock, read, stamp, why};
use super::agent_view_journal::report;
use super::agent_view_measure::about_a_number;
use super::agent_view_projection::{
    config_broken, failed_sources, keep_drive, project, unavailable, HOST_CONFIG,
};
use super::agent_view_ssh::ask;
use pg_worker_core::hosts::HostRegistry;
use pg_worker_core::settings_receipt::{Receipt, REGISTRY};
use serde_json::{json, Value};
use std::{
    io,
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// An ssh that fails this fast did not wait for a connection to time out: a second try is cheap.
const FAST_FAILURE: Duration = Duration::from_secs(3);

/// One shell word for the remote command line.
pub(super) fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
/// The entry of `host` from what its own collector printed.
pub(super) fn response(host: &str, bytes: &[u8]) -> Value {
    let parsed = serde_json::from_slice::<Value>(bytes);
    let Some(entry) = parsed.as_ref().ok().and_then(|v| v["hosts"].get(0)) else {
        return unavailable(host, "invalid_response");
    };
    if !entry.is_object() {
        return unavailable(host, "invalid_response");
    }
    let loads = if entry["host"] == host {
        Receipt::from_row(entry, &[REGISTRY])
    } else {
        Vec::new()
    };
    // Whatever it can read of its agents, a host that answered has given its current numbers.
    let resources = match &entry["resources"] {
        found @ Value::Object(_) => found.clone(),
        _ => json!({}),
    };
    if entry["readable"] != true {
        let mut unread = unavailable(host, "source_unreadable");
        unread["failed_sources"] = failed_sources(entry);
        unread["resources"] = resources;
        unread["disks"] = entry["disks"].clone();
        keep_drive(&mut unread, entry);
        name_missing_disks(&mut unread, entry);
        set_loads(&mut unread, loads);
        return unread;
    }
    let Some(rows) = entry["agents"]
        .as_array()
        .filter(|r| r.iter().all(Value::is_object))
    else {
        return unavailable(host, "invalid_response");
    };
    let mut read = json!({"host":host,"readable":true,"reason":null,
        "agents":rows.iter().map(|r| project(r,host,None,None)).collect::<Vec<_>>(),
        "failed_sources":failed_sources(entry),"collected_at":null,"stale":false,
        "resources":resources,"disks":entry["disks"]});
    keep_drive(&mut read, entry);
    name_missing_disks(&mut read, entry);
    set_loads(&mut read, loads);
    read
}

fn set_loads(entry: &mut Value, loads: Vec<Receipt>) {
    if !loads.is_empty() {
        entry["settings_loads"] = json!(loads);
    } else if let Some(fields) = entry.as_object_mut() {
        fields.remove("settings_loads");
    }
}

/// Keep the last registry answer even when the latest collection could read agent rows.
pub(super) fn registry_loads(data: &mut Value, previous: &Value) {
    for entry in data["hosts"].as_array_mut().into_iter().flatten() {
        let mut loads = Receipt::from_row(entry, &[REGISTRY]);
        if loads.iter().all(|load| load.stale) {
            loads = loads
                .into_iter()
                .chain(
                    previous["hosts"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|old| old["host"] == entry["host"])
                        .flat_map(|old| Receipt::from_row(old, &[REGISTRY]))
                        .map(|mut load| {
                            load.stale = true;
                            load
                        }),
                )
                .max_by_key(|load| load.at)
                .into_iter()
                .collect();
        }
        set_loads(entry, loads);
    }
}
/// A collector from before the list of disks sends none: a missing list like any other, named
/// for an answer that was read or holds numbers.
fn name_missing_disks(listed: &mut Value, answer: &Value) {
    let measured = answer["readable"] == true || answer.get("resources").is_some();
    let failed = listed["failed_sources"].as_array_mut();
    if let Some(failed) = failed.filter(|_| measured && answer.get("disks").is_none()) {
        failed.push(json!({"source":"disks","reason":"unreadable"}));
    }
}
/// Date the answer of a host that gave rows or numbers by the time it arrived.
pub(super) fn dated(mut entry: Value) -> Value {
    if entry["readable"] == true || entry["resources"].is_object() {
        if let Ok(arrived) = clock().and_then(stamp) {
            entry["last_contact_at"] = json!(arrived);
        }
    }
    entry
}
/// Ask one host for its local inventory over SSH, in the state directory configured for it. An
/// ssh that ends with its failure at once is run a second time within what is left of the time
/// limit. A remote shell that itself returns 255 is asked again as well. The inventory only
/// reads; of a configured environment file the second try repeats what every try does: the
/// shell of a POSIX host sources it, the step runner of a WSL guest parses it as assignments.
/// Without a file there is nothing to repeat. The journal gets one line: the last failure, or
/// the first one when the second try did not fail.
pub(super) fn remote(host: &str, config: &Value, timeout: Duration) -> Value {
    let Some(ssh) = config["ssh"].as_str().filter(|s| !s.is_empty()) else {
        return unavailable(host, "no_route");
    };
    let start = Instant::now();
    let (mut answer, mut note, ran) = ask(host, ssh, config, timeout);
    let left = timeout.saturating_sub(start.elapsed());
    // A guest counts its limit in whole seconds: less than one would be no limit.
    if answer["reason"] == "ssh_failed" && ran < FAST_FAILURE && left >= Duration::from_secs(1) {
        let first = note.take();
        (answer, note, _) = ask(host, ssh, config, left);
        if note.is_none() {
            let second = match answer["reason"].as_str() {
                None => "answered".to_owned(),
                Some(reason) => format!("gave {reason}"),
            };
            note = first.map(|(event, text)| (format!("{event}, the second try {second}"), text));
        }
    }
    if let Some((event, text)) = note {
        report(host, &event, &text);
    }
    answer
}
/// Collect the hosts in parallel under one deadline.
fn gather(
    entries: &serde_json::Map<String, Value>,
    timeout: Duration,
    run: impl Fn(&str, &Value, Duration) -> Value + Send + Sync + 'static,
) -> Vec<Value> {
    gather_with(entries, timeout, run, Instant::now, |_, rx, remaining| {
        rx.recv_timeout(remaining)
    })
}

/// `gather` with its clock and its receive step replaceable by a test.
pub(super) fn gather_with(
    entries: &serde_json::Map<String, Value>,
    timeout: Duration,
    run: impl Fn(&str, &Value, Duration) -> Value + Send + Sync + 'static,
    now: impl Fn() -> Instant,
    mut receive: impl FnMut(
        &str,
        mpsc::Receiver<Value>,
        Duration,
    ) -> Result<Value, mpsc::RecvTimeoutError>,
) -> Vec<Value> {
    let run = std::sync::Arc::new(run);
    let deadline = now() + timeout + Duration::from_millis(250);
    let receivers: Vec<_> = entries
        .iter()
        .map(|(host, cfg)| {
            let (tx, rx) = mpsc::channel();
            let (name, cfg, run) = (host.clone(), cfg.clone(), run.clone());
            thread::spawn(move || {
                let _ = tx.send(run(&name, &cfg, timeout));
            });
            (host, rx)
        })
        .collect();
    receivers
        .into_iter()
        .map(|(host, rx)| {
            receive(host, rx, deadline.saturating_duration_since(now()))
                .unwrap_or_else(|_| unavailable(host, "timeout"))
        })
        .collect()
}
/// This computer: the name it is listed under and which configured names mean it.
#[derive(Default)]
pub(super) struct Computer {
    pub name: String,
    hostname: String,
    registry: Option<HostRegistry>,
}

impl Computer {
    /// The name the registry beside the hosts file gives this computer (`self`); without a
    /// usable registry its host name.
    pub(super) fn read(config: &Path, hostname: String) -> Self {
        let registry = HostRegistry::load(&config.with_file_name("hosts.json")).ok();
        let saved = registry.as_ref().map(|registry| registry.self_host.clone());
        Self {
            name: saved.unwrap_or_else(|| hostname.clone()),
            hostname,
            registry,
        }
    }

    /// Whether `name` means this computer: the registry decides for every name it knows.
    fn is(&self, name: &str) -> bool {
        let known = self
            .registry
            .as_ref()
            .and_then(|registry| Some(registry.resolve(name)?.id == registry.self_host().id));
        known.unwrap_or_else(|| name == self.hostname)
    }

    /// The hosts file without the entries that name this computer.
    fn others(&self, mut config: Value) -> Value {
        if let Some(hosts) = config.get_mut("hosts").and_then(Value::as_object_mut) {
            hosts.retain(|name, _| !self.is(name));
        }
        config
    }
}

/// Every other configured host, collected; `None` when there is no host configuration.
pub(super) fn configured_hosts(config: &Path, me: &Computer) -> Option<Vec<Value>> {
    hosts_from(read(config).map(|config| me.others(config)), remote)
}
/// A `--local` run does not reach other hosts: it lists each configured host as unknown
/// instead of dropping it from the stored inventory.
pub(super) fn local_run_hosts(config: &Path, me: &Computer) -> Option<Vec<Value>> {
    hosts_from(
        read(config).map(|config| me.others(config)),
        |host, _, _| unavailable(host, "not_collected"),
    )
}
/// How long one remote host may delay the collection.
pub(super) fn time_limit() -> Duration {
    let seconds = std::env::var("PLANGRAPH_AGENTS_TIMEOUT_S")
        .ok()
        .and_then(|text| text.parse::<u64>().ok())
        .map_or(20, |seconds| seconds.clamp(1, 60));
    Duration::from_secs(seconds)
}
/// The entry that stands for every host of a configuration of no use.
fn broken_config(reason: &str, why: &str) -> Value {
    let mut entry = unavailable("unknown", reason);
    entry["failed_sources"] = json!([{"source":HOST_CONFIG,"reason":why}]);
    entry
}
/// One entry per host of the configuration that was read; a broken one is one `unknown` that
/// names why, and `None` says that there is none.
pub(super) fn hosts_from(
    config: io::Result<Value>,
    run: impl Fn(&str, &Value, Duration) -> Value + Send + Sync + 'static,
) -> Option<Vec<Value>> {
    Some(match config {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => vec![broken_config("source_unreadable", why(&e))],
        Ok(config) => match config["hosts"].as_object() {
            Some(entries) => gather(entries, time_limit(), run),
            None => vec![broken_config("config_unreadable", "invalid")],
        },
    })
}
/// The other hosts the last written file names; its first entry is the host that wrote it.
fn named_before<'a>(previous: &'a Value, me: &Computer) -> Vec<&'a str> {
    previous["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .skip(1)
        // The placeholder of an unusable configuration names no host.
        .filter(|old| !(old["host"] == "unknown" && config_broken(old)))
        .filter_map(|old| old["host"].as_str())
        .filter(|host| !me.is(host))
        .collect()
}
/// A configuration that is broken, or `missing` while the last written file names other hosts,
/// says nothing about them: list those in its place. True when the configuration is of no use.
pub(super) fn keep_hosts(data: &mut Value, previous: &Value, missing: bool, me: &Computer) -> bool {
    let Some(hosts) = data["hosts"].as_array_mut() else {
        return false;
    };
    let kept = named_before(previous, me);
    let (replaced, entry) = match hosts.iter().position(config_broken) {
        Some(at) => (at..at + 1, hosts[at].clone()),
        None if missing && !kept.is_empty() => (
            hosts.len()..hosts.len(),
            broken_config("source_unreadable", "missing"),
        ),
        None => return false,
    };
    if !kept.is_empty() {
        let listed = kept.into_iter().map(|host| {
            let mut entry = entry.clone();
            entry["host"] = json!(host);
            entry
        });
        hosts.splice(replaced, listed);
    }
    true
}
/// A host that did not answer keeps the rows, the numbers and their times of its last good
/// answer, and with the numbers the reasons why some of them are missing.
pub(super) fn carry(data: &mut Value, previous: &Value) {
    for entry in data["hosts"].as_array_mut().into_iter().flatten() {
        if entry["readable"] != false || entry["reason"] == "scrub_words_unavailable" {
            continue;
        }
        let dated =
            |old: &&Value| old["collected_at"].is_string() || old["last_contact_at"].is_string();
        let Some(old) = previous["hosts"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|old| old["host"] == entry["host"] && dated(old))
        else {
            continue;
        };
        // A host that answered, whatever it could read, has newer numbers than the file.
        if entry["resources"].is_null() {
            entry["resources"] = old["resources"].clone();
            entry["disks"] = old["disks"].clone();
            keep_drive(entry, old);
            // A file from before `last_contact_at` dates the answer by its rows.
            entry["last_contact_at"] = match &old["last_contact_at"] {
                Value::Null => old["collected_at"].clone(),
                stamp => stamp.clone(),
            };
            if let Some(failed) = entry["failed_sources"].as_array_mut() {
                let before = old["failed_sources"].as_array().into_iter().flatten();
                failed.extend(before.filter(|failed| about_a_number(failed)).cloned());
            }
        }
        if !old["collected_at"].is_string() {
            continue;
        }
        let host = entry["host"].as_str().unwrap_or("unknown").to_owned();
        entry["agents"] = old["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| project(row, &host, None, None))
            .collect();
        entry["collected_at"] = old["collected_at"].clone();
    }
}

#[cfg(test)]
#[test]
fn remote_registry_evidence_is_independent_of_agent_rows() {
    let load = Receipt::new(
        REGISTRY,
        "near",
        20,
        vec![pg_worker_core::settings_receipt::Reading::new(
            ["hosts", "near", "caps", "mem_floor_mb"],
            1024,
        )],
    );
    let response_for =
        |host, entry| response(host, json!({"hosts":[entry]}).to_string().as_bytes());
    let answered = response_for(
        "near",
        json!({"host":"near","readable":false,"settings_loads":[load]}),
    );
    assert_eq!(answered["settings_loads"][0]["at"], 20);
    assert_eq!(answered["readable"], false);
    assert!(response_for(
        "far",
        json!({"host":"near","readable":true,"agents":[],"settings_loads":[load]})
    )
    .get("settings_loads")
    .is_none());

    let mut now =
        json!({"hosts":[response_for("near", json!({"host":"near","readable":true,"agents":[]}))]});
    registry_loads(&mut now, &json!({"hosts":[answered]}));
    assert_eq!(now["hosts"][0]["readable"], true);
    assert_eq!(now["hosts"][0]["settings_loads"][0]["at"], 20);
    assert_eq!(now["hosts"][0]["settings_loads"][0]["stale"], true);
}
