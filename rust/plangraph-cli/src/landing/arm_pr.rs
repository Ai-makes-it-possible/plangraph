//! `plangraph landing arm-pr`: compute a pull request's GO binding from stored evidence and, with
//! `--apply`, put exactly the read head into the merge queue.
use super::go_binding::{
    contribution, evaluate, missing, Contribution, Missing, CHECKS, INTEGRATION, KEYS, WRITER,
};
use crate::{
    ci_watch::github::{repository, same_head_repository, Gh, Github},
    land::{earlier_reds_passed, git},
};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

const PULL: &str = "go_pull_request_unverified";
const GRANT: &str = "go_gate_path_grant_missing";
const EARLIER_REDS: &str = "go_earlier_reds_unsettled";
const USAGE: &str = "usage: plangraph landing arm-pr REPO PR --head HEAD [--apply] \
    [--reviews DIR] [--grant D-NNNN --decisions FILE]";

/// Files that decide what counts as a proof, beside the commit gate's own list.
const PROOF_PATHS: [&str; 10] = [
    "rust/plangraph-cli/src/landing.rs",
    "rust/plangraph-cli/src/landing/",
    "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/go_binding",
    "rust/plangraph-cli/src/land/accept",
    "rust/plangraph-cli/src/land/prior_ci",
    "rust/plangraph-cli/src/oversight/checks/ready_gate",
    "rust/pg-spawnd/src/checked_run_result",
    "rust/worker-core/src/review_part_acceptance",
    "rust/worker-core/src/writer_families",
    "src/plangraph/planner/route_policy.json",
];

struct Args {
    checkout: PathBuf,
    pr: u64,
    head: String,
    apply: bool,
    reviews: Option<PathBuf>,
    grant: Option<String>,
    decisions: Option<PathBuf>,
}

/// The answer of one preview or apply.
#[derive(Default, Serialize)]
struct Report {
    repository: String,
    pr: u64,
    head: String,
    keys: Vec<String>,
    reviews: Vec<String>,
    gate_paths: Vec<String>,
    missing: Vec<Missing>,
    pass: bool,
    armed: bool,
}

/// Parse, evaluate, print the report and, when asked and passing, arm. Exit 1 means not armable.
pub(super) fn run(args: &[String]) -> i32 {
    let outcome = parse(args).and_then(|args| {
        let origin = git::out(&args.checkout, &["remote", "get-url", "origin"])?;
        let mut gh = Gh {
            repo: repository(&origin)?,
        };
        let (mut report, node) = preview(&args, &mut gh);
        let failure = match node {
            Some(node) if args.apply && report.pass => arm(&mut gh, &report, &node).err(),
            _ => None,
        };
        report.armed = args.apply && report.pass && failure.is_none();
        println!(
            "{}",
            serde_json::to_string(&report).map_err(|error| error.to_string())?
        );
        match failure {
            Some(error) => Err(error),
            None => Ok(i32::from(!report.pass)),
        }
    });
    outcome.unwrap_or_else(|error| {
        eprintln!("landing: {error}");
        2
    })
}

/// Read the command line.
fn parse(args: &[String]) -> Result<Args, String> {
    let [checkout, pr, rest @ ..] = args else {
        return Err(USAGE.into());
    };
    let mut parsed = Args {
        checkout: checkout.into(),
        pr: pr.parse().map_err(|_| USAGE)?,
        head: String::new(),
        apply: false,
        reviews: None,
        grant: None,
        decisions: None,
    };
    let mut rest = rest.iter();
    while let Some(flag) = rest.next() {
        if flag == "--apply" {
            parsed.apply = true;
            continue;
        }
        let value = rest.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--head" => parsed.head = value.to_ascii_lowercase(),
            "--reviews" => parsed.reviews = Some(value.into()),
            "--grant" if crate::router_batch::decision_id(value) => {
                parsed.grant = Some(value.clone())
            }
            "--decisions" => parsed.decisions = Some(value.into()),
            _ => return Err(USAGE.into()),
        }
    }
    full_sha(&parsed.head)
        .then_some(parsed)
        .ok_or_else(|| format!("--head needs the full 40-character commit\n{USAGE}"))
}

/// A full commit name.
fn full_sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Collect every input without changing anything; also returns the pull request's node id.
fn preview(args: &Args, gh: &mut Gh) -> (Report, Option<String>) {
    let mut report = Report {
        repository: gh.repo.clone(),
        pr: args.pr,
        head: args.head.clone(),
        ..Report::default()
    };
    let pull = match pull(args, gh) {
        Ok(pull) => pull,
        Err(reason) => {
            report.missing.push(missing(PULL, reason));
            return (report, None);
        }
    };
    let base = pull["base"]["sha"].as_str().unwrap_or("");
    match crate::oversight::release_gate(gh, &args.head) {
        Ok(true) => {}
        Ok(false) => report.missing.push(missing(
            CHECKS,
            "not every required check is green on this head",
        )),
        Err(reason) => report.missing.push(missing(CHECKS, reason)),
    }
    let branch = pull["head"]["ref"]
        .as_str()
        .filter(|_| same_head_repository(&pull, &gh.repo))
        .ok_or_else(|| "the head branch is not in this repository".to_owned());
    if let Err(reason) =
        branch.and_then(|branch| earlier_reds_passed(&args.checkout, branch, &args.head))
    {
        report.missing.push(missing(EARLIER_REDS, reason));
    }
    match contribution(&args.checkout, base, &args.head) {
        Ok(contribution) => bind(args, &contribution, &mut report),
        Err(reason) => {
            for input in [WRITER, KEYS, INTEGRATION] {
                report.missing.push(missing(input, reason.clone()));
            }
        }
    }
    report.pass = report.missing.is_empty();
    (report, pull["node_id"].as_str().map(str::to_owned))
}

