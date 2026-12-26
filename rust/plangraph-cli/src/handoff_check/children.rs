//! The In flight list against what runs: every live direct child is listed, and nothing
//! listed has ended. What cannot be observed on another host is reported as unknown.

use super::Card;
use crate::site::predecessor::{self, Listing};
use pg_worker_core::{
    cleanup_policy, host_command, host_projection, hosts::HostRegistry, session_live,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const REMOTE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct Coverage {
    pub refusals: Vec<String>,
    pub unknown: Vec<String>,
}

/// A run record or a session record, as far as the check reads it.
#[derive(Default)]
struct Entry {
    run: String,
    session: String,
    session_id: String,
    host: String,
    parents: Vec<String>,
    /// A run whose record says it is over.
    ended: bool,
}

enum Life {
    Live,
    Dead,
    Unknown,
}

struct Places {
    routing: PathBuf,
    spawn: PathBuf,
    claude: PathBuf,
    config: PathBuf,
}

impl Places {
    /// None without a home directory or a spawner state: relative paths would read nothing.
    fn from_env() -> Option<Self> {
        let set = |key: &str| std::env::var_os(key).filter(|value| !value.is_empty());
        let home = PathBuf::from(set("HOME").or_else(|| set("USERPROFILE"))?);
        let fleet = predecessor::Places::from_env(&home);
        Some(Self {
            routing: fleet.routing,
            spawn: cleanup_policy::site_state().ok()?,
            claude: fleet.claude,
            config: host_projection::config_dir(&home),
        })
    }
}

/// The records of a directory, each read by `read`; an absent directory holds none.
fn records(
    dir: &Path,
    read: impl Fn(&Path) -> Option<PathBuf>,
    out: &mut Coverage,
) -> Vec<(PathBuf, Value)> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            out.refusals
                .push(format!("cannot list {}: {}", dir.display(), error.kind()));
            return Vec::new();
        }
    };
    let mut found = Vec::new();
    for path in entries.flatten().filter_map(|entry| read(&entry.path())) {
        let text = match fs::read(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                out.refusals.push(format!(
                    "cannot read record {}: {}",
                    path.display(),
                    error.kind()
                ));
                continue;
            }
        };
        match serde_json::from_slice::<Value>(&text) {
            Ok(record) if record.is_object() => found.push((path, record)),
            _ => out
                .refusals
                .push(format!("unreadable record {}", path.display())),
        }
    }
    found
}

fn text(record: &Value, key: &str) -> String {
    record[key].as_str().unwrap_or_default().to_owned()
}

/// Every run of this host's spawner and every launched session, one entry per session.
fn index(places: &Places, out: &mut Coverage) -> Vec<Entry> {
    let mut sessions = BTreeMap::new();
    let launched = records(
        &places.routing.join("launch/sessions"),
        |path| {
            path.extension()
                .is_some_and(|e| e == "json")
                .then(|| path.to_owned())
        },
        out,
    );
    for (path, record) in launched {
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let entry = Entry {
            run: text(&record, "run_id"),
            session: name.to_string(),
            session_id: text(&record, "session_id"),
            host: text(&record, "host"),
            parents: vec![text(&record, "parent")],
            ended: false,
        };
        sessions.insert(entry.session.clone(), entry);
    }
    let mut entries = Vec::new();
    let runs = records(
        &places.spawn.join("runs"),
        |path| path.is_dir().then(|| path.join("record.json")),
        out,
    );
    for (_, record) in runs {
        let status = text(&record, "status");
        let session = text(&record, "fleet_session_name");
        let parents = vec![text(&record, "parent_session")];
        let run = text(&record, "run_id");
        // A run record that names no session still belongs to the session launched as that run.
        let known = if sessions.contains_key(&session) {
            Some(session.clone())
        } else {
            sessions
                .values()
                .find(|entry| session.is_empty() && !run.is_empty() && entry.run == run)
                .map(|entry| entry.session.clone())
        };
        if let Some(entry) = known.and_then(|name| sessions.get_mut(&name)) {
            entry.run = run;
            entry.parents.extend(parents);
            // A record that names the session can end it; otherwise the session list decides.
            if !session.is_empty() {
                entry.ended = !matches!(status.as_str(), "queued" | "running");
            }
            continue;
        }
        entries.push(Entry {
            run,
            session,
            session_id: text(&record, "session_id"),
            host: text(&record, "host"),
            parents,
            ended: !matches!(status.as_str(), "queued" | "running"),
        });
    }
    entries.extend(sessions.into_values());
    entries
}

