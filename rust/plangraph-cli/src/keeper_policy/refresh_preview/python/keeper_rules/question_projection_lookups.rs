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
                let timing = py.module("plangraph.keeper.timing")?;
                let seconds = deadline
                    .saturating_duration_since(Instant::now())
                    .as_secs_f64();
                let seconds = timing.method("io_timeout", &[&py.json(&seconds)?])?;
                if !seconds.truth()? {
                    return Ok(None);
                }
                let budget = timing.method("io_budget", &[&seconds])?;
                py.with(&budget, |_| {
                    let found = match adapter
                        .attr("has")?
                        .call_preserving_error(&[&id], || Ok(()))?
                    {
                        Some(found) => found.truth()?,
                        None => {
                            py.clear_exception(); // An unreadable log opens nothing.
                            false
                        }
                    };
                    if timing.method("io_timeout", &[&py.int(1)?])?.truth()? {
                        Ok(Some(found))
                    } else {
                        Ok(None)
                    }
                })
            })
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

/// Try current fields in preferred scopes first, and leave time for possible rollbacks.
pub(super) fn read_observations(
    wanted: BTreeMap<Reference, bool>,
    incomplete: bool,
    deadline: Instant,
    clock: impl Fn() -> Instant,
    mut open: impl FnMut(&Reference, Instant) -> Result<Option<bool>>,
) -> Result<Observed> {
    const SPECULATIVE_DECISION_WINDOW: Duration = Duration::from_secs(1);
    let speculative_decision = |reference: &Reference, preferred: bool| {
        !preferred && matches!(reference, Reference::Decision(_))
    };
    let mut pending: Vec<_> = wanted.into_iter().collect();
    pending.sort_by_key(|(reference, preferred)| {
        (!preferred, speculative_decision(reference, *preferred))
    });
    let count = pending.len();
    let mut observed = BTreeMap::new();
    let mut retry = Vec::new();
    let mut first_preferred_pull = true;
    for (index, (reference, preferred)) in pending.into_iter().enumerate() {
        let now = clock();
        let speculative = speculative_decision(&reference, preferred);
        let share = allowance(now, deadline, count - index);
        let window = if speculative {
            share.min(now + SPECULATIVE_DECISION_WINDOW)
        } else if preferred
            && matches!(reference, Reference::Pull { .. })
            && std::mem::take(&mut first_preferred_pull)
        {
            // Give at least one applicable PR a usable window even when several are openable.
            share.max(now + deadline.saturating_duration_since(now) * 2 / 3)
        } else {
            share
        };
        let found = if now < deadline {
            open(&reference, window)?
        } else {
            None
        };
        if found.is_none() && window < deadline && !speculative {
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

#[cfg(test)]
mod tests {
    use super::super::{
        check_edit,
        projection::project_with_work,
        projection_tests::{edit, question, store, written_ref},
    };
    use super::*;
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
    use serde_json::json;
    use std::cell::Cell;

    /// Even a decision that would open must use an observation once the batch takes the writer.
    #[test]
    fn followup_omitted_decision_never_calls_adapter_under_writer() {
        let Some(py) = interpreter_for(
            module_path!(),
            "followup_omitted_decision_never_calls_adapter_under_writer",
        ) else {
            return;
        };
        let mut row = question();
        row["description"] = json!(written_ref("D-7"));
        let store = store(&py, &json!({"demo:Q":row}));
        let adapter = py
            .module("types")
            .unwrap()
            .method("SimpleNamespace", &[])
            .unwrap();
        let yes = py.json(&json!(true)).unwrap();
        let has = py
            .module("unittest.mock")
            .unwrap()
            .attr("Mock")
            .unwrap()
            .call(&[], &[("return_value", &yes)])
            .unwrap();
        adapter.set("has", &has).unwrap();
        store
            .set("_adapter", &py.select_page(&adapter).unwrap())
            .unwrap();
        let op = edit(json!({"title":"After?"}));
        let (wanted, incomplete) = project_with_work(&py, &store, std::slice::from_ref(&op), 0)
            .unwrap()
            .into_lookups();
        assert!(wanted.is_empty() && incomplete);
        let observed = Observed::from_reads(BTreeMap::new(), incomplete);
        let fields = op["fields"].as_object().unwrap();
        let calls = || {
            has.attr("call_count")
                .unwrap()
                .decode_json::<usize>()
                .unwrap()
        };
        if check_edit(&py, &store, "demo:Q", &row, fields, &observed).unwrap() {
            panic!(
                "decision-only edit accepted with {} adapter calls under the writer",
                calls()
            );
        }
        let refusal = py.exception_summary().unwrap();
        assert_eq!(calls(), 0, "decision adapter called under the writer");
        assert!(refusal.contains("send a smaller batch"));
        store
            .set("_batch", &py.json(&json!(false)).unwrap())
            .unwrap();
        assert!(check_edit(&py, &store, "demo:Q", &row, fields, &Observed::new()).unwrap());
        assert_eq!(calls(), 1);
    }

    /// Two applicable PRs taking five seconds each can still open one reference.
    #[test]
    fn followup_preferred_pull_gets_a_usable_window() {
        let pull = |number| Reference::Pull {
            repo: "demo".into(),
            number,
        };
        let start = Instant::now();
        let clock = Cell::new(start);
        let deadline = start + Duration::from_secs(8);
        let seen = read_observations(
            BTreeMap::from([(pull(7), true), (pull(8), true)]),
            false,
            deadline,
            || clock.get(),
            |_, limit| {
                assert!(limit <= deadline);
                let completion = clock.get() + Duration::from_secs(5);
                clock.set(completion.min(limit));
                Ok((completion <= limit).then_some(true))
            },
        )
        .unwrap();
        assert_eq!(seen.get(&pull(7)), Some(&Some(true)));
    }
}
