//! The writers of this computer, for `sessions.waiting`: running spawner and launcher writers,
//! and agent programs that work in a writer clone.
use super::probe::{Probe, SystemProbe};
use crate::ci_watch::github::repository;
use crate::feeder::places::{local_rows, ListedRun, Records};
use crate::site::config::{expand, SiteConfig};
use pg_worker_core::host_command::output;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const ROOTS: &str = "PLANGRAPH_HAND_WRITER_ROOTS";
/// The env file the writer units load; a command over SSH has to read it itself.
const ENV_FILE: &str = ".config/plangraph/hand-writer-reaper.env";
const AGENTS: [&str; 4] = ["claude", "codex", "opencode", "agy"];
const GIT_LIMIT: Duration = Duration::from_secs(2);
/// What the commit times of all clones share, so that a census answers in the asking check's time.
const COMMITS_LIMIT: Duration = Duration::from_secs(8);

/// What one computer says about who writes there.
#[derive(Debug, Default, Deserialize, Serialize)]
pub(super) struct Census {
    pub schema: u32,
    pub writers: Vec<Writer>,
    pub activity: Vec<Activity>,
    pub note: Option<String>,
}

/// One running writer, named by its item's project, its clone's repository, or both.
#[derive(Debug, Default, Deserialize, Serialize)]
pub(super) struct Writer {
    pub project: Option<String>,
    pub repository: Option<String>,
}

/// A run or a commit, named only as the last activity of a standing project.
#[derive(Debug, Default, Deserialize, Serialize)]
pub(super) struct Activity {
    pub project: Option<String>,
    pub repository: Option<String>,
    pub kind: String,
    pub at: i64,
}

/// Print this computer's census as one JSON line.
pub(super) fn print(home: &Path, env: &BTreeMap<String, String>) -> Result<(), String> {
    let site = SiteConfig::load(home)?;
    let repo = expand(home, &site.paths.checkout);
    let rows = local_rows(env, home, &repo, false, Records::All)?;
    let probe = SystemProbe { env: env.clone() };
    let census = census(&probe, home, rows, Path::new("/proc"), COMMITS_LIMIT)?;
    let line = serde_json::to_string(&census).map_err(|e| e.to_string())?;
    println!("{line}");
    Ok(())
}

/// Join the run rows of this computer with the agent programs and commits of its writer clones.
/// The writers are all read or the census fails; commit times only until `commits` is used up,
/// which the note then says.
pub(super) fn census(
    probe: &dyn Probe,
    home: &Path,
    rows: Vec<ListedRun>,
    proc_root: &Path,
    commits: Duration,
) -> Result<Census, String> {
    let roots = roots(probe, home)?;
    let mut census = Census {
        schema: 1,
        note: roots
            .is_empty()
            .then(|| "no writer clone roots are set".into()),
        ..Census::default()
    };
    let mut origins = BTreeMap::new();
    for ListedRun { run, row, .. } in rows {
        let project = std::iter::once(&run.item_key)
            .chain(&run.item_keys)
            .find_map(|key| key.split_once(':'))
            .map(|(project, _)| project.to_owned());
        // The folder names the project of a run whose item does not.
        let folder = match (&project, run.cwd.as_str()) {
            (None, Some(cwd)) => origin(Path::new(cwd), &mut origins),
            _ => Err("it names no folder".into()),
        };
        let writes = run.writer()
            && run.status == "running"
            && !run.writer_place_released
            && row["stale"] != true;
        let repository = folder.as_ref().ok().cloned();
        if writes {
            // A writer that no project can be named for would leave its project looking idle.
            if let (None, Err(error)) = (&project, &folder) {
                return Err(format!(
                    "cannot read the origin of a writer's folder: {error}"
                ));
            }
            census.writers.push(Writer {
                project: project.clone(),
                repository: repository.clone(),
            });
        }
        let at = ["started", "ended"]
            .iter()
            .filter_map(|name| row[*name].as_f64())
            .fold(None, |best: Option<f64>, at| {
                Some(best.map_or(at, |b| b.max(at)))
            });
        if let Some(at) = at {
            census.activity.push(Activity {
                project,
                repository,
                kind: "run".into(),
                at: at as i64,
            });
        }
    }
    let clones = clones(probe, &roots)?;
    for folder in agent_folders(proc_root)? {
        let Some(clone) = clones.iter().find(|clone| folder.starts_with(clone)) else {
            continue;
        };
        let repository = origin(clone, &mut origins)
            .map_err(|error| format!("cannot read the origin of a writer clone: {error}"))?;
        census.writers.push(Writer {
            project: None,
            repository: Some(repository),
        });
    }
    let end = Instant::now() + commits;
    for (read, clone) in clones.iter().enumerate() {
        if Instant::now() >= end {
            let left = clones.len() - read;
            census.note = Some(format!("no time for the commits of {left} writer clones"));
            break;
        }
        let Ok(repository) = origin(clone, &mut origins) else {
            continue;
        };
        if let Some(at) = last_commit(clone) {
            census.activity.push(Activity {
                project: None,
                repository: Some(repository),
                kind: "commit".into(),
                at,
            });
        }
    }
    Ok(census)
}