/// Whether the record's host is this computer.
fn local(host: &str, registry: Option<&HostRegistry>) -> bool {
    if host.is_empty() || std::env::var("FLEET_LOCAL_HOST").is_ok_and(|me| me == host) {
        return true;
    }
    if let Some(found) = registry.and_then(|r| Some((r.resolve(host)?, r.self_host()))) {
        return found.0.id == found.1.id;
    }
    fs::read_to_string("/proc/sys/kernel/hostname").is_ok_and(|me| me.trim() == host)
}

/// The session rows of another host: its own native inventory, or why it cannot be had.
fn remote_rows(
    host: &str,
    registry: Option<&HostRegistry>,
) -> Result<(Vec<Value>, bool), &'static str> {
    let entry = registry
        .and_then(|registry| registry.resolve(host))
        .ok_or("it is not a registered host")?;
    let target = entry
        .ssh_target
        .as_deref()
        .filter(|target| !target.is_empty() && !target.starts_with('-'))
        .ok_or("it has no ssh target")?;
    let output = host_command::capture(
        Command::new("ssh")
            .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", target])
            .arg("pg-spawnd agents-view --json --local"),
        REMOTE_TIMEOUT,
    )
    .ok()
    .filter(|output| output.status.success())
    .ok_or("it cannot be reached")?;
    let view: Value =
        serde_json::from_slice(&output.stdout).map_err(|_| "its inventory is unreadable")?;
    let inventory = &view["hosts"][0];
    let rows = inventory["agents"]
        .as_array()
        .filter(|_| inventory["readable"] == true)
        .ok_or("its inventory is unreadable")?;
    let failed = inventory["failed_sources"]
        .as_array()
        .ok_or("its inventory is unreadable")?;
    Ok((rows.clone(), !failed.iter().any(hides_rows)))
}

/// Whether this failed source of `pg-spawnd agents-view` may hold rows that are not listed.
fn hides_rows(failed: &Value) -> bool {
    match failed["source"].as_str() {
        Some("claude-jobs" | "claude-roster" | "opencode-lanes") => true,
        // A record directory that was never made holds nothing.
        Some("runs" | "sessions") => failed["reason"] != "missing",
        _ => false,
    }
}

/// Reads each source of life at most once.
struct Observer<'a> {
    places: &'a Places,
    registry: Option<HostRegistry>,
    listing: Option<Option<Listing>>,
    remotes: BTreeMap<String, Result<(Vec<Value>, bool), &'static str>>,
}

impl Observer<'_> {
    fn life(&mut self, entry: &Entry, out: &mut Coverage) -> Life {
        if entry.ended {
            return Life::Dead;
        }
        if entry.session.is_empty() {
            return Life::Live;
        }
        if local(&entry.host, self.registry.as_ref()) {
            let claude = &self.places.claude;
            let listing = self.listing.get_or_insert_with(|| Listing::read(claude));
            let Some(listing) = listing else {
                out.refusals.push(format!(
                    "cannot tell whether {} runs: the session list or its roster is unreadable",
                    entry.session
                ));
                return Life::Unknown;
            };
            let id = Some(entry.session_id.as_str()).filter(|id| !id.is_empty());
            return if listing.running(&entry.session, id) {
                Life::Live
            } else {
                Life::Dead
            };
        }
        let registry = self.registry.as_ref();
        let rows = self
            .remotes
            .entry(entry.host.clone())
            .or_insert_with(|| remote_rows(&entry.host, registry));
        let (rows, complete) = match rows {
            Ok(found) => found,
            Err(why) => {
                out.unknown
                    .push(format!("{} on {}: {why}", entry.session, entry.host));
                return Life::Unknown;
            }
        };
        match rows
            .iter()
            .find(|row| row["name"] == entry.session.as_str())
        {
            Some(row) if row["state"] != "unknown" => Life::Live,
            None if *complete => Life::Dead,
            _ => {
                out.unknown.push(format!(
                    "{} on {}: its state is not known",
                    entry.session, entry.host
                ));
                Life::Unknown
            }
        }
    }
}

