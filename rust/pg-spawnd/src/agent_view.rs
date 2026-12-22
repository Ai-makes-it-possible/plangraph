//! File-only local inventory and bounded SSH collection. Never starts agent runtimes.
use super::agent_view_liveness::{ended, life, Life, Roster, Source};
use super::agent_view_projection::{
    failed_sources, mark_stale, project, project_view, unavailable,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
fn read(path: &Path) -> io::Result<Value> {
    let value: Value = serde_json::from_slice(&fs::read(path)?)?;
    if !value.is_object() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected object",
        ));
    }
    Ok(value)
}
fn children(path: &Path) -> io::Result<Vec<PathBuf>> {
    fs::read_dir(path)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect()
}
fn why(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::NotFound => "missing",
        io::ErrorKind::PermissionDenied => "denied",
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => "invalid",
        _ => "unreadable",
    }
}
struct Inventory<'a> {
    host: &'a str,
    now: f64,
    roster: Roster,
    agents: Vec<Value>,
    seen: HashSet<(Option<String>, Option<PathBuf>)>,
    failed: BTreeSet<(&'static str, &'static str)>,
    read: bool,
}
impl Inventory<'_> {
    fn fail(&mut self, source: &'static str, error: &io::Error) {
        self.failed.insert((source, why(error)));
    }
    fn list(&mut self, source: &'static str, path: &Path) -> Vec<PathBuf> {
        match children(path) {
            Ok(entries) => {
                self.read = true;
                entries
            }
            Err(error) => {
                self.fail(source, &error);
                vec![]
            }
        }
    }
    fn ingest(&mut self, source: &'static str, kind: Source, path: PathBuf, optional: bool) {
        let record = match read(&path) {
            Ok(record) => record,
            // Empty/in-progress run and job directories are absent records, not failed sources.
            Err(error) if optional && error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => return self.fail(source, &error),
        };
        // A mirror of another host's run is listed by the host that runs it.
        if ended(&record) || pg_worker_core::run::review_signal::is_origin_copy(&record) {
            return;
        }
        let job = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str());
        let life = life(kind, &record, job, &self.roster);
        if life == Life::Dead {
            return;
        }
        let ids: Vec<_> = ["run_id", "session_id", "sessionId"]
            .into_iter()
            .filter(|key| match kind {
                Source::Session => *key != "sessionId",
                Source::ClaudeJob => *key != "session_id",
                _ => *key == "run_id",
            })
            .filter_map(|key| record[key].as_str())
            .map(|id| (Some(id.to_owned()), None))
            .collect();
        let ids = if ids.is_empty() {
            vec![(None, Some(path.clone()))]
        } else {
            ids
        };
        if ids.iter().any(|id| self.seen.contains(id)) {
            return;
        }
        self.seen.extend(ids);
        let runtime = match kind {
            Source::Run | Source::Session => "spawner-run",
            Source::ClaudeJob => "claude",
            Source::Lane => "opencode",
        };
        let mut row = project(&record, self.host, Some(runtime), Some(self.now));
        if row["name"].is_null() && matches!(kind, Source::ClaudeJob) {
            row["name"] = json!(job);
        }
        row["state"] = json!(match (life, row["state"].as_str()) {
            (Life::Alive, Some(state)) if state != "unknown" => state,
            (Life::Alive, _) => "running",
            _ => "unknown",
        });
        self.agents.push(row);
    }
    fn lanes(&mut self, home: &Path) {
        let source = "opencode-lanes";
        let config = match read(&home.join(".config/autoos/oc-l1.json")) {
            Ok(config) => config,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => return self.fail(source, &error),
        };
        let lanes = config.get("lanes").unwrap_or(&config);
        let lanes: Vec<_> = match lanes {
            Value::Object(map) => map.values().collect(),
            Value::Array(array) => array.iter().collect(),
            _ => {
                self.failed.insert((source, "invalid"));
                return;
            }
        };
        self.read = true;
        for lane in lanes {
            if !lane.is_object() {
                self.failed.insert((source, "invalid"));
                continue;
            }
            if let Some(file) = lane["state_file"].as_str() {
                let path = file
                    .strip_prefix("~/")
                    .map(|file| home.join(file))
                    .unwrap_or_else(|| file.into());
                self.ingest(source, Source::Lane, path, false);
            }
        }
    }
}
fn local(home: &Path, state: &Path, host: &str, now: f64) -> Value {
    let mut inventory = Inventory {
        host,
        now,
        roster: Roster::read(home),
        agents: vec![],
        seen: HashSet::new(),
        failed: BTreeSet::new(),
        read: false,
    };
    for path in inventory.list("runs", &state.join("runs")) {
        if fs::metadata(&path).is_ok_and(|m| !m.is_dir()) {
            continue;
        }
        inventory.ingest("runs", Source::Run, path.join("record.json"), true);
    }
    for path in inventory.list("sessions", &state.join("sessions")) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.ends_with(".json") && name != "_counters.json" && !name.ends_with(".ready.json") {
            inventory.ingest("sessions", Source::Session, path, false);
        }
    }
    for path in inventory.list("claude-jobs", &home.join(".claude/jobs")) {
        if fs::metadata(&path).is_ok_and(|m| !m.is_dir()) {
            continue;
        }
        inventory.ingest(
            "claude-jobs",
            Source::ClaudeJob,
            path.join("state.json"),
            true,
        );
    }
    inventory.lanes(home);
    let failed: Vec<_> = inventory
        .failed
        .iter()
        .map(|(source, reason)| json!({"source":source,"reason":reason}))
        .collect();
    json!({"host":host,"readable":inventory.read,
        "reason":(!inventory.read).then_some("source_unreadable"),
        "agents":inventory.agents,"failed_sources":failed,"collected_at":null,"stale":false})
}
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
fn response(host: &str, bytes: &[u8]) -> Value {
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
fn remote(host: &str, config: &Value, timeout: Duration) -> Value {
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
fn gather(
    entries: &serde_json::Map<String, Value>,
    timeout: Duration,
    run: impl Fn(&str, &Value, Duration) -> Value + Send + Sync + 'static,
) -> Vec<Value> {
    gather_with(entries, timeout, run, Instant::now, |_, rx, remaining| {
        rx.recv_timeout(remaining)
    })
}

fn gather_with(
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
fn configured_hosts(config: &Path) -> Vec<Value> {
    hosts_with(config, remote)
}
/// A `--local` run does not reach other hosts: it lists each configured host as unknown
/// instead of dropping it from the stored inventory.
fn local_run_hosts(config: &Path) -> Vec<Value> {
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
fn hosts_with(
    config: &Path,
    run: impl Fn(&str, &Value, Duration) -> Value + Send + Sync + 'static,
) -> Vec<Value> {
    match read(config) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
        Err(_) => vec![unavailable("unknown", "source_unreadable")],
        Ok(config) => match config["hosts"].as_object() {
            Some(entries) => gather(entries, time_limit(), run),
            None => vec![unavailable("unknown", "config_unreadable")],
        },
    }
}
/// A host that did not answer keeps the rows and the data time of its last good answer.
fn carry(data: &mut Value, previous: &Value) {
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
fn scrub_words(home: &Path) -> PathBuf {
    std::env::var_os("PLANGRAPH_SCRUB_WORDS")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config/plangraph/scrub-words.txt"))
}
fn clock() -> Result<f64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .map_err(|e| e.to_string())
}
/// Publication step: the stored inventory is projected and masked again with the *current*
/// private-word list and the secret redactor, so an older file never bypasses either.
fn publish(home: &Path, words: &Path, out: &mut dyn Write) -> Result<(), String> {
    let stored =
        read(&home.join(".local/state/plangraph/agents-view.json")).map_err(|e| e.to_string())?;
    if !stored["hosts"].is_array() {
        return Err("stored inventory has no hosts array".into());
    }
    let mut view = project_view(&stored);
    mark_stale(&mut view, clock()?);
    super::agent_view_projection::mask_words(&mut view, words);
    writeln!(out, "{view}").map_err(|e| e.to_string())
}
pub(crate) fn execute(args: Vec<String>, out: &mut dyn Write) -> Result<(), String> {
    if args.first().is_some_and(|s| s == "--help" || s == "-h") {
        return writeln!(
            out,
            "Usage: pg-spawnd agents-view [--json] [--write] [--local] | --publish"
        )
        .map_err(|e| e.to_string());
    }
    let mut seen = HashSet::new();
    for arg in &args {
        if !["--json", "--write", "--local", "--publish"].contains(&arg.as_str())
            || !seen.insert(arg.as_str())
        {
            return Err("unknown or duplicate flag".into());
        }
    }
    if seen.contains("--publish") && args.len() > 1 {
        return Err("--publish takes no other flag".into());
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or("missing home")?;
    if seen.contains("--publish") {
        return publish(&home, &scrub_words(&home), out);
    }
    let state = crate::state::resolve_state(None, |key| std::env::var_os(key))?;
    let host = std::env::var("HOSTNAME")
        .or_else(|_| fs::read_to_string("/etc/hostname").map(|s| s.trim().to_owned()))
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "unknown".into());
    let now = clock()?;
    let mut hosts = vec![local(&home, &state, &host, now)];
    let config = std::env::var_os("PLANGRAPH_OVERFLOW_HOSTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config/plangraph/overflow-hosts.json"));
    if !seen.contains("--local") {
        hosts.extend(configured_hosts(&config));
    } else if seen.contains("--write") {
        hosts.extend(local_run_hosts(&config));
    }
    let stamp = chrono::DateTime::from_timestamp(now as i64, 0)
        .ok_or("system clock out of range")?
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    for entry in hosts.iter_mut().filter(|entry| entry["readable"] == true) {
        entry["collected_at"] = json!(stamp);
    }
    let words = scrub_words(&home);
    let stored = home.join(".local/state/plangraph/agents-view.json");
    let mut data = json!({"generated_at":stamp,"hosts":hosts});
    super::agent_view_projection::mask_words(&mut data, &words);
    if !seen.contains("--local") {
        if let Ok(previous) = read(&stored) {
            carry(&mut data, &previous);
        }
    }
    mark_stale(&mut data, now);
    super::agent_view_projection::mask_words(&mut data, &words);
    if seen.contains("--write") {
        fs::create_dir_all(home.join(".local/state/plangraph")).map_err(|e| e.to_string())?;
        pg_worker_core::run::record_io::atomic_write_private(
            &stored,
            project_view(&data).to_string().as_bytes(),
        )
        .map_err(|e| e.to_string())?;
    }
    writeln!(
        out,
        "{}",
        if seen.contains("--json") {
            data.to_string()
        } else {
            serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?
        }
    )
    .map_err(|e| e.to_string())
}
#[cfg(test)]
#[path = "agent_view_tests.rs"]
mod tests;
