//! Verify exact Plan-Item trailers against a bounded, pinned set of lane tips.
use super::{hold::Hold, Claim, Object, Python, Result};
use crate::keeper_policy::is_commit_id;
use pg_worker_core::done_proofs::trailer_values;
use pg_worker_core::host_command::capture_with_stdout_limit;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

pub(super) struct Observation<'py> {
    pins: Pins,
    pub(super) commits: BTreeSet<String>,
    pub(super) hold: Option<Result<Hold<'py>>>,
}

impl Observation<'_> {
    /// The same release floors used by the ordinary Keeper release verb.
    pub(super) fn bases(&self) -> &BTreeMap<String, String> {
        &self.pins.bases
    }

    /// Check only the local refs again at the release boundary, with a short lock budget.
    pub(super) fn still_pinned(
        &self,
        py: &Python,
        git: &Object<'_>,
        item: &Object<'_>,
        claim: &Claim,
    ) -> bool {
        bounded(py, Instant::now() + Duration::from_millis(250), || {
            pin(py, git, item, claim)
        })
        .is_ok_and(|current| current == self.pins)
    }
}

#[derive(PartialEq, Eq)]
struct Pins {
    repos: Vec<RepoPin>,
    bases: BTreeMap<String, String>,
}

#[derive(PartialEq, Eq)]
struct RepoPin {
    path: PathBuf,
    refs: BTreeMap<String, String>,
    base: String,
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

/// Resolve the ordinary release floors and pin every configured claim repository.
fn pin(py: &Python, git: &Object<'_>, item: &Object<'_>, claim: &Claim) -> Result<Pins> {
    let floor = py.module("plangraph.keeper.evidence_floor")?;
    let bases: BTreeMap<String, String> =
        floor.method("record_bases", &[item, git])?.decode_json()?;
    if !bases.contains_key(&claim.project) || !bases.values().all(|sha| is_commit_id(sha)) {
        return Err("claim release base is unreadable".into());
    }
    let sources = py.module("plangraph.keeper.context_sources")?;
    let fresh = py.module("builtins")?.attr("True")?;
    let mut repos = Vec::new();
    for (project, base) in &bases {
        let repo: Option<String> = git
            .method("repo_path", &[&py.text(project)?])?
            .decode_json()?;
        let repo = repo.ok_or("a claim repository is no longer registered")?;
        let found = sources.method("_refs", &[git, &py.text(&repo)?, &fresh])?;
        if !found.truth()? {
            return Err("lane refs could not be verified".into());
        }
        let names: Vec<String> = found.tuple_at(0)?.decode_json()?;
        let tips: BTreeMap<String, String> = found.tuple_at(2)?.decode_json()?;
        if tips.is_empty()
            || tips.len() != names.len()
            || !tips.values().all(|sha| is_commit_id(sha))
        {
            return Err("lane ref observation is incomplete".into());
        }
        repos.push(RepoPin {
            path: repo.into(),
            refs: tips,
            base: base.clone(),
        });
    }
    Ok(Pins { repos, bases })
}

/// Scan immutable tips, check the decision if needed, then verify that the lane tips stayed pinned.
pub(super) fn observe<'py>(
    py: &'py Python,
    git: &Object<'_>,
    item: &Object<'_>,
    claim: &Claim,
    acquired: i64,
    deadline: Instant,
    read_hold: impl FnOnce() -> Option<Result<Hold<'py>>>,
) -> Result<Observation<'py>> {
    bounded(py, deadline, || {
        let pinned = pin(py, git, item, claim)?;
        let commits = py.native(|| {
            let mut commits = BTreeSet::new();
            for repo in &pinned.repos {
                let tips = repo
                    .refs
                    .values()
                    .map(String::as_str)
                    .chain(std::iter::once(repo.base.as_str()))
                    .collect();
                commits.extend(work_at(&repo.path, &tips, &claim.key, acquired, deadline)?);
            }
            Ok::<_, String>(commits)
        })?;
        let hold = read_hold();
        if pin(py, git, item, claim)? != pinned {
            return Err("claim lane refs changed during observation".into());
        }
        Ok(Observation {
            pins: pinned,
            commits,
            hold,
        })
    })
}

/// Refuse a shallow history, an unreadable commit or a truncated Git reply.
fn work_at(
    repo: &Path,
    tips: &BTreeSet<&str>,
    key: &str,
    acquired: i64,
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
    let grep = format!("--grep={key}");
    let mut args = vec![
        "--no-replace-objects",
        "log",
        "-z",
        "--format=%H%x00%ct%x00%B",
        since.as_str(),
        "--fixed-strings",
        grep.as_str(),
    ];
    args.extend(tips.iter().copied());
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
        if stamp >= acquired
            && trailer_values(message, "Plan-Item")
                .iter()
                .any(|value| value == key)
        {
            commits.insert((*sha).to_owned());
        }
    }
    Ok(commits)
}
