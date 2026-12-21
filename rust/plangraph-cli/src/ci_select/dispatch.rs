//! Verify that a completed dispatch covers the exact PR merge tree.
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use pg_worker_core::{git::git, host_command};
use serde_json::Value;

use super::args::Args;

const WORKFLOW: &str = ".github/workflows/tests.yml";
const MATRIX: &str = "deploy/ci-watch/matrix.toml";
const SELECTOR: &str = "rust/plangraph-cli/src/ci_select";

pub(super) struct Coordinates<'a> {
    pub repo: &'a str,
    pub repo_id: u64,
    pub actor_id: u64,
    pub run_id: u64,
    pub base: &'a str,
    pub head: &'a str,
    pub merge: &'a str,
    pub workflow_sha: &'a str,
}

/// Verify an unambiguous complete API listing.
fn rows<'a>(document: &'a Value, key: &str) -> Result<&'a [Value], String> {
    document[key]
        .as_array()
        .filter(|rows| {
            document["total_count"].as_u64() == Some(rows.len() as u64)
                && rows.iter().all(Value::is_object)
        })
        .map(Vec::as_slice)
        .ok_or_else(|| format!("incomplete {key} listing"))
}

/// Read one positive GitHub identifier.
fn id(value: &Value) -> Option<u64> {
    value.as_u64().filter(|id| *id > 0)
}

/// Validate a full hexadecimal Git object name.
fn sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// Compare a main dispatch to the first parent of its immutable event head.
pub(super) fn comparison_base(root: &Path, args: &Args<'_>) -> Result<String, String> {
    let base = args.get("base");
    if !base.is_empty()
        || args.get("event") != "workflow_dispatch"
        || args.get("head-ref") != "main"
    {
        return Ok(base.into());
    }
    let head = args.get("head");
    if !sha(head) {
        return Err("main dispatch needs an event head SHA to resolve its first parent".into());
    }
    git(
        root,
        &[
            "--no-replace-objects",
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{head}^1^{{commit}}"),
        ],
    )
    .map_err(|error| format!("main dispatch could not resolve the first parent of {head}: {error}"))
}

/// Read command output with the same limit for every Git or API call.
fn output(cmd: &mut Command) -> Result<String, String> {
    let text = host_command::output(cmd, Duration::from_secs(15))
        .map_err(|_| "could not read the PR Git objects or GitHub run")?;
    String::from_utf8(text).map_err(|_| "malformed run, job, or policy data".into())
}

/// Tie the requested merge and workflow to the base policy before trusting GitHub's proof.
fn scope(root: &Path, c: &Coordinates<'_>) -> Result<(toml::Value, String), String> {
    let git = |args: &[&str]| output(Command::new("git").current_dir(root).args(args));
    if git(&["rev-parse", "HEAD"])?.trim() != c.merge
        || git(&["rev-list", "--parents", "-n", "1", c.merge])?
            .split_whitespace()
            .ne([c.merge, c.base, c.head])
    {
        return Err("checkout is not the PR merge of the given base and head".into());
    }
    let trees = git(&[
        "rev-parse",
        &format!("{}^{{tree}}", c.merge),
        &format!("{}^{{tree}}", c.head),
    ])?;
    let trees = trees.split_whitespace().collect::<Vec<_>>();
    if trees.len() != 2 || trees[0] != trees[1] {
        return Err("PR merge tree differs from the dispatched head tree".into());
    }
    let refs: BTreeSet<_> = [c.base, c.head, c.merge, c.workflow_sha]
        .into_iter()
        .collect();
    let paths: Vec<_> = refs
        .iter()
        .map(|reference| format!("{reference}:{WORKFLOW}"))
        .collect();
    let mut args = vec!["rev-parse"];
    args.extend(paths.iter().map(String::as_str));
    let blobs = git(&args)?;
    let blobs: Vec<_> = blobs.split_whitespace().collect();
    if blobs.len() != refs.len() || !sha(blobs[0]) || blobs.iter().any(|blob| *blob != blobs[0]) {
        return Err("base, dispatched head and PR workflow blobs differ".into());
    }
    if git(&["merge-base", "--is-ancestor", c.base, c.head]).is_err()
        || git(&[
            "diff",
            "--quiet",
            "--no-ext-diff",
            c.base,
            c.head,
            "--",
            ".github/actions",
            SELECTOR,
            "rust/plangraph-cli/Cargo.toml",
            "rust/Cargo.lock",
            MATRIX,
        ])
        .is_err()
    {
        return Err("PR head is outside the base's ancestry or CI policy scope".into());
    }
    let matrix = git(&["show", &format!("{}:{MATRIX}", c.base)])?
        .parse()
        .map_err(|_| "malformed run, job, or policy data")?;
    Ok((matrix, blobs[0].into()))
}

