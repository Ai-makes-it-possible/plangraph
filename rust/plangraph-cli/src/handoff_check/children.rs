//! The live children of a role: sessions launched with `--parent <role>` and spawner runs a
//! session of the role started. The card must name each one, and the successor's digest
//! lists them. A child whose computer cannot be read is carried as unknown, not finished.

use super::{
    card::Card,
    evidence,
    hosts::{self, File, Hosts},
    listing::{self, Listing},
    runs::{self, Runs},
    Places,
};
use pg_worker_core::session_live::Life;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs, io,
    path::{Path, PathBuf},
};

/// The in-flight task kinds of a session that die with it.
const SUBAGENT_KINDS: [&str; 5] = ["local_agent", "remote_agent", "subagent", "agent", "fork"];
/// One live child of a role.
pub struct Child {
    pub is_run: bool,
    pub name: String,
    pub worktree: String,
    pub status_file: String,
    /// The last line of its status file, redacted.
    pub last: String,
    /// Its computer or the session list could not be read.
    pub unknown: bool,
}

/// `build-L1-0412` -> `build-L1`.
pub(super) fn role_of(name: &str) -> String {
    crate::site::resume::role_of(name, &BTreeMap::new())
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?)
        .ok()
        .filter(Value::is_object)
}

/// The `*.json` files of a directory; an absent directory holds none.
fn json_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "json") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// The launch record of every session whose parent is `role`, that the role's record lists as
/// a child or that `launch/children/<role>.txt` names.
fn records(places: &Places, role: &str) -> io::Result<BTreeMap<String, Value>> {
    let launch = places.routing.join("launch");
    let own = launch.join(format!("{role}.json"));
    let mut listed: BTreeSet<String> = read_json(&own)
        .and_then(|doc| doc["children"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|child| child.as_str().map(str::to_owned))
        .collect();
    match fs::read_to_string(launch.join(format!("children/{role}.txt"))) {
        Ok(text) => listed.extend(
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned),
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    // A session name carries a counter; other generations of this role are not its children.
    let child = |name: &str| {
        let base = role_of(name);
        base != name && base != role
    };
    let mut found = BTreeMap::new();
    for path in json_files(&launch)?
        .into_iter()
        .filter(|path| *path != own)
        .chain(json_files(&launch.join("sessions"))?)
    {
        let Some(doc) = read_json(&path) else {
            continue;
        };
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let name = doc["session_name"].as_str().unwrap_or(&stem).to_owned();
        let parent = doc["parent"].as_str().map(role_of);
        if child(&name) && (parent.as_deref() == Some(role) || listed.contains(&name)) {
            found.insert(name, doc);
        }
    }
    for name in listed.into_iter().filter(|name| child(name)) {
        found.entry(name).or_insert(Value::Null);
    }
    Ok(found)
}

/// The writer status file of a launch record: `status_file`, else the prompt
/// `<x>.brief.md` -> `<x>.status`.
fn status_file_of(doc: &Value) -> Option<String> {
    doc["status_file"].as_str().map(str::to_owned).or_else(|| {
        let prompt = doc["prompt_file"].as_str()?;
        Some(format!("{}.status", prompt.strip_suffix(".brief.md")?))
    })
}

/// The last line of a child's status file, read on the computer that holds it.
fn last_line(path: &str, host: Option<&str>, places: &Places, hosts: &Hosts) -> String {
    let Some(host) = host else {
        let path = evidence::expand(path, &places.home);
        let regular = fs::metadata(&path).is_ok_and(|found| found.is_file());
        if !regular || evidence::secret_path(&path, places) {
            return "-".into();
        }
        return evidence::read_tail(&path)
            .map_or_else(|_| "-".into(), |tail| evidence::shown_line(&tail));
    };
    let script = hosts::tail_script(&[path.to_owned()]);
    match hosts
        .ask(host, &script)
        .and_then(|answer| hosts::files(&answer, 1))
        .and_then(|mut files| files.pop())
    {
        Some(File::Tail(tail)) => evidence::shown_line(&tail),
        Some(_) => "-".into(),
        None => "- (host unreachable)".into(),
    }
}

/// Every live child of `role`; an error when the launch records cannot be read.
pub(super) fn live(
    places: &Places,
    hosts: &Hosts,
    known: &Runs,
    role: &str,
) -> io::Result<Vec<Child>> {
    let records = records(places, role)?;
    let mut listings: HashMap<Option<String>, Option<Listing>> = HashMap::new();
    let mut out = Vec::new();
    for (name, doc) in &records {
        let host = doc["host"]
            .as_str()
            .filter(|host| !hosts.is_local(host))
            .map(str::to_owned);
        let listing = listings.entry(host.clone()).or_insert_with(|| match &host {
            Some(host) => listing::remote(host, hosts),
            None => listing::local(places, hosts),
        });
        let row = listing
            .as_ref()
            .and_then(|listing| listing.row(name, doc["session_id"].as_str()));
        let unknown = listing.is_none();
        let running = row
            .zip(listing.as_ref())
            .is_some_and(|(row, l)| l.is_live(row));
        if !unknown && !running {
            continue;
        }
        // The prompt file of a record is a path of the computer that launched: for a session
        // elsewhere only a recorded status file names one there.
        let status = match host {
            None => status_file_of(doc),
            Some(_) => doc["status_file"].as_str().map(str::to_owned),
        };
        let worktree = doc["cwd"]
            .as_str()
            .or_else(|| row?["cwd"].as_str())
            .unwrap_or("-");
        out.push(Child {
            is_run: false,
            name: name.clone(),
            worktree: evidence::scrub(worktree),
            last: status.as_deref().map_or_else(
                || "-".into(),
                |path| last_line(path, host.as_deref(), places, hosts),
            ),
            status_file: evidence::scrub(status.as_deref().unwrap_or("-")),
            unknown,
        });
    }
    for row in &known.rows {
        let parent = row["parent_session"]
            .as_str()
            .or_else(|| row["completion"]["parent_session"].as_str());
        // A launched session has its own run record; it is already listed by its name.
        let same_session = row["fleet_session_name"]
            .as_str()
            .is_some_and(|name| records.contains_key(name));
        if parent.map(role_of).as_deref() != Some(role) || same_session {
            continue;
        }
        let life = runs::state_of(row, hosts);
        if life == Life::Dead {
            continue;
        }
        let status = row["status_file"].as_str();
        let host = row["host"].as_str().filter(|host| !hosts.is_local(host));
        let worktree = row["worktree"]
            .as_str()
            .or_else(|| row["cwd"].as_str())
            .unwrap_or("-");
        out.push(Child {
            is_run: true,
            name: row["run_id"].as_str().unwrap_or_default().to_owned(),
            worktree: evidence::scrub(worktree),
            last: status.map_or_else(|| "-".into(), |path| last_line(path, host, places, hosts)),
            status_file: evidence::scrub(status.unwrap_or("-")),
            unknown: life == Life::Unknown,
        });
    }
    Ok(out)
}

/// The job directories (`~/.claude/jobs/<id>`) that can belong to `session`: its launch
/// record's `job_id` (the session id moves on clear and compact), the id's prefix, and every
/// job whose transcript is this session's.
fn job_ids(places: &Places, session: &str) -> Vec<String> {
    let launch = places.routing.join("launch");
    let mut ids = Vec::new();
    let mut session_id = None;
    for path in [
        launch.join(format!("sessions/{session}.json")),
        launch.join(format!("{}.json", role_of(session))),
    ] {
        let Some(doc) = read_json(&path).filter(|doc| doc["session_name"] == session) else {
            continue;
        };
        ids.extend(doc["job_id"].as_str().map(str::to_owned));
        session_id = session_id.or_else(|| doc["session_id"].as_str().map(str::to_owned));
    }
    if let Some(id) = session_id.or_else(|| places.session_id.clone()) {
        ids.push(id.chars().take(8).collect());
        let transcript = format!("/{id}.jsonl");
        for job in fs::read_dir(places.claude.join("jobs"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if read_json(&job.path().join("state.json")).is_some_and(|state| {
                state["linkScanPath"]
                    .as_str()
                    .is_some_and(|path| path.ends_with(&transcript))
            }) {
                ids.push(job.file_name().to_string_lossy().into_owned());
            }
        }
    }
    ids.retain(|id| !id.is_empty() && !id.contains(['/', '\\', '.']));
    ids.dedup();
    ids
}

/// The kinds of the in-session subagents that the session's job state lists in flight; Err
/// when a job state is there and does not tell.
fn subagents(places: &Places, session: &str) -> Result<Vec<String>, String> {
    for id in job_ids(places, session) {
        let path = places.claude.join("jobs").join(&id).join("state.json");
        let unknown = |why: &str| format!("the job state of {id} {why}");
        let state = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
                .ok()
                .filter(Value::is_object)
                .ok_or_else(|| unknown("is not a JSON object"))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(unknown(&format!("cannot be read: {error}"))),
        };
        let flight = &state["inFlight"];
        if flight.is_null() || flight["tasks"].as_u64() == Some(0) {
            continue;
        }
        let kinds: Vec<String> = flight["kinds"]
            .as_array()
            .ok_or_else(|| unknown("counts tasks in flight without their kinds"))?
            .iter()
            .filter_map(Value::as_str)
            .filter(|kind| SUBAGENT_KINDS.contains(kind))
            .map(str::to_owned)
            .collect();
        if !kinds.is_empty() {
            return Ok(kinds);
        }
    }
    Ok(Vec::new())
}

/// The words of a line that can be an id: a word with a path separator names a file.
fn words(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| c.is_whitespace() || ",;:=|()[]<>\"'`".contains(c))
        .filter(|word| !word.contains(['/', '\\']))
        .map(|word| word.trim_matches('.'))
        .filter(|word| !word.is_empty())
}

/// Whether the words of `## In flight` name this child: a session by its full name, a run by
/// its id or by a prefix of at least 8 characters that no other live child run shares.
fn named(child: &Child, words: &[&str], run_ids: &[&str]) -> bool {
    if !child.is_run {
        return words.contains(&child.name.as_str());
    }
    let id = child.name.strip_prefix("run-").unwrap_or(&child.name);
    words.iter().any(|word| {
        let word = word.strip_prefix("run-").unwrap_or(word);
        word.len() >= 8
            && id.starts_with(word)
            && run_ids
                .iter()
                .filter(|other| other.starts_with(word))
                .count()
                == 1
    })
}

/// The reasons for a card that omits a live child of its role or was written while an
/// in-session subagent runs.
pub(super) fn reasons(card: &Card, places: &Places, hosts: &Hosts, known: &Runs) -> Vec<String> {
    let Some(header) = &card.header else {
        return Vec::new();
    };
    let role = role_of(&header.session);
    let flight: Vec<&str> = card
        .section("In flight")
        .iter()
        .flat_map(|(_, line)| words(line))
        .collect();
    let mut out = Vec::new();
    if !known.unreadable.is_empty() {
        out.push(format!(
            "spawner records cannot be read, so the live child runs are unknown: repair {}",
            evidence::scrub(&known.unreadable.join(", "))
        ));
    }
    match live(places, hosts, known, &role) {
        Ok(children) => {
            let run_ids: Vec<&str> = children
                .iter()
                .filter(|child| child.is_run)
                .map(|child| child.name.strip_prefix("run-").unwrap_or(&child.name))
                .collect();
            for child in children.iter().filter(|c| !named(c, &flight, &run_ids)) {
                out.push(format!(
                    "\"## In flight\" omits live child {} {} (worktree {}, status file {}, last: {}{}): list it and pass it to the successor",
                    if child.is_run { "run" } else { "session" },
                    child.name,
                    child.worktree,
                    child.status_file,
                    child.last,
                    if child.unknown { "; liveness unknown: it could not be observed" } else { "" },
                ));
            }
        }
        Err(error) => out.push(format!(
            "cannot read the launch records, so the live children are unknown: {error}"
        )),
    }
    match subagents(places, &header.session) {
        Ok(kinds) if kinds.is_empty() => {}
        Ok(kinds) => out.push(format!(
            "in-session subagent running ({}): wait for it or stop it before writing the card",
            kinds.join(", ")
        )),
        Err(why) => out.push(format!(
            "cannot tell whether an in-session subagent runs: {why}"
        )),
    }
    out
}
