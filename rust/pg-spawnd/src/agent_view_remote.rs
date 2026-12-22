//! The configured other hosts: their collection over SSH and the rows kept for a silent one.
use super::agent_view::{read, why};
use super::agent_view_projection::{
    config_broken, failed_sources, project, unavailable, HOST_CONFIG,
};
use serde_json::{json, Value};
use std::{
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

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
    if entry["readable"] != true {
        let mut unread = unavailable(host, "source_unreadable");
        unread["failed_sources"] = failed_sources(entry);
        return unread;
    }
    let Some(rows) = entry["agents"]
        .as_array()
        .filter(|r| r.iter().all(Value::is_object))
    else {
        return unavailable(host, "invalid_response");
    };
    json!({"host":host,"readable":true,"reason":null,
        "agents":rows.iter().map(|r| project(r,host,None,None)).collect::<Vec<_>>(),
        "failed_sources":failed_sources(entry),"collected_at":null,"stale":false})
}
/// Ask one host for its local inventory over SSH, in the state directory configured for it.
pub(super) fn remote(host: &str, config: &Value, timeout: Duration) -> Value {
    let Some(ssh) = config["ssh"].as_str().filter(|s| !s.is_empty()) else {
        return unavailable(host, "no_route");
    };
    let Some(src) = config["spawner_src"].as_str() else {
        return unavailable(host, "invalid_response");
    };
    let mut command = format!("cd {} && ", quote(src));
    if let Some(env) = config["env_file"].as_str() {
        command += &format!("set -a && . {} && set +a && ", quote(env));
    }
    command += "pg-spawnd agents-view --json --local";
    if let Some(state) = config["state_dir"].as_str().filter(|s| !s.is_empty()) {
        command += &format!(" --state {}", quote(state));
    }
    let Ok(mut child) = Command::new("ssh")
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            "--",
            ssh,
            &command,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return unavailable(host, "ssh_failed");
    };
    let mut stdout = child.stdout.take().expect("piped stdout");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = vec![];
        let result = stdout.read_to_end(&mut bytes);
        let _ = tx.send((result, bytes));
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return unavailable(host, "ssh_failed");
                }
                return match rx.recv_timeout(timeout.saturating_sub(start.elapsed())) {
                    Ok((Ok(_), bytes)) => response(host, &bytes),
                    _ => unavailable(host, "timeout"),
                };
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return unavailable(host, "invalid_response");
            }
            _ if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return unavailable(host, "timeout");
            }
            _ => thread::sleep(Duration::from_millis(5)),
        }
    }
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
/// Every configured host, collected.
pub(super) fn configured_hosts(config: &Path) -> Vec<Value> {
    hosts_with(config, remote)
}
/// A `--local` run does not reach other hosts: it lists each configured host as unknown
/// instead of dropping it from the stored inventory.
pub(super) fn local_run_hosts(config: &Path) -> Vec<Value> {
    hosts_with(config, |host, _, _| unavailable(host, "not_collected"))
}
/// How long one remote host may delay the collection.
fn time_limit() -> Duration {
    let seconds = std::env::var("PLANGRAPH_AGENTS_TIMEOUT_S")
        .ok()
        .and_then(|text| text.parse::<u64>().ok())
        .map_or(20, |seconds| seconds.clamp(1, 60));
    Duration::from_secs(seconds)
}
/// One entry per configured host; a broken configuration is one `unknown` that names why.
fn hosts_with(
    config: &Path,
    run: impl Fn(&str, &Value, Duration) -> Value + Send + Sync + 'static,
) -> Vec<Value> {
    let broken = |reason, why| {
        let mut entry = unavailable("unknown", reason);
        entry["failed_sources"] = json!([{"source":HOST_CONFIG,"reason":why}]);
        vec![entry]
    };
    match read(config) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
        Err(e) => broken("source_unreadable", why(&e)),
        Ok(config) => match config["hosts"].as_object() {
            Some(entries) => gather(entries, time_limit(), run),
            None => broken("config_unreadable", "invalid"),
        },
    }
}
/// A broken host configuration says nothing about the hosts: list those of the last written
/// file in place of the one `unknown`. True when the configuration is broken.
pub(super) fn keep_hosts(data: &mut Value, previous: &Value) -> bool {
    let Some(hosts) = data["hosts"].as_array_mut() else {
        return false;
    };
    let Some(at) = hosts.iter().position(config_broken) else {
        return false;
    };
    let broken = hosts[at].clone();
    // The first stored host is the one that wrote the file.
    let kept: Vec<_> = previous["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .skip(1)
        .filter_map(|old| old["host"].as_str())
        .map(|host| {
            let mut entry = broken.clone();
            entry["host"] = json!(host);
            entry
        })
        .collect();
    if !kept.is_empty() {
        hosts.splice(at..=at, kept);
    }
    true
}
/// A host that did not answer keeps the rows and the data time of its last good answer.
pub(super) fn carry(data: &mut Value, previous: &Value) {
    for entry in data["hosts"].as_array_mut().into_iter().flatten() {
        if entry["readable"] != false || entry["reason"] == "scrub_words_unavailable" {
            continue;
        }
        let Some(old) = previous["hosts"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|old| old["host"] == entry["host"] && old["collected_at"].is_string())
        else {
            continue;
        };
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
