use super::{Context, Observation};
use crate::ci_watch::github::{repository, same_head_repository, Gh, Github};
use crate::land::{
    accept::{self, AcceptGate},
    git, reseat, review_retry,
    waiting::{Status, Waiting},
};
use crate::oversight::{
    finding::{Severity, Signal},
    inbox::{entries, read_json},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub(in crate::oversight) const ID: &str = "pr.ready";

#[derive(Default)]
#[cfg_attr(test, derive(Clone))]
struct Receipt {
    at: i64,
    runs: BTreeSet<String>,
    recheck: Option<reseat::Owner>,
}

/// Surface overdue accepted heads in the same inbox used by the landing owner.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let accept_dir = ctx.env.get("PG_LAND_ACCEPT_DIR").map(Path::new);
    let single = ctx.env.get("PG_LAND_SINGLE_SEAT").map(String::as_str);
    let repo = Path::new(".");
    let slug = repository(&git::out(repo, &["remote", "get-url", "origin"])?)?;
    let (mut rows, mut blind) =
        observe_in_repository(ctx.home, repo, &slug, ctx.now, accept_dir, single)?;
    let mut requests = BTreeMap::new();
    if let Some(dir) = accept_dir {
        let gate = AcceptGate::configured(dir.to_owned(), single)?;
        let state = ctx.home.join(".local/state/plangraph");
        let repository = if rows
            .iter()
            .any(|row| matches!(row.status, Status::ReviewUncounted) && row.recheck.is_none())
        {
            let origin = git::out(Path::new("."), &["remote", "get-url", "origin"])?;
            Some(repository(&origin)?)
        } else {
            None
        };
        for row in &mut rows {
            if !matches!(row.status, Status::ReviewUncounted) {
                continue;
            }
            row.recheck_state = Some(match row.recheck.as_ref() {
                Some(owner) => match reseat::queue(&state, owner, &gate.policy_key(), ctx.now) {
                    Ok(()) => "seat requeued".into(),
                    Err(error) => format!("seat queue pending: {error}"),
                },
                None => match review_retry::enqueue(
                    ctx.home,
                    repository
                        .as_deref()
                        .ok_or("review queue repository unavailable")?,
                    &gate,
                    row,
                    ctx.now,
                ) {
                    Ok(path) => {
                        requests.insert(row.head.clone(), path);
                        "seat request queued for dispatch".into()
                    }
                    Err(error) => {
                        let reason = format!("seat queue pending: {error}");
                        blind.get_or_insert(error);
                        reason
                    }
                },
            });
        }
    }
    let signals = rows
        .iter()
        .filter(|row| row.alarm())
        .map(|row| {
            let mut signal = Signal::new(&row.head, Severity::Warn, &row.line());
            signal.window_count = Some(1);
            signal.evidence = json!(row);
            if let Some(path) = requests.get(&row.head) {
                signal.evidence["review_request"] = json!(path);
            }
            signal
        })
        .collect();
    Ok(Observation {
        signals,
        complete: blind.is_none(),
        blind,
        data: json!(rows),
    })
}

/// Read current forge and repository observations for the same projection as the digest.
pub(crate) fn observe(
    home: &Path,
    repo: &Path,
    now: i64,
    accept_dir: Option<&Path>,
    single: Option<&str>,
) -> Result<(Vec<Waiting>, Option<String>), String> {
    let slug = repository(&git::out(repo, &["remote", "get-url", "origin"])?)?;
    observe_in_repository(home, repo, &slug, now, accept_dir, single)
}

/// Read the same landing projection when the forge repository is explicitly configured.
pub(super) fn observe_in_repository(
    home: &Path,
    repo: &Path,
    slug: &str,
    now: i64,
    accept_dir: Option<&Path>,
    single: Option<&str>,
) -> Result<(Vec<Waiting>, Option<String>), String> {
    let mut gh = Gh { repo: slug.into() };
    let pulls = gh.pages("pulls?state=open&per_page=100", None)?;
    let (receipts, uncounted) = accepted_receipts(
        home,
        slug,
        &pulls,
        accept_dir,
        single,
        &mut |_, _, error| Err(error),
    )?;
    let frozen = crate::land::delivery::heads(repo)?;
    project(
        repo,
        slug,
        &mut gh,
        pulls,
        Projection {
            receipts,
            uncounted: &uncounted,
            frozen: &frozen,
        },
        now,
    )
}