/// Read the latest dispatch, even if it has failed or is still in progress.
fn latest(
    api: &impl Fn(&str) -> Result<Value, String>,
    workflow: u64,
    head: &str,
) -> Result<Value, String> {
    let result = api(&format!(
        "actions/workflows/{workflow}/runs?head_sha={head}&event=workflow_dispatch&per_page=100"
    ))?;
    let runs = rows(&result, "workflow_runs")?;
    if runs.is_empty() {
        return Err("no dispatch for the PR head".into());
    }
    let mut seen = BTreeSet::new();
    for run in runs {
        if !id(&run["run_number"]).is_some_and(|n| seen.insert(n)) {
            return Err("cannot identify the latest dispatch".into());
        }
    }
    Ok(runs
        .iter()
        .max_by_key(|run| id(&run["run_number"]))
        .unwrap()
        .clone())
}

/// Select the immutable fields that bind observations to a single attempt.
fn receipt(run: &Value) -> Vec<Value> {
    let keys = [
        "id",
        "run_number",
        "run_attempt",
        "check_suite_id",
        "workflow_id",
        "event",
        "head_sha",
        "status",
        "conclusion",
    ];
    let identities = ["repository", "head_repository", "actor", "triggering_actor"];
    keys.iter()
        .map(|key| run[*key].clone())
        .chain(std::iter::once(Value::from(workflow_path(run))))
        .chain(identities.iter().map(|key| run[*key]["id"].clone()))
        .collect()
}

/// Strip the workflow ref suffix attached by GitHub.
fn workflow_path(run: &Value) -> &str {
    run["path"]
        .as_str()
        .unwrap_or_default()
        .split('@')
        .next()
        .unwrap_or_default()
}

/// Require every completed job of one runner tier to be present and successful.
fn verify_jobs(
    api: &impl Fn(&str) -> Result<Value, String>,
    run: u64,
    attempt: u64,
    head: &str,
    matrix: &toml::Value,
) -> Result<(), String> {
    let result = api(&format!(
        "actions/runs/{run}/attempts/{attempt}/jobs?per_page=100"
    ))?;
    let jobs = rows(&result, "jobs")?;
    let mut ids = BTreeSet::new();
    let optional = matrix.get("optional").and_then(toml::Value::as_table);
    let is_optional = |name: &str| optional.is_some_and(|jobs| jobs.contains_key(name));
    let names: BTreeSet<_> = jobs.iter().filter_map(|job| job["name"].as_str()).collect();
    let required: BTreeSet<_> = names
        .iter()
        .copied()
        .filter(|name| !is_optional(name))
        .collect();
    if jobs
        .iter()
        .any(|job| !id(&job["id"]).is_some_and(|id| ids.insert(id)))
        || names.len() != jobs.len()
        || !["hosted", "self"].into_iter().any(|tier| {
            matrix
                .get(tier)
                .and_then(toml::Value::as_table)
                .is_some_and(|tier| required == tier.keys().map(String::as_str).collect())
        })
    {
        return Err("dispatch attempt lacks the complete full-suite job matrix".into());
    }
    if jobs.iter().any(|job| {
        job["run_id"] != run
            || job.get("run_attempt").is_some_and(|n| *n != attempt)
            || job["head_sha"] != head
            || job["status"] != "completed"
            || (job["conclusion"] != "success" && !job["name"].as_str().is_some_and(is_optional))
    }) {
        return Err(
            "dispatch jobs do not all belong to the same successful completed attempt".into(),
        );
    }
    Ok(())
}