/// The writer clone roots: the effective setting, else the writer units' env file.
fn roots(probe: &dyn Probe, home: &Path) -> Result<Vec<PathBuf>, String> {
    let set = probe.setting(ROOTS).filter(|value| !value.is_empty());
    let value = match set {
        Some(value) => value.to_owned(),
        None => match probe.read_file(&home.join(ENV_FILE))? {
            None => String::new(),
            Some(bytes) => String::from_utf8_lossy(&bytes)
                .lines()
                .filter_map(|line| line.trim().strip_prefix(ROOTS)?.strip_prefix('='))
                .map(|value| value.trim_matches(['"', '\'']).to_owned())
                .next_back()
                .unwrap_or_default(),
        },
    };
    Ok(std::env::split_paths(&value)
        .filter(|path| path.is_absolute())
        .collect())
}

/// The clones directly under the roots.
fn clones(probe: &dyn Probe, roots: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut clones = Vec::new();
    for root in roots {
        for folder in probe.list_dir(root)? {
            if probe_exists(&folder.join(".git"))? {
                clones.push(folder.canonicalize().map_err(|e| e.to_string())?);
            }
        }
    }
    Ok(clones)
}

fn probe_exists(path: &Path) -> Result<bool, String> {
    path.try_exists()
        .map_err(|error| format!("cannot read a writer clone: {error}"))
}

/// The repository slug of a folder's `origin`, read once per folder.
fn origin(
    folder: &Path,
    seen: &mut BTreeMap<PathBuf, Result<String, String>>,
) -> Result<String, String> {
    seen.entry(folder.to_owned())
        .or_insert_with(|| repository(&git(folder, &["remote", "get-url", "origin"])?))
        .clone()
}

/// The time of the newest commit of a clone's head.
fn last_commit(clone: &Path) -> Option<i64> {
    git(clone, &["log", "-1", "--format=%ct"])
        .ok()?
        .parse()
        .ok()
}

fn git(folder: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    pg_worker_core::host_command::isolate_git(&mut command);
    command.arg("-C").arg(folder).args(args);
    let bytes = output(&mut command, GIT_LIMIT).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

/// Whether a command line starts an agent program, also through `node`.
fn is_agent(command: &[u8]) -> bool {
    let mut words = command.split(|byte| *byte == 0).map(|word| {
        let word = String::from_utf8_lossy(word);
        let name = word.rsplit('/').next().unwrap_or_default();
        name.strip_suffix(".js").unwrap_or(name).to_owned()
    });
    let first = words.next().unwrap_or_default();
    let program = match first.as_str() {
        "node" => words.next().unwrap_or_default(),
        _ => first,
    };
    AGENTS.contains(&program.as_str())
}

/// The working folders of this user's running agent programs.
#[cfg(target_os = "linux")]
fn agent_folders(proc_root: &Path) -> Result<Vec<PathBuf>, String> {
    use std::io::ErrorKind::NotFound;
    use std::os::unix::fs::MetadataExt;
    let own = std::fs::metadata(proc_root.join("self"))
        .map_err(|e| format!("cannot read the own process: {e}"))?
        .uid();
    let unread = |error: std::io::Error| format!("cannot read the process list: {error}");
    let mut folders = Vec::new();
    for entry in std::fs::read_dir(proc_root).map_err(unread)? {
        let entry = entry.map_err(unread)?;
        let name = entry.file_name();
        if !name.to_string_lossy().bytes().all(|b| b.is_ascii_digit())
            || !entry.metadata().is_ok_and(|meta| meta.uid() == own)
        {
            continue;
        }
        let path = entry.path();
        let Ok(command) = std::fs::read(path.join("cmdline")) else {
            continue;
        };
        if !is_agent(&command) {
            continue;
        }
        match std::fs::read_link(path.join("cwd")) {
            Ok(folder) => folders.push(folder),
            // The process ended since it was listed.
            Err(error) if error.kind() == NotFound => {}
            Err(error) => return Err(format!("cannot read an agent's folder: {error}")),
        }
    }
    Ok(folders)
}

#[cfg(not(target_os = "linux"))]
fn agent_folders(_: &Path) -> Result<Vec<PathBuf>, String> {
    Err("the process list needs Linux".into())
}

#[cfg(all(test, target_os = "linux"))]
#[path = "writers_tests.rs"]
mod tests;