/// Told of a receipt that cannot be used: its file, the head it names when that is readable, and
/// why. An error stops the reading.
pub(crate) type Broken<'a> = dyn FnMut(&Path, Option<&str>, String) -> Result<(), String> + 'a;

/// Exact-head ACCEPT receipts, and those among their heads that the accept gate no longer counts.
fn accepted_receipts(
    home: &Path,
    slug: &str,
    pulls: &[Value],
    accept_dir: Option<&Path>,
    single: Option<&str>,
    broken: &mut Broken<'_>,
) -> Result<(BTreeMap<String, Receipt>, BTreeSet<String>), String> {
    let mut receipts = receipts(
        &home.join(".local/state/plangraph/runs"),
        slug,
        pulls,
        broken,
    )?;
    for pull in pulls {
        if train_pr(pull, slug) {
            let head = pull_head(pull)?;
            match crate::land::delta::accepted_at(home, head) {
                Ok(Some(at)) => add_receipt(&mut receipts, head, at, &[]),
                Ok(None) => {}
                Err(error) => {
                    let train = home.join(".local/state/plangraph/landing/delta-acceptance");
                    broken(&train.join(head), Some(head), error)?;
                }
            }
        }
    }
    let uncounted = accept_dir
        .map(|dir| {
            let gate = AcceptGate::configured(dir.to_owned(), single)?;
            accept::uncounted_heads(
                &gate,
                receipts
                    .iter()
                    .map(|(head, row)| (head.clone(), row.runs.iter().cloned().collect())),
            )
        })
        .transpose()?
        .unwrap_or_default();
    Ok((receipts, uncounted))
}

/// The heads whose review is accepted and still counts.
pub(crate) fn accepted_heads(
    home: &Path,
    slug: &str,
    pulls: &[Value],
    accept_dir: Option<&Path>,
    single: Option<&str>,
    broken: &mut Broken<'_>,
) -> Result<BTreeSet<String>, String> {
    let (receipts, uncounted) = accepted_receipts(home, slug, pulls, accept_dir, single, broken)?;
    Ok(receipts
        .into_keys()
        .filter(|head| !uncounted.contains(head))
        .collect())
}

/// Ask Git for just the conflict paths of the two observed commits, without touching the checkout.
fn conflict_paths(repo: &Path, base: &str, head: &str) -> Vec<String> {
    let Ok(result) = git::run(
        repo,
        None,
        &[
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "-z",
            base,
            head,
        ],
    ) else {
        return Vec::new();
    };
    if result.status.code() != Some(1) {
        return Vec::new();
    }
    result
        .stdout
        .split(|&byte| byte == 0)
        .skip(1)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect()
}

/// Read ancestry from local objects when possible, then use the forge for missing objects.
pub(super) fn contains(
    repo: &Path,
    gh: &mut impl Github,
    head: &str,
    tip: &str,
    visible: bool,
) -> Result<Option<bool>, String> {
    if head == tip {
        return Ok(Some(true));
    }
    if let Ok(result) = git::is_ancestor(repo, head, tip) {
        return Ok(Some(result));
    }
    // A local accepted head may never have been pushed.
    if !visible {
        return Ok(None);
    }
    let Ok(value) = gh.value(&format!("compare/{head}...{tip}")) else {
        return Ok(None);
    };
    match value["status"].as_str() {
        Some("ahead" | "identical") => Ok(Some(true)),
        Some("behind" | "diverged") => Ok(Some(false)),
        _ => Err("accepted-head listing: forge comparison returned no ancestry status".into()),
    }
}