/// Verify dispatch identity, exact attempt jobs, and absence of superseding attempts.
fn verify(
    c: &Coordinates<'_>,
    matrix: &toml::Value,
    blob: &str,
    api: impl Fn(&str) -> Result<Value, String>,
) -> Result<String, String> {
    let workflow = api("actions/workflows/tests.yml")?;
    let workflow_id = id(&workflow["id"])
        .filter(|_| workflow["path"] == WORKFLOW && workflow["state"] == "active")
        .ok_or("tests workflow identity is missing or inactive")?;
    let run = latest(&api, workflow_id, c.head)?;
    let valid = || {
        let run_id = id(&run["id"]).filter(|id| *id != c.run_id)?;
        let attempt = id(&run["run_attempt"])?;
        id(&run["check_suite_id"])?;
        (run["workflow_id"] == workflow_id
            && workflow_path(&run) == WORKFLOW
            && run["event"] == "workflow_dispatch"
            && run["head_sha"] == c.head
            && ["repository", "head_repository"]
                .iter()
                .all(|key| run[*key]["id"] == c.repo_id)
            && ["actor", "triggering_actor"]
                .iter()
                .all(|key| run[*key]["id"] == c.actor_id)
            && run["status"] == "completed"
            && run["conclusion"] == "success")
            .then_some((run_id, attempt))
    };
    let (run_id, attempt) = valid()
        .ok_or("latest dispatch is outside the trusted scope or did not finish successfully")?;
    let file = api(&format!("contents/{WORKFLOW}?ref={}", c.head))?;
    if file["type"] != "file" || file["path"] != WORKFLOW || file["sha"] != blob {
        return Err("GitHub's dispatched workflow blob does not match the PR workflow".into());
    }
    let seen = receipt(&run);
    if receipt(&api(&format!("actions/runs/{run_id}/attempts/{attempt}"))?) != seen {
        return Err("the exact dispatch attempt does not match the current run receipt".into());
    }
    verify_jobs(&api, run_id, attempt, c.head, matrix)?;
    if receipt(&latest(&api, workflow_id, c.head)?) != seen {
        return Err("latest dispatch changed while verifying its jobs".into());
    }
    Ok(format!("{run_id} attempt {attempt} workflow {blob}"))
}

/// Read and verify GitHub's current proof for a completed dispatch.
pub(super) fn reusable(root: &Path, c: &Coordinates<'_>) -> Result<String, String> {
    let valid_word = |value: &str| {
        !value.is_empty()
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    };
    if !c
        .repo
        .split_once('/')
        .is_some_and(|(owner, repo)| valid_word(owner) && valid_word(repo))
        || ![c.base, c.head, c.merge, c.workflow_sha]
            .into_iter()
            .all(sha)
        || [c.repo_id, c.actor_id, c.run_id].contains(&0)
    {
        return Err(
            "missing or invalid repository, dispatch producer, run, or PR coordinates".into(),
        );
    }
    if std::env::var("GH_TOKEN").map_or(true, |token| token.trim().is_empty()) {
        return Err("GitHub Actions token is missing".into());
    }
    let (matrix, blob) = scope(root, c)?;
    verify(c, &matrix, &blob, |endpoint| {
        let data = output(Command::new("gh").args([
            "api",
            "--hostname",
            "github.com",
            &format!("repos/{}/{endpoint}", c.repo),
        ]))?;
        serde_json::from_str(&data).map_err(|_| "malformed run, job, or policy data".into())
    })
}

#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod tests;
