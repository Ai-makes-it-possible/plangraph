//! Resolve record and process ownership before projecting inventory rows.
use crate::agent_view_liveness::{identities, Claim, Found, Life, Roster, Source};
use crate::agent_view_processes::Running;
pub(super) use pg_worker_core::resource_history::harness::session_tag as tag;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

type Identity = (u32, u64);

/// The records of a row and the process allowed to supply its details.
pub(super) struct Row {
    pub(super) record: usize,
    pub(super) job: Option<usize>,
    pub(super) others: Vec<usize>,
    pub(super) worker: Option<usize>,
}

impl Row {
    /// Start a row with the record that names it.
    fn new(record: usize, worker: Option<usize>) -> Self {
        Self {
            record,
            job: None,
            others: vec![],
            worker,
        }
    }
}

/// Where a scanned process goes and whether it supplies the row's process details.
pub(super) struct Attachment {
    pub(super) row: usize,
    pub(super) owner: bool,
    pub(super) started_by: &'static str,
}

#[derive(Default)]
pub(super) struct Matches {
    pub(super) rows: Vec<Row>,
    pub(super) attachments: Vec<Attachment>,
}

/// The name of the folder that holds `path`: for a job, its id.
pub(super) fn folder(path: &Path) -> Option<&str> {
    path.parent()?.file_name()?.to_str()
}

/// Keep record identities independently of process visibility.
pub(super) fn record_ids(records: &[Found]) -> Vec<Option<String>> {
    let mut ids = HashSet::new();
    records
        .iter()
        .map(|found| row_id(found, &mut ids))
        .collect()
}

/// Use the job directory or record identity to distinguish rows.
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

/// Index process identities. A wrapper can name its agent, but a launcher above it cannot
/// reserve a job or record row as if it were the worker itself.
fn workers(running: &[Running]) -> HashMap<Identity, usize> {
    let mut found = HashMap::new();
    for (at, process) in running.iter().enumerate() {
        for &id in process.worker_identities() {
            found.entry(id).or_insert(at);
        }
    }
    found
}

/// The job of each worker and the worker of each job. A direct roster key has priority
/// over a session alias, and all roster assignments precede any job-record assignment.
fn pair_jobs(
    records: &[Found],
    running: &[Running],
    roster: &Roster,
    workers: &HashMap<Identity, usize>,
) -> (Vec<Option<usize>>, Vec<Option<usize>>) {
    let mut by_job = vec![None; records.len()];
    let mut by_worker = vec![None; running.len()];
    for direct in [Some(true), Some(false), None] {
        for (job, found) in records.iter().enumerate() {
            if found.kind != Source::ClaudeJob || by_job[job].is_some() {
                continue;
            }
            let entry = roster.identity(folder(&found.path), found.session());
            let mut reserve = |id: Identity| {
                let Some(&worker) = workers.get(&id) else {
                    return false;
                };
                if running[worker].program != "claude" || by_worker[worker].is_some() {
                    return false;
                }
                by_job[job] = Some(worker);
                by_worker[worker] = Some(job);
                true
            };
            match direct {
                Some(direct) => {
                    if let Some((id, _)) = entry.filter(|&(_, keyed)| keyed == direct) {
                        reserve(id);
                    }
                }
                None if !entry.is_some_and(|(id, keyed)| keyed && roster.confirmed_dead(id)) => {
                    identities(&found.record).any(reserve);
                }
                None => {}
            }
        }
    }
    (by_job, by_worker)
}

/// IDs that any listed non-job record names together are one session.
#[derive(Default)]
struct Aliases(HashMap<String, String>);

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Id(String),
    File(PathBuf),
}

impl Aliases {
    /// Follow the aliases to a common id.
    fn root<'a>(&'a self, mut id: &'a str) -> &'a str {
        while let Some(next) = self.0.get(id) {
            id = next;
        }
        id
    }

    /// Resolve every alias before choosing the owner of any row.
    fn of(records: &[Found]) -> Self {
        let mut aliases = Self::default();
        for found in records
            .iter()
            .filter(|found| found.kind != Source::ClaudeJob)
        {
            if let (Some(run), Some(session)) = (found.record["run_id"].as_str(), found.session()) {
                let (run, session) = (aliases.root(run), aliases.root(session));
                if run != session {
                    aliases.0.insert(session.to_owned(), run.to_owned());
                }
            }
        }
        aliases
    }

    /// A nameless record is identified by its file.
    fn keys(&self, found: &Found) -> Vec<Key> {
        let ids = [found.record["run_id"].as_str(), found.session()];
        let keys: Vec<_> = ids
            .into_iter()
            .flatten()
            .map(|id| Key::Id(self.root(id).to_owned()))
            .collect();
        if keys.is_empty() {
            vec![Key::File(found.path.clone())]
        } else {
            keys
        }
    }
}

/// Find the row of a session or the file when the record has no identity.
fn shared(rows: &HashMap<Key, usize>, keys: &[Key]) -> Option<usize> {
    keys.iter().find_map(|key| rows.get(key).copied())
}