/// The live pull request, which must be open, ready, against main and at exactly the read head.
fn pull(args: &Args, gh: &mut Gh) -> Result<Value, String> {
    let pull = gh
        .value(&format!("pulls/{}", args.pr))
        .map_err(|error| format!("the pull request cannot be read: {error}"))?;
    let wrong = if pull["number"] != args.pr {
        "the forge answered for another pull request"
    } else if pull["state"] != "open" {
        "the pull request is not open"
    } else if pull["draft"] != false {
        "the pull request is a draft"
    } else if pull["base"]["ref"] != "main" {
        "the pull request does not target main"
    } else if pull["head"]["sha"].as_str() != Some(args.head.as_str()) {
        "the pull request head is not the named head"
    } else if !pull["base"]["sha"].as_str().is_some_and(full_sha) {
        "the base commit is unreadable"
    } else if pull["node_id"].as_str().is_none() {
        "the pull request has no node id"
    } else {
        return Ok(pull);
    };
    Err(wrong.into())
}

/// Add keys, stored reviews and the gate path grant to the report.
fn bind(args: &Args, contribution: &Contribution, report: &mut Report) {
    let state = crate::review::resolve_state_dir(None);
    let stored = super::stored_verdicts::read(state.as_deref(), args.reviews.as_deref());
    report.keys = contribution.keys.iter().cloned().collect();
    let (reviews, absent) = evaluate(&args.checkout, &args.head, contribution, &stored);
    report.reviews = reviews;
    report.missing.extend(absent);
    match gate_paths(&args.checkout, contribution) {
        Ok(paths) => report.gate_paths = paths,
        Err(reason) => report.missing.push(missing(GRANT, reason)),
    }
    if !report.gate_paths.is_empty() {
        if let Err(reason) = granted(args, &report.keys) {
            report.missing.push(missing(GRANT, reason));
        }
    }
}

/// The changed gate paths, judged by the list of the merge base so a change cannot shrink it.
fn gate_paths(repo: &Path, contribution: &Contribution) -> Result<Vec<String>, String> {
    let source = git::out(
        repo,
        &[
            "show",
            &format!("{}:tools/ci_commit_gate.py", contribution.merge_base),
        ],
    )
    .map_err(|_| "the commit gate's path list cannot be read at the merge base")?;
    let listed = pg_worker_core::gate_path_tables::gate_paths(&source)?;
    Ok(contribution
        .paths
        .iter()
        .filter(|path| {
            path.starts_with(".github/")
                || path.starts_with("deploy/systemd/")
                || *path == "deploy/manifest.toml"
                || path.ends_with(".service")
                || path.ends_with(".timer")
                || *path == "tools/new_code_allowlist.txt"
                || PROOF_PATHS.iter().any(|proof| path.starts_with(proof))
                || listed.is_match(path)
        })
        .cloned()
        .collect())
}

/// The named decision row exists and names this pull request, its head or one of its keys.
fn granted(args: &Args, keys: &[String]) -> Result<(), String> {
    let (Some(grant), Some(file)) = (&args.grant, &args.decisions) else {
        return Err("gate paths need --grant D-NNNN and --decisions FILE".into());
    };
    let book = std::fs::read_to_string(file)
        .map_err(|error| format!("the decision file cannot be read: {error}"))?;
    let mut names = vec![format!("#{}", args.pr), args.head.clone()];
    names.extend_from_slice(keys);
    book.lines()
        .filter_map(|line| line.trim().strip_prefix('|')?.split_once('|'))
        .any(|(id, rest)| id.trim() == grant && names.iter().any(|name| mentions(rest, name)))
        .then_some(())
        .ok_or_else(|| format!("no row {grant} names this pull request, its head or its keys"))
}

/// `name` stands in `text` as a whole word.
fn mentions(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(at, _)| {
        !text[at + name.len()..]
            .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

/// Whether the pull request is already queued at this head; another queued head is refused.
fn queued(gh: &mut Gh, report: &Report) -> Result<bool, String> {
    let (owner, name) = gh.repo.split_once('/').ok_or("invalid repository")?;
    let query = format!(
        "query{{repository(owner:\"{owner}\",name:\"{name}\")\
         {{pullRequest(number:{}){{isInMergeQueue headRefOid}}}}}}",
        report.pr
    );
    let reply = gh.graphql(&query, &[])?;
    let pull = &reply["data"]["repository"]["pullRequest"];
    let queued = pull["isInMergeQueue"]
        .as_bool()
        .ok_or("the merge queue state cannot be read")?;
    if queued && pull["headRefOid"].as_str() != Some(report.head.as_str()) {
        return Err("the merge queue holds another head of this pull request".into());
    }
    Ok(queued)
}

/// Send one head-fenced queue request; a lost answer is read back and never sent again.
fn arm(gh: &mut Gh, report: &Report, node: &str) -> Result<(), String> {
    if queued(gh, report)? {
        return Ok(());
    }
    let sent = gh.graphql(
        "mutation($id:ID!,$head:GitObjectID!){enqueuePullRequest(input:\
         {pullRequestId:$id,expectedHeadOid:$head}){mergeQueueEntry{id}}}",
        &[("id", node), ("head", &report.head)],
    );
    let accepted = sent.is_ok_and(|reply| {
        reply["data"]["enqueuePullRequest"]["mergeQueueEntry"]["id"].is_string()
    });
    if accepted || queued(gh, report)? {
        return Ok(());
    }
    Err("the forge did not put this head into the merge queue".into())
}
