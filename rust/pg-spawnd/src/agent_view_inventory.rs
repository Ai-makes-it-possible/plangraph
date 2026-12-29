//! The rows of one computer: its records, joined with its running agent processes.
use super::{read, why};
use crate::agent_view_liveness::{ended, life, Claim, Found, Life, Roster, Source};
use crate::agent_view_processes::Running;
use crate::agent_view_projection::project;
use crate::agent_view_signs::{limit_of, mark, newer, record_age};
use crate::agent_view_waits::{relate, Relation};
use matches::Matches;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

#[path = "agent_view_inventory_matches.rs"]
mod matches;

/// Read the children of a source directory.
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
    claims: Vec<Claim>,
    running: Vec<Running>,
    /// The role of each run id.
    roles: HashMap<String, String>,
    /// The stall limit of each row that a record gave, and the measured table that widens them.
    limits: HashMap<usize, f64>,
    table: Option<Value>,
    failed: BTreeSet<(&'static str, &'static str)>,
    read: bool,
}
impl<'a> Inventory<'a> {
    /// Prepare one host inventory.
    pub(super) fn new(host: &'a str, now: f64, roster: Roster) -> Self {
        Self {
            host,
            now,
            roster,
            agents: vec![],
            claims: vec![],
            running: vec![],
            roles: HashMap::new(),
            limits: HashMap::new(),
            table: std::env::var_os("PLANGRAPH_SPAWN_P90_TABLE")
                .and_then(|path| read(Path::new(&path)).ok()),
            failed: BTreeSet::new(),
            read: false,
        }
    }
    /// Register one failed source without hiding data from another.
    fn fail(&mut self, source: &'static str, error: &io::Error) {
        self.failed.insert((source, why(error)));
    }
    /// List a directory and account for its readability.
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
    /// Read a record. Claude jobs can still be recovered by the matching pass.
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
        let life = life(kind, &record, folder(&path), &self.roster);
        if kind != Source::ClaudeJob && life == Life::Dead {
            self.claims.push(Claim::of(&record, None));
            return None;
        }
        Some(Found {
            kind,
            path,
            record,
            life,
        })
    }

    /// Project only after all record claims and process assignments have been resolved.
    fn render(&mut self, records: &[Found], plan: Matches) {
        let mut ids = HashSet::new();
        let record_ids: Vec<_> = records
            .iter()
            .map(|found| row_id(found, &mut ids))
            .collect();
        for (at, row) in plan.rows.iter().enumerate() {
            let base = &records[row.record];
            let exact = row.worker.is_some();
            let mut shown = self.record_row(base, exact && base.kind == Source::ClaudeJob);
            if let Some(job) = row.job.map(|job| &records[job]) {
                let mut owned = self.record_row(job, exact);
                if exact {
                    for field in ["state", "wait", "parent", "model"] {
                        shown[field] = owned[field].take();
                    }
                    if ended(&job.record) && job.life == Life::Dead {
                        // This job does not list on its own. Its worker makes the listed run live.
                        shown["state"] = json!("running");
                    }
                    if !owned["age_s"].is_null() {
                        shown["age_s"] = owned["age_s"].take();
                    }
                } else {
                    let known = owned["state"] != "unknown";
                    if known {
                        shown["state"] = owned["state"].take();
                    }
                    if known || shown["wait"].is_null() {
                        shown["wait"] = owned["wait"].take();
                    }
                }
            }
            shown["id"] = json!(record_ids[row.record]);
            for &other in &row.others {
                newer(&mut shown, record_age(&records[other].record, self.now));
            }
            self.limits
                .insert(at, limit_of(&base.record, self.table.as_ref()));
            self.agents.push(shown);
        }
        self.roles = plan
            .rows
            .iter()
            .flat_map(|row| std::iter::once(row.record).chain(row.others.iter().copied()))
            .filter_map(|id| {
                let record = &records[id].record;
                Some((
                    record["run_id"].as_str()?.to_owned(),
                    record["role"].as_str()?.to_owned(),
                ))
            })
            .collect();
        let mut related = Vec::new();
        for (mut process, attachment) in std::mem::take(&mut self.running)
            .into_iter()
            .zip(plan.attachments)
        {
            let at = attachment.row;
            let reserved = plan.rows.get(at).filter(|row| row.worker.is_some());
            let job = reserved
                .map(|row| &records[row.job.unwrap_or(row.record)])
                .filter(|found| found.kind == Source::ClaudeJob);
            let mut relation = Relation {
                at,
                pids: process.identities.iter().map(|(pid, _)| *pid).collect(),
                session: None,
                above: None,
                started_in: None,
                wait: None,
            };
            if attachment.owner || reserved.is_none() {
                relation.session = job
                    .and_then(Found::session)
                    .map(str::to_owned)
                    .or_else(|| process.session.take());
                relation.above = process.above;
                relation.started_in = process.started_in.take();
                relation.wait = process.wait.take();
            }
            related.push(relation);
            if at == self.agents.len() {
                self.add(process, attachment.started_by);
            } else if attachment.owner {
                self.fill(at, process, job.is_some());
            }
        }
        relate(&mut self.agents, &related, &self.roles);
    }

    /// The record's fields and its own reason for waiting.
    fn record_row(&self, found: &Found, matched: bool) -> Value {
        let Found {
            kind,
            path,
            record,
            life,
        } = found;
        let job = *kind == Source::ClaudeJob;
        let runtime = match kind {
            Source::Run | Source::Session => "spawner-run",
            Source::ClaudeJob => "claude",
            Source::Lane => "opencode",
        };
        let mut row = project(record, self.host, Some(runtime), Some(self.now));
        if row["name"].is_null() && job {
            row["name"] = json!(folder(path));
        }
        row["wait"] = json!(match row["state"].as_str() {
            _ if record["status"] == "queued" => Some("place"),
            Some("blocked") if job => Some("owner"),
            _ => None,
        });
        let shown = if matched { Life::Alive } else { *life };
        row["state"] = json!(match (shown, row["state"].as_str()) {
            (Life::Alive, _) if ended(record) => "waiting",
            (Life::Alive, Some(state)) if state != "unknown" => state,
            (Life::Alive, _) => "running",
            _ => "unknown",
        });
        row["started_by"] = json!(if job { "claude" } else { "spawner" });
        row["sign_s"] = json!(record_age(record, self.now));
        row["parent"] = json!(record["parent_session"].as_str());
        row
    }

    /// What only the process of a record's run says, put into its row.
    fn fill(&mut self, at: usize, process: Running, job: bool) {
        let mut row = self.agents[at].take();
        row["folder"] = json!(process.folder);
        if job && row["age_s"].is_null() {
            row["age_s"] = json!(process.started.map(|started| (self.now - started).max(0.0)));
        }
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
    /// Project a process with no listed record row.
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
    /// Read the configured OpenCode lane records.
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
/// Keep the job directory or record identity, independently of process visibility.
fn row_id<'a>(found: &'a Found, ids: &mut HashSet<&'a str>) -> Option<String> {
    if found.kind == Source::ClaudeJob {
        return folder(&found.path).map(|job| tag(&format!("claude-job:{job}")));
    }
    let id = found.record["run_id"]
        .as_str()
        .or_else(|| found.session())?;
    if ids.insert(id) {
        return Some(tag(id));
    }
    // If two records of one session name different workers, both can get rows.
    let file = found.path.file_name()?.to_string_lossy();
    let dir = folder(&found.path).unwrap_or_default();
    Some(tag(&format!("spawner-record:{id}:{dir}:{file}")))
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
    for path in inventory.list("claude-jobs", &home.join(".claude/jobs")) {
        if fs::metadata(&path).is_ok_and(|m| !m.is_dir()) {
            continue;
        }
        let path = path.join("state.json");
        records.extend(inventory.find("claude-jobs", Source::ClaudeJob, path, true));
    }
    records.sort_by(|a, b| (a.life, a.kind, &a.path).cmp(&(b.life, b.kind, &b.path)));
    inventory.running.retain(|process| {
        !process
            .worker_identities()
            .iter()
            .any(|id| inventory.roster.confirmed_dead(*id))
    });
    inventory
        .running
        .sort_by(|a, b| a.identities.cmp(&b.identities));
    let plan = Matches::of(
        &records,
        &inventory.running,
        &inventory.roster,
        std::mem::take(&mut inventory.claims),
    );
    inventory.render(&records, plan);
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
