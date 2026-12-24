//! File-only local inventory and bounded SSH collection. Never starts agent runtimes.
use super::agent_view_journal::summary;
use super::agent_view_liveness::{ended, life, Found, Life, Roster, Source};
use super::agent_view_projection::{complete, mark_stale, project, project_view};
use super::agent_view_remote::{carry, configured_hosts, keep_hosts, local_run_hosts, Computer};
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
pub(super) fn read(path: &Path) -> io::Result<Value> {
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
pub(super) fn why(error: &io::Error) -> &'static str {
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
    /// The row of each id and nameless record that is listed; `None` for the row of a job.
    seen: HashMap<(Option<String>, Option<PathBuf>), Option<usize>>,
    /// Ids that one record names together: they are one session.
    joined: HashMap<String, String>,
    failed: BTreeSet<(&'static str, &'static str)>,
    read: bool,
}
impl<'a> Inventory<'a> {
    fn new(host: &'a str, now: f64, roster: Roster) -> Self {
        Self {
            host,
            now,
            roster,
            agents: vec![],
            seen: HashMap::new(),
            joined: HashMap::new(),
            failed: BTreeSet::new(),
            read: false,
        }
    }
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
    /// The record in `path`, if it can get a row. One that is over is dropped here, so it is
    /// not kept and hides no other.
    fn find(
        &mut self,
        source: &'static str,
        kind: Source,
        path: PathBuf,
        optional: bool,
    ) -> Option<Found> {
        let record = match read(&path) {
            Ok(record) => record,
            // Empty/in-progress run and job directories are absent records, not failed sources.
            Err(error) if optional && error.kind() == io::ErrorKind::NotFound => return None,
            Err(error) => {
                self.fail(source, &error);
                return None;
            }
        };
        // A mirror of another host's run is listed by the host that runs it.
        if pg_worker_core::run::review_signal::is_origin_copy(&record) {
            return None;
        }
        let life = life(kind, &record, folder(&path), &self.roster);
        (life != Life::Dead).then_some(Found {
            kind,
            path,
            record,
            life,
        })
    }
    /// The one id that stands for `id` and every id joined to it.
    fn root<'id>(&'id self, mut id: &'id str) -> String {
        while let Some(next) = self.joined.get(id) {
            id = next;
        }
        id.to_owned()
    }
    /// Join the run id and the session id that one record names. All records are joined before
    /// any gets a row, so the order of reading them says nothing.
    fn join(&mut self, record: &Value) {
        let id = |key: &str| record[key].as_str().map(|id| self.root(id));
        if let (Some(run), Some(session)) = (id("run_id"), id("session_id")) {
            if run != session {
                self.joined.insert(session, run);
            }
        }
    }
    /// Give the record its row, unless its session has one. Of the records other than jobs the
    /// live ones come first (`Life`), so one of them counts before one that proves nothing.
    fn enter(&mut self, found: Found) {
        let Found {
            kind,
            path,
            record,
            life,
        } = found;
        let job = folder(&path);
        let own = matches!(kind, Source::ClaudeJob);
        let key = if own { "sessionId" } else { "session_id" };
        let ids: Vec<_> = ["run_id", key]
            .into_iter()
            .filter_map(|key| record[key].as_str())
            .map(|id| (Some(self.root(id)), None))
            .collect();
        let ids = if ids.is_empty() {
            vec![(None, Some(path.clone()))]
        } else {
            ids
        };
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
            // Only a Claude job is listed although it says it is over: its session waits.
            (Life::Alive, _) if ended(&record) => "waiting",
            (Life::Alive, Some(state)) if state != "unknown" => state,
            (Life::Alive, _) => "running",
            _ => "unknown",
        });
        if let Some(&listed) = ids.iter().find_map(|id| self.seen.get(id)) {
            // One session is one row: the job's own state wins over a record's word, unless
            // the job proves nothing.
            if let Some(at) = listed.filter(|_| own && row["state"] != "unknown") {
                self.agents[at]["state"] = row["state"].take();
            }
            return;
        }
        let at = (!own).then_some(self.agents.len());
        self.seen.extend(ids.into_iter().map(|id| (id, at)));
        self.agents.push(row);
    }
    fn lanes(&mut self, home: &Path, records: &mut Vec<Found>) {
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
                records.extend(self.find(source, Source::Lane, path, false));
            }
        }
    }
}
/// The name of the folder that holds `path`: for a job, its id.
fn folder(path: &Path) -> Option<&str> {
    path.parent()?.file_name()?.to_str()
}
fn local(home: &Path, state: &Path, host: &str, now: f64) -> Value {
    let (roster, roster_error) = Roster::read(home);
    let mut inventory = Inventory::new(host, now, roster);
    if let Some(error) = roster_error {
        inventory.fail("claude-roster", &error);
    }
    // All records are read before any gets a row, so that of several records of one session
    // a live one counts before one that proves nothing, whatever the order of reading.
    let mut records = Vec::new();
    for path in inventory.list("runs", &state.join("runs")) {
        if fs::metadata(&path).is_ok_and(|m| !m.is_dir()) {
            continue;
        }
        records.extend(inventory.find("runs", Source::Run, path.join("record.json"), true));
    }
    for path in inventory.list("sessions", &state.join("sessions")) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.ends_with(".json") && name != "_counters.json" && !name.ends_with(".ready.json") {
            records.extend(inventory.find("sessions", Source::Session, path, false));
        }
    }
    inventory.lanes(home, &mut records);
    records.sort_by_key(|found| found.life);
    for found in &records {
        inventory.join(&found.record);
    }
    for found in records {
        inventory.enter(found);
    }
    for path in inventory.list("claude-jobs", &home.join(".claude/jobs")) {
        if fs::metadata(&path).is_ok_and(|m| !m.is_dir()) {
            continue;
        }
        let path = path.join("state.json");
        if let Some(job) = inventory.find("claude-jobs", Source::ClaudeJob, path, true) {
            inventory.enter(job);
        }
    }
    let failed: Vec<_> = inventory
        .failed
        .iter()
        .map(|(source, reason)| json!({"source":source,"reason":reason}))
        .collect();
    json!({"host":host,"readable":inventory.read,
        "reason":(!inventory.read).then_some("source_unreadable"),
        "agents":inventory.agents,"failed_sources":failed,"collected_at":null,"stale":false})
}
/// Resolve the explicit inventory vocabulary or the shared host default.
fn scrub_words(home: &Path) -> PathBuf {
    std::env::var_os("PLANGRAPH_SCRUB_WORDS")
        .map(PathBuf::from)
        .or_else(|| pg_worker_core::writer_publish::default_scrub_words(Some(home)))
        .expect("an explicit home determines the default word list")
}
pub(super) fn clock() -> Result<f64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .map_err(|e| e.to_string())
}
/// `seconds` since the epoch in the collector's timestamp shape, to the whole second.
pub(super) fn stamp(seconds: f64) -> Result<String, String> {
    let time = chrono::DateTime::from_timestamp(seconds as i64, 0);
    let time = time.ok_or("system clock out of range")?;
    Ok(time.format("%Y-%m-%dT%H:%M:%SZ").to_string())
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
    complete(&mut view);
    writeln!(out, "{view}").map_err(|e| e.to_string())
}
/// `agents-view`: collect, mask and print or store the inventory, or publish the stored one.
pub(crate) fn execute(args: Vec<String>, out: &mut dyn Write) -> Result<(), String> {
    if args.first().is_some_and(|s| s == "--help" || s == "-h") {
        return writeln!(
            out,
            "Usage: pg-spawnd agents-view [--json] [--write] [--local] [--state DIR] | --publish"
        )
        .map_err(|e| e.to_string());
    }
    let mut seen = HashSet::new();
    let mut state_flag = None;
    let mut measure_until = None;
    let mut words = args.iter();
    while let Some(arg) = words.next() {
        if ![
            "--json",
            "--write",
            "--local",
            "--publish",
            "--state",
            "--measure",
        ]
        .contains(&arg.as_str())
            || !seen.insert(arg.as_str())
        {
            return Err("unknown or duplicate flag".into());
        }
        if arg == "--state" {
            state_flag = Some(words.next().ok_or("missing --state value")?.as_str());
        }
        if arg == "--measure" {
            measure_until = Some(words.next().ok_or("missing --measure value")?);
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
    let state = crate::state::resolve_state(state_flag, |key| std::env::var_os(key))?;
    if let Some(deadline) = measure_until {
        return super::agent_view_measure::report(&home, &state, deadline, out);
    }
    let host = std::env::var("HOSTNAME")
        .or_else(|_| fs::read_to_string("/etc/hostname").map(|s| s.trim().to_owned()))
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "unknown".into());
    let now = clock()?;
    let config = std::env::var_os("PLANGRAPH_OVERFLOW_HOSTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config/plangraph/overflow-hosts.json"));
    let me = Computer::read(&config, host);
    // The measurement runs while the rows are collected, here and on the other hosts.
    let measurement = super::agent_view_measure::start(&state);
    let mut hosts = vec![local(&home, &state, &me.name, now)];
    let listed = std::thread::scope(|scope| {
        // Only a run that lists the configured hosts reads the configuration, once.
        let others = scope.spawn(|| {
            if !seen.contains("--local") {
                Some(configured_hosts(&config, &me))
            } else {
                seen.contains("--write")
                    .then(|| local_run_hosts(&config, &me))
            }
        });
        let (resources, drive, late) = measurement.finish();
        hosts[0]["resources"] = resources;
        if let Some(drive) = drive {
            hosts[0]["limited_by_drive"] = json!(drive);
        }
        if let Some(failed) = hosts[0]["failed_sources"].as_array_mut() {
            failed.extend(late);
        }
        hosts[0]["last_contact_at"] = json!(stamp(clock()?)?);
        others
            .join()
            .map_err(|_| "host collection failed".to_owned())
    })?;
    let missing = matches!(listed, Some(None));
    hosts.extend(listed.flatten().into_iter().flatten());
    let started = stamp(now)?;
    for entry in hosts.iter_mut().filter(|entry| entry["readable"] == true) {
        entry["collected_at"] = json!(started);
    }
    let words = scrub_words(&home);
    let stored = home.join(".local/state/plangraph/agents-view.json");
    let mut data = json!({"generated_at":started,"hosts":hosts});
    super::agent_view_projection::mask_words(&mut data, &words);
    let previous = read(&stored).unwrap_or_default();
    let broken_config = keep_hosts(&mut data, &previous, missing, &me);
    if broken_config || !seen.contains("--local") {
        carry(&mut data, &previous);
    }
    mark_stale(&mut data, now);
    // Whatever is derived from a row or a host is derived first; the mask comes last.
    let mut data = project_view(&data);
    super::agent_view_projection::mask_words(&mut data, &words);
    complete(&mut data);
    if seen.contains("--write") {
        fs::create_dir_all(home.join(".local/state/plangraph")).map_err(|e| e.to_string())?;
        pg_worker_core::run::record_io::atomic_write_private(&stored, data.to_string().as_bytes())
            .map_err(|e| e.to_string())?;
    }
    writeln!(
        out,
        "{}",
        if seen.contains("--json") {
            data.to_string()
        } else if seen.contains("--write") {
            // The unit's journal: the inventory itself is in the file.
            summary(&data)
        } else {
            serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?
        }
    )
    .map_err(|e| e.to_string())
}
#[cfg(test)]
#[path = "agent_view_tests.rs"]
mod tests;
