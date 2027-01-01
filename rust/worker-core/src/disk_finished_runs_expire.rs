//! Build output of old terminal runs. Everything else in a run folder stays, logs included.
use crate::{
    cleanup_policy::{self, Policy},
    disk_hygiene::{scan_hygiene_tree, Guards, HygieneInventory, Report},
    reap_journal::{self, RETENTION},
    reap_run_dirs, sweep_runs,
};
use std::{
    collections::BTreeMap,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

/// Rebuildable Cargo output inside the run's own checkout, relative to the run folder. This is
/// the only list: logs, records, ledgers, requests and witnesses stay because an ended session
/// is resumed from them; a name not listed here stays.
pub(crate) const BUILD_OUTPUT: &[&str] = &[
    "worktree/target",
    "worktree/rust/target",
    "worktree/rust/worker/target",
];

/// The terminal runs' output is reclaimed this long after the run ended.
const AGE: Duration = RETENTION;

/// One pass's inputs. The locks, the journal and the policy checks are the stage's own.
pub(super) struct Pass<'a> {
    pub state: &'a Path,
    pub pins: &'a Path,
    pub now: SystemTime,
    pub end: Instant,
    pub apply: bool,
    pub unlink: &'a dyn Fn() -> bool,
    pub referenced_by_unit: &'a dyn Fn(&Path) -> io::Result<bool>,
}

/// A path of a run folder and what it frees.
struct Found {
    path: PathBuf,
    bytes: u64,
    device: u64,
}

/// Remove the build output of terminal runs that ended more than seven days ago. A run of a
/// protected project, a run whose record or project cannot be read, a symlink and
/// a path that something has open or changed recently stay. A failed process inventory ends
/// the pass.
pub(super) fn sweep(
    pass: &Pass<'_>,
    inventory: &dyn Fn(Instant) -> io::Result<HygieneInventory>,
    report: &mut Report,
    freed: &mut BTreeMap<u64, u64>,
) {
    let root = pass.state.join("runs");
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    let mut processes: Option<HygieneInventory> = None;
    let mut unknown = 0usize;
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let run = entry.path();
        if !run
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(crate::run::record::valid_run_id)
        {
            continue;
        }
        if Instant::now() >= pass.end {
            report.skip_failed(&root, "", &io::ErrorKind::TimedOut.into());
            break;
        }
        let mut found = Vec::new();
        let result = one_run(
            pass,
            &run,
            inventory,
            &mut processes,
            &mut unknown,
            &mut found,
        );
        for item in &found {
            record_found(pass, report, freed, item);
        }
        if let Err(error) = result {
            report.skip_failed(&run, "run output: ", &error);
            if error.to_string() == INVENTORY {
                break;
            }
        }
    }
    if unknown > 0 {
        report.skipped.push(format!(
            "{unknown} terminal runs older than seven days kept: project cannot be read"
        ));
    }
}

const INVENTORY: &str = "process inventory unavailable";

fn record_found(
    pass: &Pass<'_>,
    report: &mut Report,
    freed: &mut BTreeMap<u64, u64>,
    item: &Found,
) {
    report.actions.push(format!(
        "{} {} bytes={}",
        if pass.apply {
            "removed"
        } else {
            "would-remove"
        },
        item.path.display(),
        item.bytes
    ));
    if pass.apply {
        crate::hygiene_watchdog::freed(item.bytes);
        report.freed_bytes = report.freed_bytes.saturating_add(item.bytes);
        let total = freed.entry(item.device).or_default();
        *total = total.saturating_add(item.bytes);
    } else {
        report.projected.project(&item.path, item.bytes);
    }
}

/// What the record of a run allows.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    /// Not terminal, too young, a protected project or not a run folder.
    Keep,
    /// Terminal and old, but no project can be derived from the record.
    ProjectUnknown,
    /// Terminal, old and unprotected; the repository when the record names one.
    Clean(Option<PathBuf>),
}

/// The projects a record names: its repository and the prefixes of its item keys. None when the
/// record names none or its item keys name different ones.
fn projects(row: &serde_json::Value, repo: Option<&Path>) -> Option<Vec<String>> {
    let mut names = Vec::new();
    if let Some(repo) = repo {
        names.push(repo.file_name()?.to_str()?.to_owned());
    }
    let mut keys: Vec<&str> = row["item_key"].as_str().into_iter().collect();
    if let Some(list) = row["item_keys"].as_array() {
        keys.extend(list.iter().filter_map(|key| key.as_str()));
    }
    let mut prefixes = keys
        .iter()
        .map(|key| key.split_once(':').map(|(project, _)| project))
        .collect::<Option<Vec<_>>>()?;
    prefixes.sort_unstable();
    prefixes.dedup();
    if prefixes.len() > 1 || prefixes.first().is_some_and(|name| name.is_empty()) {
        return None;
    }
    names.extend(prefixes.into_iter().map(str::to_owned));
    (!names.is_empty()).then_some(names)
}

