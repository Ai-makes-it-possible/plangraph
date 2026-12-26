//! Verify exact Plan-Item trailers against a bounded, pinned set of lane tips.
use super::{Claim, Object, Python, Result};
use crate::keeper_policy::{deploy_snapshot::objects::trailer_values, is_commit_id};
use pg_worker_core::host_command::capture_with_stdout_limit;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

pub(super) struct Observation {
    pin: Pin,
    pub(super) deadline: Instant,
    pub commits: BTreeSet<String>,
}

#[derive(PartialEq, Eq)]
struct Pin {
    repo: PathBuf,
    tips: BTreeMap<String, String>,
    base: String,
}

impl Observation {
    /// The current release floor observed with the lane refs.
    pub(super) fn base(&self) -> &str {
        &self.pin.base
    }
}

/// Tighten the existing Keeper Git and decisions adapters to this pass's remaining I/O budget.
pub(super) fn bounded<T>(
    py: &Python,
    deadline: Instant,
    read: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let seconds = deadline
        .saturating_duration_since(Instant::now())
        .as_secs_f64();
    if seconds == 0.0 {
        return Err("claim scan budget expired".into());
    }
    let scope = py
        .module("plangraph.keeper.timing")?
        .method("io_budget", &[&py.json(&seconds)?])?;
    py.with(&scope, |_| read())
}

/// Resolve the project's existing repository adapter and read all its lane refs.
fn pin(py: &Python, store: &Object<'_>, claim: &Claim) -> Result<Pin> {
    let git = store.method("_adapter", &[&py.text("git")?])?;
    let repo: Option<String> = git
        .method("repo_path", &[&py.text(&claim.project)?])?
        .decode_json()?;
    let repo = repo.ok_or("the claim has no registered repository")?;
    let sources = py.module("plangraph.keeper.context_sources")?;
    let found = sources.method(
        "_refs",
        &[
            &git,
            &py.text(&repo)?,
            &py.module("builtins")?.attr("True")?,
        ],
    )?;
    if !found.truth()? {
        return Err("lane refs could not be verified".into());
    }
    let names: Vec<String> = found.tuple_at(0)?.decode_json()?;
    let tips: BTreeMap<String, String> = found.tuple_at(2)?.decode_json()?;
    if tips.is_empty() || tips.len() != names.len() || !tips.values().all(|sha| is_commit_id(sha)) {
        return Err("lane ref observation is incomplete".into());
    }
    let base: Option<String> = store
        .method("_ref_head", &[&py.text(&claim.project)?])?
        .decode_json()?;
    let base = base
        .filter(|sha| is_commit_id(sha))
        .ok_or("claim release base is unreadable")?;
    Ok(Pin {
        repo: PathBuf::from(repo),
        tips,
        base,
    })
}

/// Read all reachable lane commits in the current claim's interval from immutable object IDs.
pub(super) fn observe(
    py: &Python,
    store: &Object<'_>,
    claim: &Claim,
    acquired: i64,
    now: i64,
    deadline: Instant,
) -> Result<Observation> {
    let pin = bounded(py, deadline, || pin(py, store, claim))?;
    let commits =
        py.native(|| work_at(&pin.repo, &pin.tips, &claim.key, acquired, now, deadline))?;
    Ok(Observation {
        pin,
        deadline,
        commits,
    })
}

/// Re-read the complete set of lane tips and the release base inside the release fence.
pub(super) fn still_pinned(
    py: &Python,
    store: &Object<'_>,
    claim: &Claim,
    scan: &Observation,
) -> Result<bool> {
    Ok(bounded(py, scan.deadline, || pin(py, store, claim))? == scan.pin)
}

/// Refuse a shallow history, an unreadable commit or a truncated Git reply.
fn work_at(
    repo: &Path,
    tips: &BTreeMap<String, String>,
    key: &str,
    acquired: i64,
    now: i64,
    deadline: Instant,
) -> Result<BTreeSet<String>> {
    let capture = |args: &[&str]| {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("claim scan budget expired".to_owned());
        }
        let output = capture_with_stdout_limit(
            Command::new("git").current_dir(repo).args(args),
            remaining,
            1_048_576,
        )
        .map_err(|_| "cannot read lane history")?;
        if !output.status.success() {
            return Err("cannot read lane history".into());
        }
        String::from_utf8(output.stdout).map_err(|_| "lane history is not UTF-8".into())
    };
    if capture(&["rev-parse", "--is-shallow-repository"])?.trim() != "false" {
        return Err("lane history is shallow".into());
    }
    let since = format!("--since-as-filter=@{acquired}");
    let mut args = vec![
        "--no-replace-objects",
        "log",
        "-z",
        "--format=%H%x00%ct%x00%B",
        since.as_str(),
    ];
    args.extend(tips.values().map(String::as_str).collect::<BTreeSet<_>>());
    args.push("--");
    let stream = capture(&args)?;
    let mut commits = BTreeSet::new();
    if stream.is_empty() {
        return Ok(commits);
    }
    let stream = stream.strip_suffix('\0').ok_or("incomplete lane history")?;
    let fields: Vec<_> = stream.split('\0').collect();
    let (records, extra) = fields.as_chunks::<3>();
    if !extra.is_empty() {
        return Err("incomplete lane history".into());
    }
    for [sha, stamp, message] in records {
        let stamp = stamp
            .parse::<i64>()
            .map_err(|_| "invalid lane commit timestamp")?;
        if !is_commit_id(sha) {
            return Err("invalid lane commit identity".into());
        }
        if (acquired..=now).contains(&stamp)
            && trailer_values(message, "Plan-Item")
                .iter()
                .any(|value| value == key)
        {
            commits.insert((*sha).to_owned());
        }
    }
    Ok(commits)
}
