//! The tick's second step (D-7745): stop the test runs whose result is thrown away, those of a
//! merge group that left the queue, of an older head of a pull request and of a closed one. The
//! shadow reports what it would stop in its tick report.
use super::{pace::WORKFLOW, state, Ctx};
use crate::ci_watch::{
    github::Github,
    queue_runs::{self, Job, Orphan, Reading, Stop},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    time::Duration,
};

const OLDER: &str = "a newer head of its pull request replaced it";
const CLOSED: &str = "its pull request is closed";

/// A branch name as it stands in a URL.
fn encoded(branch: &str) -> String {
    branch
        .bytes()
        .map(|byte| match byte {
            b'-' | b'.' | b'_' | b'~' | b'/' => char::from(byte).to_string(),
            _ if byte.is_ascii_alphanumeric() => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// The pull request of a run that is of no use, why, and, when only runs made until a time are
/// covered, that time.
type Verdict = (u64, &'static str, Option<i64>);

/// The verdict on the runs of commit `sha` on a branch of this repository. `None` for the newest
/// head of an open pull request and when no pull request is known.
fn thrown_away(
    gh: &mut dyn Github,
    slug: &str,
    branch: &str,
    sha: &str,
) -> Result<Option<Verdict>, String> {
    let invalid = || "invalid pull request answer".to_owned();
    let owner = slug.split_once('/').ok_or("invalid repository")?.0;
    let endpoint = format!(
        "pulls?head={owner}:{}&state=all&per_page=100",
        encoded(branch)
    );
    let (mut open, mut closed, mut ended) = (None, None, None);
    // GitHub ignores a filter it cannot read, so each row is matched again.
    for pull in gh.pages(&endpoint, None)?.iter().filter(|pull| {
        let repo = pull["head"]["repo"]["full_name"].as_str();
        pull["head"]["ref"] == branch && repo.is_some_and(|name| name.eq_ignore_ascii_case(slug))
    }) {
        let number = pull["number"].as_u64().ok_or_else(invalid)?;
        let head = pull["head"]["sha"].as_str().ok_or_else(invalid)?;
        match pull["state"].as_str() {
            Some("open") if head == sha => return Ok(None),
            Some("open") => open = Some(number),
            Some("closed") => {
                closed = closed.max(Some(number));
                if head == sha {
                    let at = pull["closed_at"]
                        .as_str()
                        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                        .ok_or_else(invalid)?;
                    ended = ended.max(Some((at.timestamp(), number)));
                }
            }
            _ => return Err(invalid()),
        }
    }
    if open.is_none() && closed.is_none() {
        return Ok(None);
    }
    // The pull request listing can lag behind a push; the branch itself does not.
    let endpoint = format!("git/matching-refs/heads/{}", encoded(branch));
    let name = format!("refs/heads/{branch}");
    let rows = gh.pages(&endpoint, None)?;
    let tip = match rows.iter().find(|row| row["ref"] == name.as_str()) {
        Some(row) => Some(row["object"]["sha"].as_str().ok_or_else(invalid)?),
        None => None,
    };
    Ok(match open {
        Some(pr) => tip.filter(|tip| *tip != sha).map(|_| (pr, OLDER, None)),
        // The branch still ends on this commit: a run made after the close may be that of a new
        // pull request that is not listed yet.
        None if tip == Some(sha) => ended.map(|(at, pr)| (pr, CLOSED, Some(at))),
        None => closed.map(|pr| (pr, CLOSED, None)),
    })
}

/// The merge runs of dropped groups and the pull request test runs of replaced or closed heads.
fn reading(gh: &mut dyn Github, slug: &str) -> Result<Reading, String> {
    let mut reading = queue_runs::merge_reading(gh, slug)?;
    let mut verdicts = BTreeMap::new();
    for status in ["queued", "in_progress"] {
        let endpoint = format!("actions/runs?event=pull_request&status={status}&per_page=100");
        for run in gh.pages(&endpoint, Some("workflow_runs"))? {
            let (Some(id), Some(branch), Some(sha)) = (
                run["id"].as_u64(),
                run["head_branch"].as_str(),
                run["head_sha"].as_str(),
            ) else {
                continue;
            };
            reading.listed.insert(id);
            let repo = run["head_repository"]["full_name"].as_str();
            let ours = repo.is_some_and(|name| name.eq_ignore_ascii_case(slug));
            // Only the test workflow, and never a run on main.
            if run["event"] != "pull_request"
                || run["path"] != WORKFLOW
                || branch == "main"
                || !ours
            {
                continue;
            }
            let key = (branch.to_owned(), sha.to_owned());
            if !verdicts.contains_key(&key) {
                verdicts.insert(key.clone(), thrown_away(gh, slug, branch, sha)?);
            }
            let Some((pr, why, until)) = verdicts[&key] else {
                continue;
            };
            let created = queue_runs::created(&run);
            if until.is_some_and(|until| created.is_none_or(|at| at > until)) {
                continue;
            }
            let orphan = Orphan {
                pr,
                head: sha.to_owned(),
                created,
                why,
            };
            reading.orphans.insert(id, orphan);
        }
    }
    Ok(reading)
}

/// Stop, or in the shadow name, every run nobody needs. The rows are also returned when a later
/// read fails. Damaged log lines do not erase previously recorded preview IDs.
pub(super) fn step(
    ctx: &Ctx<'_>,
    gh: &mut dyn Github,
    wait: &dyn Fn(Duration),
) -> (Vec<Value>, Result<(), String>) {
    let dir = state::dir(ctx.home);
    let log = dir.join("stops.jsonl");
    let act = ctx.act && ctx.stops_act;
    let mode = if ctx.act { "act" } else { "shadow" };
    let logged = fs::read(&log).unwrap_or_default();
    let named: BTreeSet<u64> = state::json_lines(&logged)
        .flatten()
        .filter(|row| row["outcome"] == "would-stop" && row["mode"] == mode)
        .filter_map(|row| row["run"].as_u64())
        .collect();
    let (mut rows, mut unwritten) = (Vec::new(), None);
    let mut tell = |id: u64, run: &Orphan, stop: Stop| {
        let mut row = json!({"at": ctx.now, "mode": mode, "run": id, "pr": run.pr, "head": run.head,
            "reason": run.why});
        row["outcome"] = json!(match &stop {
            Stop::Would => "would-stop",
            Stop::Stopped => "stopped",
            Stop::Failed(_) => "failed",
        });
        if let Stop::Failed(error) = stop {
            row["error"] = json!(crate::pull_requests::public(&error, ctx.home));
        }
        if row["outcome"] == "would-stop" && named.contains(&id) {
            if !ctx.act {
                return;
            }
        } else if let Err(error) = state::append(&log, &format!("{row}\n")) {
            unwritten = Some(format!("stops.jsonl: {}", error.kind()));
        }
        rows.push(row);
    };
    let job = Job {
        repo: ctx.slug,
        dir: &dir,
        dry: !act,
        now: ctx.now,
        each: true,
    };
    // The shadow cancels nothing, so it does not wait for the second reading.
    let pause = |time| {
        if act {
            wait(time);
        }
    };
    let find = |gh: &mut dyn Github| reading(gh, ctx.slug);
    let read = queue_runs::cancel_twice(gh, &job, pause, find, &mut tell);
    (rows, read.and(unwritten.map_or(Ok(()), Err)))
}