/// Accept only a complete object ID from the forge or the journal.
fn sha(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|head| head.len() == 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// Read the forge identity needed for a PR detail lookup.
fn number(pr: &Value) -> Result<u64, String> {
    pr["number"]
        .as_u64()
        .ok_or_else(|| "pull missing number".into())
}

/// Bind observations to the exact forge head.
fn pull_head(pr: &Value) -> Result<&str, String> {
    sha(&pr["head"]["sha"]).ok_or_else(|| "pull missing head".into())
}

/// Only an open main-bound train from this repository can cover a head.
fn train_pr(pr: &Value, slug: &str) -> bool {
    pr["base"]["ref"] == "main"
        && same_head_repository(pr, slug)
        && pr["head"]["ref"]
            .as_str()
            .is_some_and(|branch| branch.starts_with("land/train-"))
}

/// Load exact native ACCEPT receipts scoped by a visible PR or the originating checkout's origin.
fn receipts(
    root: &Path,
    slug: &str,
    pulls: &[Value],
    broken: &mut Broken<'_>,
) -> Result<BTreeMap<String, Receipt>, String> {
    if !root.is_dir() {
        return Err("acceptance record directory unavailable".into());
    }
    let known: BTreeSet<_> = pulls.iter().map(pull_head).collect::<Result<_, _>>()?;
    let mut repos = BTreeMap::<PathBuf, bool>::new();
    let mut accepted = BTreeMap::new();
    for dir in entries(root, true)? {
        let path = dir.join("record.json");
        let row = match read_json::<Value>(&path) {
            Ok(Some(row)) => row,
            Ok(None) => continue,
            Err(error) => {
                broken(&path, None, error)?;
                continue;
            }
        };
        let vote = if row["run_kind"] == "native-codex" {
            let state = root.parent().ok_or("run directory has no state root")?;
            match row["run_id"]
                .as_str()
                .filter(|id| dir.file_name().is_some_and(|name| name == *id))
            {
                Some(id) => match pg_worker_core::run::chain_record::read::<
                    pg_worker_core::run::chain_record::Vote,
                >(state, id)
                {
                    Ok(vote) => vote,
                    Err(error) => {
                        broken(&path, sha(&row["final_head"]), error.to_string())?;
                        continue;
                    }
                },
                None => None,
            }
        } else {
            None
        };
        for review in row["reviews"].as_array().into_iter().flatten() {
            let receipt = &review["head_acceptance"];
            let Some(head) = sha(&receipt["head"]) else {
                continue;
            };
            if review["verdict"] != "ACCEPT" || receipt["head"] != review["head"] {
                continue;
            }
            let Some(runs) = receipt["seat_runs"]
                .as_array()
                .filter(|runs| !runs.is_empty())
            else {
                continue;
            };
            if let Some(vote) = vote.as_ref().filter(|vote| vote.step.exact_head == head) {
                if vote.state != "accepted"
                    || !vote.step.waiting.is_empty()
                    || !vote.run.repository.eq_ignore_ascii_case(slug)
                    || !runs.iter().all(|id| {
                        vote.step.seats.iter().any(|seat| {
                            id.as_str() == Some(seat.run_id.as_str()) && seat.verdict == "ACCEPT"
                        })
                    })
                {
                    continue;
                }
            }
            if !known.contains(head)
                && !row["repo"].as_str().is_some_and(|path| {
                    path.eq_ignore_ascii_case(slug)
                        || *repos.entry(path.into()).or_insert_with(|| {
                            git::out(Path::new(path), &["remote", "get-url", "origin"])
                                .and_then(|origin| repository(&origin))
                                .is_ok_and(|name| name.eq_ignore_ascii_case(slug))
                        })
                })
            {
                continue;
            }
            let Some(at) = receipt["accepted_at"].as_f64() else {
                let error = "acceptance receipt missing timestamp".into();
                broken(&path, Some(head), error)?;
                continue;
            };
            add_receipt(&mut accepted, head, at as i64, runs);
            if let Some(owner) = reseat::Owner::from_record(&row, head) {
                accepted.get_mut(head).expect("receipt inserted").recheck = Some(owner);
            }
        }
    }
    Ok(accepted)
}

/// Keep the first acceptance time while collecting every seat receipt for the same exact head.
fn add_receipt(result: &mut BTreeMap<String, Receipt>, head: &str, at: i64, runs: &[Value]) {
    let row = result.entry(head.to_owned()).or_insert_with(|| Receipt {
        at,
        ..Receipt::default()
    });
    row.at = row.at.min(at);
    row.runs
        .extend(runs.iter().filter_map(Value::as_str).map(str::to_owned));
}

#[path = "ready_gate.rs"]
mod gate;
#[cfg(test)]
use gate::pull_status;
#[path = "ready_projection.rs"]
mod projection;
pub(crate) use gate::{gates, release_gate, required_checks, Gate, Required};
use projection::{project, Projection};

#[cfg(test)]
#[path = "ready_tests.rs"]
mod tests;