impl Matches {
    /// Assign one row and one relationship owner to each agent before any row is rendered.
    pub(super) fn of(
        records: &mut [Found],
        running: &mut Vec<Running>,
        roster: &Roster,
        mut claims: Vec<Claim>,
    ) -> Self {
        records.sort_by(|a, b| (a.life, a.kind, &a.path).cmp(&(b.life, b.kind, &b.path)));
        running.retain(|process| {
            !process
                .worker_identities()
                .iter()
                .any(|id| roster.confirmed_dead(*id))
        });
        running.sort_by(|a, b| a.identities.cmp(&b.identities));
        let workers = workers(running);
        let (by_job, by_worker) = pair_jobs(records, running, roster, &workers);
        let aliases = Aliases::of(records);
        let keys: Vec<_> = records.iter().map(|record| aliases.keys(record)).collect();
        let mut plan = Self::default();
        let mut by_key = HashMap::new();
        let mut by_process = vec![None; running.len()];
        let paired_sessions: HashSet<_> = keys
            .iter()
            .enumerate()
            .filter(|(i, _)| by_job[*i].is_some())
            .flat_map(|(_, keys)| keys)
            .collect();
        let named: Vec<_> = records
            .iter()
            .enumerate()
            .map(|(i, found)| {
                if !matches!(found.kind, Source::Run | Source::Session) {
                    return None;
                }
                let scanned =
                    || identities(&found.record).filter_map(|id| workers.get(&id).copied());
                scanned()
                    .find(|&worker| by_worker[worker].is_some())
                    .or_else(|| {
                        // A record that names a different Claude worker cannot lend its row to
                        // the paired job of a shared session.
                        keys[i]
                            .iter()
                            .any(|key| paired_sessions.contains(key))
                            .then(|| scanned().find(|&worker| running[worker].program == "claude"))
                            .flatten()
                    })
            })
            .collect();
        let mut preferred = HashMap::new();
        for (index, worker) in named.iter().enumerate() {
            if let Some(worker) = worker {
                for key in &keys[index] {
                    preferred.entry(key.clone()).or_insert(*worker);
                }
            }
        }
        for (index, found) in records
            .iter()
            .enumerate()
            .filter(|(_, f)| f.kind != Source::ClaudeJob)
        {
            let keys = &keys[index];
            let worker = named[index].or_else(|| shared(&preferred, keys));
            let row = match worker {
                Some(worker) => *by_process[worker].get_or_insert_with(|| {
                    let mut row = Row::new(index, Some(worker));
                    row.job = by_worker[worker];
                    plan.push(row)
                }),
                None => shared(&by_key, keys).unwrap_or_else(|| plan.push(Row::new(index, None))),
            };
            for key in keys {
                by_key.entry(key.clone()).or_insert(row);
            }
            plan.note(row, index);
            claims.push(Claim::of(&found.record, Some(row)));
        }
        // A session without a named worker first takes a job with an exact process match.
        // Unpaired jobs may still share that row, without taking ownership away from it.
        for paired in [true, false] {
            for (job, found) in records
                .iter()
                .enumerate()
                .filter(|(_, f)| f.kind == Source::ClaudeJob)
            {
                let worker = by_job[job];
                if worker.is_some() != paired {
                    continue;
                }
                let listed = found.life != Life::Dead;
                if !listed && !paired {
                    claims.push(Claim::of(&found.record, None));
                    continue;
                }
                let keys = &keys[job];
                let same_session = shared(&by_key, keys);
                let row = match worker {
                    Some(worker) => *by_process[worker].get_or_insert_with(|| {
                        if let Some(row) =
                            same_session.filter(|&row| plan.rows[row].worker.is_none())
                        {
                            plan.rows[row].worker = Some(worker);
                            plan.rows[row].job = Some(job);
                            row
                        } else {
                            plan.push(Row::new(job, Some(worker)))
                        }
                    }),
                    None => same_session.unwrap_or_else(|| plan.push(Row::new(job, None))),
                };
                for key in keys {
                    by_key.entry(key.clone()).or_insert(row);
                }
                let entry = &mut plan.rows[row];
                if !paired
                    && entry.worker.is_none()
                    && records[entry.record].kind != Source::ClaudeJob
                {
                    entry.job.get_or_insert(job);
                }
                plan.note(row, job);
                // A finished job recovered from the scan cannot claim a manual resume.
                let legacy = listed.then_some(same_session.unwrap_or(row));
                claims.push(Claim::of(&found.record, legacy));
            }
        }
        plan.attach(running, &claims, &by_process);
        plan
    }

    /// Allocate a row before filling it.
    fn push(&mut self, row: Row) -> usize {
        let index = self.rows.len();
        self.rows.push(row);
        index
    }

    /// Keep the sign of life from other records represented by this row.
    fn note(&mut self, row: usize, record: usize) {
        let entry = &mut self.rows[row];
        if entry.record != record {
            entry.others.push(record);
        }
    }

    /// Assign remaining processes by the legacy claims. Only the owner supplies the folder.
    /// A reserved row also takes its wait and parent from that owner.
    fn attach(&mut self, running: &[Running], claims: &[Claim], by_process: &[Option<usize>]) {
        let mut next = self.rows.len();
        let mut filled: Vec<_> = self.rows.iter().map(|r| r.worker.is_some()).collect();
        for (index, process) in running.iter().enumerate() {
            let by_pid = |c: &&Claim| c.pids.iter().any(|id| process.identities.contains(id));
            let by_session = |c: &&Claim| process.session.is_some() && c.session == process.session;
            let attachment = if let Some(row) = by_process[index] {
                Attachment {
                    row,
                    owner: true,
                    started_by: "spawner",
                }
            } else {
                match claims
                    .iter()
                    .find(|c| c.row.is_some() && by_pid(c))
                    .or_else(|| claims.iter().find(by_session))
                    .or_else(|| claims.iter().find(by_pid))
                {
                    Some(Claim { row: Some(row), .. }) => Attachment {
                        row: *row,
                        owner: !std::mem::replace(&mut filled[*row], true),
                        started_by: "spawner",
                    },
                    claim => {
                        let row = next;
                        next += 1;
                        Attachment {
                            row,
                            owner: true,
                            started_by: if claim.is_some() { "spawner" } else { "hand" },
                        }
                    }
                }
            };
            self.attachments.push(attachment);
        }
    }
}
