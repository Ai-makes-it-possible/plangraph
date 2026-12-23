//! The configured other hosts: their collection over SSH and the rows kept for a silent one.
use super::agent_view::{clock, read, stamp, why};
use super::agent_view_journal::{keep, report};
use super::agent_view_projection::{
    config_broken, failed_sources, project, unavailable, HOST_CONFIG,
};
use pg_worker_core::{
    host_command::{self, wsl_exec},
    hosts::HostRegistry,
};
use serde_json::{json, Value};
use std::{
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// How long the rest of a failed program's stderr is waited for after it ended.
const STDERR_WAIT: Duration = Duration::from_millis(500);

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
    // Whatever it can read of its agents, a host that answered has given its current numbers.
    let resources = match &entry["resources"] {
        found @ Value::Object(_) => found.clone(),
        _ => json!({}),
    };
    if entry["readable"] != true {
        let mut unread = unavailable(host, "source_unreadable");
        unread["failed_sources"] = failed_sources(entry);
        unread["resources"] = resources;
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
        "failed_sources":failed_sources(entry),"collected_at":null,"stale":false,
        "resources":resources})
}
/// Date the answer of a host that gave rows or numbers by the time it arrived.
fn dated(mut entry: Value) -> Value {
    if entry["readable"] == true || entry["resources"].is_object() {
        if let Ok(arrived) = clock().and_then(stamp) {
            entry["last_contact_at"] = json!(arrived);
        }
    }
    entry
}
/// The command that asks one host for its inventory, and what it reads on stdin. A host behind
/// a Windows SSH server (`wsl_distro`) has no POSIX shell there: as for the status probes,
/// `wsl.exe --exec` starts the step runner of the guest, which takes the directory, the
/// environment file and the arguments as a JSON plan. Any other host gets one shell line.
fn request(ssh: &str, config: &Value, timeout: Duration) -> io::Result<(Command, Option<String>)> {
    let Some(src) = config["spawner_src"].as_str() else {
        return Err(io::Error::other("no spawner_src"));
    };
    let env_file = config["env_file"].as_str();
    let state = config["state_dir"].as_str().filter(|s| !s.is_empty());
    // The other host keeps its measurement within the time that this collector waits.
    let waits = timeout.as_secs().to_string();
    let mut command = host_command::ssh(ssh)?;
    if config["wsl_distro"].is_null() {
        let mut line = format!("cd {} && ", quote(src));
        if let Some(env) = env_file {
            line += &format!("set -a && . {} && set +a && ", quote(env));
        }
        line += &format!("PLANGRAPH_AGENTS_TIMEOUT_S={waits} ");
        line += "pg-spawnd agents-view --json --local";
        if let Some(state) = state {
            line += &format!(" --state {}", quote(state));
        }
        command.arg(line);
        return Ok((command, None));
    }
    // A value of the wrong type becomes the empty text, which the helper refuses.
    let distro = config["wsl_distro"].as_str().unwrap_or_default();
    let path = Some(&config["env"]["PATH"])
        .filter(|path| !path.is_null())
        .map(|path| path.as_str().unwrap_or_default());
    // The guest ends by itself at the time this collector waits, also while the step runner
    // still reads the environment file.
    command
        .args(wsl_exec(distro, path)?)
        .args(["/usr/bin/timeout", "--signal=KILL", &waits])
        .args(["pg-spawnd", "steps"]);
    // The step is the program of the step runner itself, whatever PATH the environment file sets.
    let mut argv = vec!["/proc/self/exe", "agents-view", "--json", "--local"];
    argv.extend(state.into_iter().flat_map(|state| ["--state", state]));
    let mut env = json!({"PLANGRAPH_AGENTS_TIMEOUT_S":waits});
    // Set again after the environment file: the tools of the measurement are the entry's.
    if let Some(path) = path {
        env["PATH"] = json!(path);
    }
    let plan = json!({"cwd":src,"env_file":env_file,"host_env_defaults":path.is_some(),
        "steps":[{"argv":argv,"env":env}]});
    Ok((command, Some(plan.to_string())))
}
/// Ask one host for its local inventory over SSH, in the state directory configured for it.
pub(super) fn remote(host: &str, config: &Value, timeout: Duration) -> Value {
    let Some(ssh) = config["ssh"].as_str().filter(|s| !s.is_empty()) else {
        return unavailable(host, "no_route");
    };
    let (mut command, input) = match request(ssh, config, timeout) {
        Ok(request) => request,
        Err(error) => {
            report(host, "no command for it", &error.to_string());
            return unavailable(host, "invalid_response");
        }
    };
    let stdin = match input {
        Some(_) => Stdio::piped(),
        None => Stdio::null(),
    };
    command.stdin(stdin).stdout(Stdio::piped());
    let mut child = match command.stderr(Stdio::piped()).spawn() {
        Ok(child) => child,
        Err(error) => {
            report(host, "ssh did not start", &error.to_string());
            return unavailable(host, "ssh_failed");
        }
    };
    if let (Some(plan), Some(mut pipe)) = (input, child.stdin.take()) {
        // A host that stops reading must not outlast the time limit: write from a thread.
        thread::spawn(move || {
            let _ = pipe.write_all(plan.as_bytes());
        });
    }
    let stderr = keep(child.stderr.take().expect("piped stderr"));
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
                    // 255 is the failure of ssh itself, other codes are the remote program's:
                    // 124 and 137 are what `timeout` there gives for a program it ended.
                    let reason = match status.code() {
                        Some(255) => "ssh_failed",
                        Some(124 | 137) => "timeout",
                        _ => "invalid_response",
                    };
                    let wait = timeout.saturating_sub(start.elapsed()).min(STDERR_WAIT);
                    report(host, &status.to_string(), &stderr.text(wait));
                    return unavailable(host, reason);
                }
                return match rx.recv_timeout(timeout.saturating_sub(start.elapsed())) {
                    Ok((Ok(_), bytes)) => dated(response(host, &bytes)),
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
/// answer.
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
            // A file from before `last_contact_at` dates the answer by its rows.
            entry["last_contact_at"] = match &old["last_contact_at"] {
                Value::Null => old["collected_at"].clone(),
                stamp => stamp.clone(),
            };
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
