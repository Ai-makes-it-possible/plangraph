//! External reference reads for the question projection and single-item checks.
use super::{Object, Observed, Python, Reference, Result};
use pg_worker_core::host_command;
use std::{
    collections::BTreeMap,
    io,
    process::Command,
    time::{Duration, Instant},
};

/// The audit fields of a running batch belong to it even while the request lock is free.
const AUDIT_FIELDS: [&str; 4] = [
    "_oversight_meta_list",
    "_oversight_ops",
    "_oversight_fail",
    "_oversight_denied_written",
];

/// Let other requests run while something outside the database is read.
fn unlocked<'py, T>(
    py: &'py Python,
    store: &Object<'py>,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if store.attr_or_none("_batch")?.truth()? {
        return work(); // The batch holds the writer; its references were read before.
    }
    let audit = AUDIT_FIELDS
        .iter()
        .map(|name| store.attr_or_none(name))
        .collect::<Result<Vec<_>>>()?;
    let timing = py.module("plangraph.keeper.timing")?;
    let outside = timing.method("outside_request_lock", &[])?;
    let result = py.with(&outside, |_| work());
    for (name, value) in AUDIT_FIELDS.into_iter().zip(audit) {
        store.set(name, &value)?;
    }
    result
}

/// The configured checkout and default ref of a project.
fn repository<'py>(
    py: &'py Python,
    store: &Object<'py>,
    project: &str,
) -> Result<Option<(String, String)>> {
    let git = store.method("_adapter", &[&py.text("git")?])?;
    if !git.truth()? {
        return Ok(None);
    }
    let project = py.text(project)?;
    let path = git.method("repo_path", &[&project])?;
    if !path.truth()? {
        return Ok(None);
    }
    let reference = git.method("repo_ref", &[&project])?;
    Ok(Some((py.decode(&path)?, py.decode(&reference)?)))
}

/// Run one read-only git command inside the allotted window.
fn git(repo: &str, args: &[&str], deadline: Instant) -> io::Result<Vec<u8>> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0");
    host_command::output(&mut command, left)
}

/// Keep timeouts unknown and treat a completed failure as a reference that cannot open.
fn observed_git(found: io::Result<bool>) -> Option<bool> {
    match found {
        Ok(found) => Some(found),
        Err(error) if error.kind() == io::ErrorKind::TimedOut => None,
        Err(_) => Some(false),
    }
}

/// Read a decision, document or pull request. A timed-out lookup remains unknown.
pub(super) fn opens_outside<'py>(
    py: &'py Python,
    store: &Object<'py>,
    reference: &Reference,
    deadline: Instant,
) -> Result<Option<bool>> {
    match reference {
        Reference::Item(_) => Ok(Some(false)),
        Reference::Decision(id) => {
            let adapter = store.method("_adapter", &[&py.text("decisions")?])?;
            if !adapter.truth()? {
                return Ok(Some(false));
            }
            let id = py.text(id)?;
            unlocked(py, store, || {
                match adapter
                    .attr("has")?
                    .call_preserving_error(&[&id], || Ok(()))?
                {
                    Some(found) => found.truth(),
                    None => {
                        py.clear_exception(); // An unreadable log opens nothing.
                        Ok(false)
                    }
                }
            })
            .map(Some)
        }
        Reference::Document { repo, path } => {
            let Some((checkout, branch)) = repository(py, store, repo)? else {
                return Ok(Some(false));
            };
            unlocked(py, store, || {
                Ok(observed_git(py.native(|| {
                    // A clone without origin's branch has only its own to read. Else the file
                    // must be on origin's: an old local branch may still hold a removed one.
                    let name = branch.strip_prefix("refs/heads/").unwrap_or(&branch);
                    let origin = format!("refs/remotes/origin/{name}");
                    let list = ["for-each-ref", "--format=%(refname)", &origin];
                    // Without an answer neither branch is known to be the right one.
                    let found = git(&checkout, &list, deadline)?;
                    let listed = found.split(|b| *b == b'\n').any(|l| l == origin.as_bytes());
                    let at = if listed { &origin } else { &branch };
                    Ok(git(
                        &checkout,
                        &["cat-file", "-t", &format!("{at}:{path}")],
                        deadline,
                    )?
                    .starts_with(b"blob"))
                })))
            })
        }
        Reference::Pull { repo, number } => {
            let Some((checkout, _)) = repository(py, store, repo)? else {
                return Ok(Some(false));
            };
            let head = format!("refs/pull/{number}/head");
            unlocked(py, store, || {
                Ok(observed_git(py.native(|| {
                    let list = ["ls-remote", "--exit-code", "origin", &head];
                    git(&checkout, &list, deadline).map(|_| true)
                })))
            })
        }
    }
}

/// Share the remaining lookup time without starting children in unusably short windows.
fn allowance(now: Instant, deadline: Instant, pending: usize) -> Instant {
    const MIN_WINDOW: Duration = Duration::from_millis(100);
    let left = deadline.saturating_duration_since(now);
    let windows = (left.as_millis() / MIN_WINDOW.as_millis()).max(1);
    let shares = u32::try_from(windows.min(pending as u128)).unwrap_or(u32::MAX);
    now + left / shares
}

/// Try preferred scopes first, and reserve a window for the remaining possible scopes.
pub(super) fn read_observations(
    wanted: BTreeMap<Reference, bool>,
    incomplete: bool,
    deadline: Instant,
    clock: impl Fn() -> Instant,
    mut open: impl FnMut(&Reference, Instant) -> Result<Option<bool>>,
) -> Result<Observed> {
    let mut pending: Vec<_> = wanted.into_iter().collect();
    pending.sort_by_key(|(reference, preferred)| {
        (!matches!(reference, Reference::Decision(_)), !preferred)
    });
    let mut remaining = pending
        .iter()
        .filter(|(reference, _)| !matches!(reference, Reference::Decision(_)))
        .count();
    let mut observed = BTreeMap::new();
    let mut retry = Vec::new();
    for (reference, _) in pending {
        if matches!(reference, Reference::Decision(_)) {
            observed.insert(reference.clone(), open(&reference, deadline)?);
            continue;
        }
        let now = clock();
        let window = allowance(now, deadline, remaining);
        remaining -= 1;
        let found = if now < deadline {
            open(&reference, window)?
        } else {
            None
        };
        if found.is_none() && window < deadline {
            retry.push(reference);
        } else {
            observed.insert(reference, found);
        }
    }
    // A true timeout from a short first attempt can still use otherwise unspent time.
    let remaining = retry.len();
    for (index, reference) in retry.into_iter().enumerate() {
        let now = clock();
        let found = if now < deadline {
            open(&reference, allowance(now, deadline, remaining - index))?
        } else {
            None
        };
        observed.insert(reference, found);
    }
    Ok(Observed::from_reads(observed, incomplete))
}