fn eligible(pass: &Pass<'_>, run: &Path) -> io::Result<Verdict> {
    if !run.symlink_metadata()?.is_dir() {
        return Ok(Verdict::Keep);
    }
    let path = run.join("record.json");
    let meta = path.symlink_metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("run record is not a regular file"));
    }
    let bytes = fs::read(&path)?;
    // A protected name anywhere in the record keeps the run, before any other reading.
    if Policy::contains_reserved_project_name(&String::from_utf8_lossy(&bytes)) {
        return Ok(Verdict::Keep);
    }
    let row: serde_json::Value = serde_json::from_slice(&bytes)?;
    if !sweep_runs::finished(&row)? {
        return Ok(Verdict::Keep);
    }
    let ended = match row["ended"]
        .as_f64()
        .filter(|time| *time > 0.0)
        .and_then(|secs| Duration::try_from_secs_f64(secs).ok())
    {
        Some(since_epoch) => SystemTime::UNIX_EPOCH + since_epoch,
        None => meta.modified()?,
    };
    if pass.now.duration_since(ended).unwrap_or_default() <= AGE {
        return Ok(Verdict::Keep);
    }
    let repo = row["repo"].as_str().map(Path::new);
    if repo.is_some_and(|path| !path.is_absolute()) {
        return Ok(Verdict::ProjectUnknown);
    }
    let Some(names) = projects(&row, repo) else {
        return Ok(Verdict::ProjectUnknown);
    };
    let policy = Policy::load()?;
    if names.iter().any(|name| policy.protects_project_name(name))
        || repo.is_some_and(|path| policy.protects_path(path))
    {
        return Ok(Verdict::Keep);
    }
    Ok(Verdict::Clean(repo.map(Path::to_path_buf)))
}

/// The listed directories that exist as real directories, untouched for the age.
fn candidates(pass: &Pass<'_>, run: &Path) -> io::Result<Vec<Found>> {
    let cutoff = pass.now.checked_sub(AGE).unwrap_or(SystemTime::UNIX_EPOCH);
    let mut found = Vec::new();
    for relative in BUILD_OUTPUT {
        let mut path = run.to_path_buf();
        let parts: Vec<_> = relative.split('/').collect();
        let mut real = true;
        for part in &parts {
            path.push(part);
            match path.symlink_metadata() {
                Ok(meta) if meta.is_dir() => (),
                Ok(_) => real = false,
                Err(error) if error.kind() == io::ErrorKind::NotFound => real = false,
                Err(error) => return Err(error),
            }
            if !real {
                break;
            }
        }
        if !real {
            continue;
        }
        let meta = path.symlink_metadata()?;
        reap_journal::check_mounts(&path)?;
        let (bytes, newest) = scan_hygiene_tree(&path, pass.end)?;
        if newest > cutoff {
            continue;
        }
        found.push(Found {
            path,
            bytes,
            device: meta.dev(),
        });
    }
    Ok(found)
}

fn one_run(
    pass: &Pass<'_>,
    run: &Path,
    inventory: &dyn Fn(Instant) -> io::Result<HygieneInventory>,
    processes: &mut Option<HygieneInventory>,
    unknown: &mut usize,
    out: &mut Vec<Found>,
) -> io::Result<()> {
    let repo = match eligible(pass, run)? {
        Verdict::Keep => return Ok(()),
        Verdict::ProjectUnknown => {
            *unknown += 1;
            return Ok(());
        }
        Verdict::Clean(repo) => repo,
    };
    let found = candidates(pass, run)?;
    if found.is_empty() {
        return Ok(());
    }
    let guards = Guards::load(pass.pins, pass.state)?;
    if found.iter().any(|item| guards.protects(&item.path)) {
        return Err(io::Error::other("pinned or in use"));
    }
    if processes.is_none() {
        *processes = Some(inventory(pass.end).map_err(|error| match error.kind() {
            io::ErrorKind::TimedOut => error,
            _ => io::Error::other(INVENTORY),
        })?);
    }
    let processes = processes.as_ref().expect("inventory was just read");
    if processes.blocks(run) || found.iter().any(|item| processes.blocks(&item.path)) {
        return Err(io::Error::other("process inventory protects run"));
    }
    for item in &found {
        if (pass.referenced_by_unit)(&item.path)? {
            return Err(io::Error::other("unit references run output"));
        }
    }
    if !pass.apply {
        *out = found;
        return Ok(());
    }
    let _writer = reap_run_dirs::lock_writer(run)?;
    // Under the writer locks the run must still qualify and show the same paths.
    let fresh = eligible(pass, run)?;
    let again = candidates(pass, run)?;
    if fresh != Verdict::Clean(repo.clone())
        || again.len() != found.len()
        || again
            .iter()
            .zip(&found)
            .any(|(a, b)| a.path != b.path || a.device != b.device)
        || Guards::load(pass.pins, pass.state)?.protects(run)
    {
        return Err(io::Error::other("run output changed"));
    }
    for item in again {
        let path = item.path.clone();
        let result = cleanup_policy::remove_until(
            &path,
            repo.as_deref(),
            Some(pass.state),
            "finished-run-output",
            Some(pass.end),
            || cleanup_policy::last_step(Some(pass.end), pass.unlink, || fs::remove_dir_all(&path)),
        );
        result?;
        out.push(item);
    }
    Ok(())
}

#[cfg(test)]
#[path = "disk_finished_runs_expire_tests.rs"]
mod tests;
