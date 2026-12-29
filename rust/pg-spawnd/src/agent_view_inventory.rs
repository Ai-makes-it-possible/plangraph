//! The rows of one computer: its records, joined with its running agent processes.
use super::{read, why};
use crate::agent_view_liveness::{ended, life, Claim, Found, Life, Roster, Source};
use crate::agent_view_processes::Running;
use crate::agent_view_projection::project;
use crate::agent_view_signs::{limit_of, mark, newer, record_age};
use crate::agent_view_waits::{relate, Relation};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

fn children(path: &Path) -> io::Result<Vec<PathBuf>> {
    fs::read_dir(path)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect()
}
pub(super) struct Inventory<'a> {
    host: &'a str,
    now: f64,
    roster: Roster,
    agents: Vec<Value>,
    /// The row of each id and nameless record that is listed, and whether it is a job's.
    seen: HashMap<(Option<String>, Option<PathBuf>), (usize, bool)>,
    claims: Vec<Claim>,
    running: Vec<Running>,
    /// The row reserved for each exact Claude worker, by its index in `running`.
    job_rows: HashMap<usize, usize>,
    /// Ids that one record names together: they are one session.
    joined: HashMap<String, String>,
    /// The role of each run id.
    roles: HashMap<String, String>,
    /// The stall limit of each row that a record gave, and the measured table that widens them.
    limits: HashMap<usize, f64>,
    table: Option<Value>,
    failed: BTreeSet<(&'static str, &'static str)>,
    read: bool,
}
impl<'a> Inventory<'a> {
    pub(super) fn new(host: &'a str, now: f64, roster: Roster) -> Self {
        Self {
            host,
            now,
            roster,
            agents: vec![],
            seen: HashMap::new(),
            claims: vec![],
            running: vec![],
            job_rows: HashMap::new(),
            joined: HashMap::new(),
            roles: HashMap::new(),
            limits: HashMap::new(),
            table: std::env::var_os("PLANGRAPH_SPAWN_P90_TABLE")
                .and_then(|path| read(Path::new(&path)).ok()),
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
    /// Read the record and keep it if its liveness or an exact Claude worker permits a row.
    pub(super) fn find(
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
        let job = folder(&path);
        let worker = match kind {
            Source::ClaudeJob => self
                .roster
                .worker(job, &record, &self.running)
                .filter(|worker| !self.job_rows.contains_key(worker)),
            _ => None,
        };
        let life = life(kind, &record, job, &self.roster);
        if life == Life::Dead {
            self.claims.push(Claim::of(&record, None));
            worker?;
        }
        Some(Found {
            kind,
            path,
            record,
            life,
            worker,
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
    /// Give the record its session's row, reserving a distinct row for a different job worker.
    fn enter(&mut self, found: Found) {
        let Found {
            kind,
            path,
            record,
            life,
            worker,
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
        // The record can explain a wait even when the process's liveness is unknown.
        row["wait"] = json!(match row["state"].as_str() {
            _ if record["status"] == "queued" => Some("place"),
            Some("blocked") if own => Some("owner"),
            _ => None,
        });
        let shown = worker.map_or(life, |_| Life::Alive);
        row["state"] = json!(match (shown, row["state"].as_str()) {
            // Only a Claude job is listed although it says it is over: its session waits.
            (Life::Alive, _) if ended(&record) => "waiting",
            (Life::Alive, Some(state)) if state != "unknown" => state,
            (Life::Alive, _) => "running",
            _ => "unknown",
        });
        row["started_by"] = json!(if own { "claude" } else { "spawner" });
        let id = record["run_id"].as_str().or_else(|| record[key].as_str());
        row["id"] = json!(id.or(job.filter(|_| own)).map(tag));
        row["sign_s"] = json!(record_age(&record, self.now));
        row["parent"] = json!(record["parent_session"].as_str());
        let role = record["run_id"].as_str().zip(record["role"].as_str());
        self.roles
            .extend(role.map(|(id, role)| (id.to_owned(), role.to_owned())));
        let listed = life != Life::Dead;
        let shared = ids.iter().find_map(|id| self.seen.get(id)).copied();
        let joined = shared.filter(|(at, of_job)| {
            listed
                && (worker.is_none() || (!of_job && !self.job_rows.values().any(|row| row == at)))
        });
        let at = joined.map_or(self.agents.len(), |(first, _)| first);
        // Only the row that the records alone would use can claim other processes.
        if listed {
            let legacy = shared.map_or(at, |(first, _)| first);
            self.claims.push(Claim::of(&record, Some(legacy)));
        }
        self.job_rows.extend(worker.map(|index| (index, at)));
        if let Some((first, of_job)) = joined {
            newer(&mut self.agents[first], record_age(&record, self.now));
            if own && !of_job {
                // A verified job takes precedence. An unverified job can explain an empty wait.
                let known = row["state"] != "unknown";
                if known {
                    self.agents[first]["state"] = row["state"].take();
                }
                if known || self.agents[first]["wait"].is_null() {
                    self.agents[first]["wait"] = row["wait"].take();
                }
            }
            return;
        }
        if worker.is_some() {
            row["id"] = json!(job.map(|job| tag(&format!("claude-job:{job}"))));
        }
        if listed && shared.is_none() {
            self.seen.extend(ids.into_iter().map(|id| (id, (at, own))));
        }
        self.limits
            .insert(at, limit_of(&record, self.table.as_ref()));
        self.agents.push(row);
    }
    /// Join each running agent to the row of its record, or give it a row of its own.
    fn attach(&mut self) {
        let mut joined: HashSet<_> = self.job_rows.values().copied().collect();
        let mut related = Vec::new();
        for (index, mut process) in std::mem::take(&mut self.running).into_iter().enumerate() {
            let by_pid =
                |claim: &&Claim| claim.pids.iter().any(|id| process.identities.contains(id));
            let by_session =
                |claim: &&Claim| process.session.is_some() && claim.session == process.session;
            let exact = self.job_rows.get(&index).copied();
            let claimed = exact.map(Some).or_else(|| {
                self.claims
                    .iter()
                    .find(|c| c.row.is_some() && by_pid(c))
                    .or_else(|| self.claims.iter().find(by_session))
                    .or_else(|| self.claims.iter().find(by_pid))
                    .map(|claim| claim.row)
            });
            let at = claimed.flatten().unwrap_or(self.agents.len());
            related.push(Relation {
                at,
                pids: process.identities.iter().map(|(pid, _)| *pid).collect(),
                session: process.session.clone(),
                above: process.above,
                started_in: process.started_in.take(),
                wait: process.wait.take(),
            });
            match claimed {
                // Further processes of one record are parts of that run.
                Some(Some(at)) => {
                    if exact.is_some() || joined.insert(at) {
                        self.fill(at, process);
                    }
                }
                over => self.add(process, if over.is_some() { "spawner" } else { "hand" }),
            }
        }
        relate(&mut self.agents, &related, &self.roles);
    }
    /// What only the process of a record's run says, put into its row.
    fn fill(&mut self, at: usize, process: Running) {
        let mut row = self.agents[at].take();
        row["folder"] = json!(process.folder);
        newer(
            &mut row,
            process.sign.map(|sign| (self.now - sign).max(0.0)),
        );
        for (key, value) in [("model", process.model), ("item", process.item)] {
            if row[key].is_null() {
                row[key] = json!(value);
            }
        }
        if row["state"] == "unknown" {
            row["state"] = json!("running");
        }
        self.agents[at] = project(&row, self.host, None, None);
    }
    fn add(&mut self, process: Running, by: &str) {
        let age = process.started.map(|started| (self.now - started).max(0.0));
        let id = process.identities.first();
        let id = id.map(|(pid, start)| tag(&format!("{pid}-{start}")));
        let source = json!({"id":id,"name":process.name,"model":process.model,"item":process.item,
            "state":"running","age_s":age,"started_by":by,"folder":process.folder,
            "sign_s":process.sign.map(|sign| (self.now - sign).max(0.0))});
        let row = project(&source, self.host, Some(process.program), None);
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
/// A short stable form of an id, which tells two agents of one name apart. A run id itself
/// would be masked as a secret.
fn tag(id: &str) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))[..16].to_owned()
}
/// The name of the folder that holds `path`: for a job, its id.
fn folder(path: &Path) -> Option<&str> {
    path.parent()?.file_name()?.to_str()
}
/// The rows of this computer: one per live record and one per agent process without one.
/// `running` is what a scan of the process table found, `None` where there was no scan.
pub(crate) fn local(
    home: &Path,
    state: &Path,
    host: &str,
    now: f64,
    running: Option<io::Result<Vec<Running>>>,
) -> Value {
    let (roster, roster_error) = Roster::read(home);
    let mut inventory = Inventory::new(host, now, roster);
    if let Some(error) = roster_error {
        inventory.fail("claude-roster", &error);
    }
    match running {
        Some(Ok(running)) => {
            inventory.read = true;
            inventory.running = running;
        }
        Some(Err(error)) => inventory.fail("processes", &error),
        None => {}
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
    inventory.attach();
    mark(&mut inventory.agents, &inventory.limits);
    let failed: Vec<_> = inventory
        .failed
        .iter()
        .map(|(source, reason)| json!({"source":source,"reason":reason}))
        .collect();
    json!({"host":host,"readable":inventory.read,
        "reason":(!inventory.read).then_some("source_unreadable"),
        "agents":inventory.agents,"failed_sources":failed,"collected_at":null,"stale":false})
}
