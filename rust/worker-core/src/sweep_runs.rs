//! Run ownership and terminal status authority for native and legacy worktrees.
use serde_json::Value;
use std::{
    cell::OnceCell,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    time::Instant,
};

pub use crate::run::record::releases_ownership as terminal;

/// Preserve the original global refusal for unrecognized protocol statuses.
pub fn known(status: &str) -> bool {
    terminal(status)
        || crate::run::record::Status::parse(status).is_some()
        || matches!(status, "starting" | "claimed" | "unknown" | "cancelling")
}

/// Whether a run row has ended and left no surviving process; an unknown or missing status or a
/// malformed survivor list is an error, never a guess.
pub fn finished(row: &Value) -> io::Result<bool> {
    let status = row["status"]
        .as_str()
        .ok_or_else(|| io::Error::other("run status unavailable"))?;
    // A native writer waiting for work still owns its lane and checkout.
    let waiting_native_writer = status == "waiting" && row["run_kind"] == "native-codex";
    if !(known(status) || waiting_native_writer) {
        return Err(io::Error::other("unknown run status"));
    }
    let survivors = match row.get("survivors") {
        None => false,
        Some(Value::Array(pids)) => !pids.is_empty(),
        Some(_) => return Err(io::Error::other("invalid survivor records")),
    };
    Ok(terminal(status) && !survivors && !pending_recovery(row))
}

/// Retain the run until Git recovery or explicit discard acknowledgment is recorded.
pub fn pending_recovery(row: &Value) -> bool {
    row["reason"] == "uncommitted_edits"
        && row["recovered_head"].is_null()
        && row["recovery_discarded"] != true
}
fn read(path: &Path) -> io::Result<Value> {
    serde_json::from_slice(&fs::read(path)?).map_err(io::Error::other)
}

/// A saved cancellation with no surviving processes can release its warm-cache grace.
pub(crate) fn cancelled_target(state: &Path, name: &str) -> bool {
    read(&state.join("runs").join(name).join("record.json")).is_ok_and(|row| {
        row["status"] == "cancelled"
            && row["ended"].as_f64().is_some_and(|ended| ended > 0.0)
            && finished(&row).is_ok_and(|finished| finished)
    })
}
fn root(state: &Path, name: &str) -> io::Result<PathBuf> {
    let path = state.join(name);
    match path.canonicalize() {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(path),
        Err(error) => Err(error),
    }
}

#[derive(Default)]
pub(crate) struct TargetRunOwnership {
    pub(crate) active: bool,
    pub(crate) protected: bool,
    pub(crate) known: bool,
    pub(crate) repo: Option<PathBuf>,
}

/// The names below one state directory's `runs`, listed once for the lookups of a pass.
#[derive(Default)]
pub struct RunIndex(OnceCell<Vec<OsString>>);