/// The entry an In flight id names: an exact id, or a unique run prefix of eight characters.
fn named<'a>(entries: &'a [Entry], id: &str) -> Option<&'a Entry> {
    let exact = entries.iter().find(|entry| {
        [&entry.run, &entry.session, &entry.session_id]
            .iter()
            .any(|known| !known.is_empty() && *known == id)
            || id.len() == 8 && entry.session_id.get(..8) == Some(id)
    });
    exact.or_else(|| {
        let mut matches = entries
            .iter()
            .filter(|entry| id.len() >= 8 && entry.run.starts_with(id));
        matches.next().filter(|_| matches.next().is_none())
    })
}

/// None where this system cannot be asked whether a process id runs.
fn pid_runs(pid: u32) -> Option<bool> {
    cfg!(target_os = "linux").then(|| {
        fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|stat| !session_live::exited_stat(&stat))
    })
}

/// Compare the card's In flight ids with the runs and sessions of this fleet.
pub(super) fn check(card: &Card) -> Coverage {
    let mut out = Coverage::default();
    let Some(places) = Places::from_env() else {
        out.refusals
            .push("cannot read the fleet records: no home directory".into());
        return out;
    };
    let entries = index(&places, &mut out);
    let registry = HostRegistry::load(&places.config.join("hosts.json")).ok();
    let mut observer = Observer {
        places: &places,
        registry,
        listing: None,
        remotes: BTreeMap::new(),
    };
    let mut listed = Vec::new();
    for id in &card.in_flight {
        if let Some(pid) = id.strip_prefix("pid:") {
            match pid.parse().ok().map(pid_runs) {
                Some(Some(true)) => {}
                Some(None) => out
                    .unknown
                    .push(format!("{id}: this system cannot be asked")),
                None | Some(Some(false)) => out
                    .refusals
                    .push(format!("In flight lists {id}, which is not running")),
            }
        } else if let Some(entry) = named(&entries, id) {
            listed.push((&entry.run, &entry.session));
            if matches!(observer.life(entry, &mut out), Life::Dead) {
                out.refusals
                    .push(format!("In flight lists {id}, which has ended"));
            }
        }
    }
    let own = entries.iter().find(|entry| entry.session == card.session);
    let session_role = card
        .session
        .rsplit_once('-')
        .filter(|(_, seq)| seq.len() >= 4 && seq.bytes().all(|b| b.is_ascii_digit()))
        .map_or(card.session.as_str(), |(role, _)| role);
    let me: Vec<&str> = [
        Some(card.session.as_str()),
        Some(session_role),
        own.map(|entry| entry.session_id.as_str()),
        own.and_then(|entry| entry.session_id.get(..8)),
    ]
    .into_iter()
    .flatten()
    .filter(|id| !id.is_empty())
    .collect();
    for entry in &entries {
        let child =
            entry.session != card.session && entry.parents.iter().any(|p| me.contains(&p.as_str()));
        if !child || listed.contains(&(&entry.run, &entry.session)) {
            continue;
        }
        if matches!(observer.life(entry, &mut out), Life::Live) {
            let name = if entry.session.is_empty() {
                &entry.run
            } else {
                &entry.session
            };
            out.refusals
                .push(format!("live child {name} is not listed in In flight"));
        }
    }
    out.refusals.sort();
    out.refusals.dedup();
    out.unknown.sort();
    out.unknown.dedup();
    out
}