impl RunIndex {
    /// The listing; one that ran out of time or failed is not kept.
    fn names(&self, state: &Path, deadline: Option<Instant>) -> io::Result<&[OsString]> {
        if let Some(names) = self.0.get() {
            return Ok(names);
        }
        let mut names = Vec::new();
        match fs::read_dir(state.join("runs")) {
            Ok(records) => {
                for entry in records {
                    within(deadline)?;
                    names.push(entry?.file_name());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        Ok(self.0.get_or_init(|| names))
    }
}

/// `TimedOut` once the deadline has passed.
fn within(deadline: Option<Instant>) -> io::Result<()> {
    if deadline.is_some_and(|end| Instant::now() >= end) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}

/// Resolve a per-run target, including the launcher's eight-hex-digit short run name.
/// Every matching record can veto removal when short names collide.
pub(crate) fn target_run_ownership(
    state: &Path,
    id: &str,
    deadline: Option<Instant>,
    policy: &crate::cleanup_policy::Policy,
) -> io::Result<TargetRunOwnership> {
    target_run_ownership_in(&RunIndex::default(), state, id, deadline, policy)
}

/// [`target_run_ownership`] over a listing that the caller's other lookups share.
pub(crate) fn target_run_ownership_in(
    index: &RunIndex,
    state: &Path,
    id: &str,
    deadline: Option<Instant>,
    policy: &crate::cleanup_policy::Policy,
) -> io::Result<TargetRunOwnership> {
    let short = id.strip_prefix("run-").is_some_and(|suffix| {
        suffix.len() == 8 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
    });
    let mut ownership = TargetRunOwnership::default();
    let mut repos = std::collections::BTreeSet::new();
    for name in index.names(state, deadline)? {
        within(deadline)?;
        if !name.to_str().is_some_and(|name| {
            name == id
                || id.strip_prefix("run-") == Some(name)
                || (short
                    && name.len() == 36
                    && name.starts_with(id)
                    && name[4..].bytes().all(|byte| byte.is_ascii_hexdigit()))
        }) {
            continue;
        }
        let row = read(&state.join("runs").join(name).join("record.json"))?;
        ownership.active |= !finished(&row)?;
        ownership.known = true;
        if let Some(repo) = row.get("repo").filter(|repo| !repo.is_null()) {
            let repo = PathBuf::from(
                repo.as_str()
                    .filter(|repo| !repo.is_empty())
                    .ok_or_else(|| io::Error::other("invalid run repository"))?,
            );
            ownership.protected |= policy.protects_repo_until(&repo, deadline)?;
            repos.insert(repo);
        }
        for checkout in paths(&row)? {
            ownership.protected |= policy.protects_repo_until(&checkout, deadline)?;
        }
    }
    if repos.len() == 1 {
        ownership.repo = repos.into_iter().next();
    }
    Ok(ownership)
}

pub(crate) fn paths(row: &Value) -> io::Result<Vec<PathBuf>> {
    let mut values = vec![row.get("checkout"), row.get("cwd")];
    if let Some(worktree) = row.get("run_worktree").filter(|v| !v.is_null()) {
        values.push(Some(&worktree["path"]));
    }
    if let Some(attempts) = row.get("worktree_attempts").filter(|v| !v.is_null()) {
        for attempt in attempts
            .as_array()
            .ok_or_else(|| io::Error::other("invalid worktree attempts"))?
        {
            values.push(Some(&attempt["path"]));
        }
    }
    let mut paths = Vec::new();
    for value in values.into_iter().flatten().filter(|v| !v.is_null()) {
        let value = if value.is_object() {
            &value["path"]
        } else {
            value
        };
        let path = PathBuf::from(
            value
                .as_str()
                .ok_or_else(|| io::Error::other("invalid run checkout"))?,
        );
        if !path.is_absolute() {
            return Err(io::Error::other("run checkout must be absolute"));
        }
        paths.push(path.canonicalize().unwrap_or(path));
    }
    Ok(paths)
}
/// Whether runs used this checkout and every one of them ended failed, cancelled or with its
/// processes gone. An unreadable record is an error: it could name the checkout.
pub(crate) fn gave_up(state: &Path, checkout: &Path) -> io::Result<bool> {
    let records = match fs::read_dir(state.join("runs")) {
        Ok(records) => records,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let mut named = false;
    for entry in records {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let row = match read(&entry.path().join("record.json")) {
            Ok(row) => row,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let used = paths(&row)?;
        if !used.iter().any(|path| path.starts_with(checkout)) {
            continue;
        }
        // A run whose recorded processes are gone ends stalled, and gave its work up too.
        let dead = row["status"] == "stalled" && row["reason"] == "dead_pid";
        let failed = matches!(row["status"].as_str(), Some("failed" | "cancelled"));
        if !finished(&row)? || !(failed || dead) {
            return Ok(false);
        }
        // Only a run of the checkout itself says that its work was given up.
        named |= used.iter().any(|path| path == checkout);
    }
    Ok(named)
}

/// Native paths have a direct owning record; legacy attempt paths need explicit metadata.
pub fn check(state: &Path, path: &Path) -> io::Result<()> {
    if state.as_os_str().is_empty() {
        return Err(io::Error::other("empty run state path"));
    }
    let state = state.canonicalize()?;
    check_canonical(&state, &path.canonicalize()?)
}

/// A quarantine receipt keeps the original canonical path after the Git move.
#[cfg(unix)]
pub(crate) fn check_original(state: &Path, path: &Path) -> io::Result<()> {
    check_canonical(state, path)
}

fn check_canonical(state: &Path, path: &Path) -> io::Result<()> {
    // Inventory records resolved worktree paths, including relocated state roots.
    let native = root(state, "runs")?;
    let legacy = root(state, "worktrees")?;
    if let Ok(relative) = path.strip_prefix(&native) {
        let run = relative
            .components()
            .next()
            .ok_or_else(|| io::Error::other("run path unavailable"))?;
        if !finished(&read(&native.join(run).join("record.json"))?)? {
            return Err(io::Error::other("nonterminal run"));
        }
    } else if path.starts_with(legacy)
        || crate::work_disks::configured_roots().any(|root| path.starts_with(root))
    {
        let mut owned = false;
        for entry in fs::read_dir(&native)? {
            let row = read(&entry?.path().join("record.json"))?;
            let done = finished(&row)?;
            // A selected clone ancestor does not prove ownership of an attempt.
            if paths(&row)?.iter().any(|p| p.starts_with(path)) {
                owned = true;
                if !done {
                    return Err(io::Error::other("nonterminal run"));
                }
            }
        }
        if !owned {
            return Err(io::Error::other("legacy run record unavailable"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn waiting_native_writer_retains_run_ownership() {
        let mut row = json!({"run_kind": "native-codex", "status": "waiting"});
        assert!(!finished(&row).unwrap());
        row["survivors"] = json!("invalid");
        assert_eq!(
            finished(&row).unwrap_err().to_string(),
            "invalid survivor records"
        );
        row["run_kind"] = json!("review");
        assert_eq!(
            finished(&row).unwrap_err().to_string(),
            "unknown run status"
        );
    }

    #[test]
    fn stalled_no_leg_lets_native_and_legacy_worktrees_be_swept() {
        let state = tempfile::tempdir().unwrap();
        let run = state.path().join("runs/run-fixture");
        let native = run.join("checkout");
        let legacy = state.path().join("worktrees/attempt");
        fs::create_dir_all(&native).unwrap();
        fs::create_dir_all(&legacy).unwrap();
        let mut record = json!({"status":"stalled_no_leg","cwd":legacy});
        let record_path = run.join("record.json");
        fs::write(&record_path, record.to_string()).unwrap();
        check(state.path(), &native).unwrap();
        check(state.path(), &legacy).unwrap();

        record["survivors"] = json!([123]);
        fs::write(record_path, record.to_string()).unwrap();
        assert!(check(state.path(), &native).is_err());
        assert!(check(state.path(), &legacy).is_err());
    }

    #[test]
    fn a_dead_pid_run_gave_its_work_up_and_another_stall_did_not() {
        let state = tempfile::tempdir().unwrap();
        let run = state.path().join("runs/run-fixture");
        let checkout = state.path().join("worktrees/attempt");
        fs::create_dir_all(&run).unwrap();
        for (reason, given_up) in [("dead_pid", true), ("round_cap", false)] {
            let record = json!({"status":"stalled", "reason":reason, "cwd":checkout});
            fs::write(run.join("record.json"), record.to_string()).unwrap();
            let gave = gave_up(state.path(), &checkout).unwrap();
            assert_eq!(gave, given_up, "{reason}");
        }
    }

    #[test]
    fn one_index_lists_the_runs_once_and_a_late_listing_is_not_kept() {
        let state = tempfile::tempdir().unwrap();
        fs::create_dir_all(state.path().join("runs/first")).unwrap();
        let index = RunIndex::default();
        let past = Some(Instant::now());
        let late = index.names(state.path(), past).unwrap_err();
        assert_eq!(late.kind(), io::ErrorKind::TimedOut);
        assert_eq!(index.names(state.path(), None).unwrap().len(), 1);

        fs::create_dir(state.path().join("runs/second")).unwrap();
        assert_eq!(index.names(state.path(), None).unwrap().len(), 1);
        let fresh = RunIndex::default();
        assert_eq!(fresh.names(state.path(), None).unwrap().len(), 2);
    }
}
