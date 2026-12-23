//! `plangraph land-train queue-admit`: queue one reviewed pull request only while the deployment
//! guard passes for the revision of main it would replace. It previews unless `--apply` is given.
use super::{deploy_guard, git, timeline};
use crate::ci_watch::github;
use pg_worker_core::{host_command, redact};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const USAGE: &str = "usage: plangraph land-train queue-admit --repo DIR --pr N --head SHA --base SHA [--hosts FILE] [--deploy-ledgers DIR] [--apply]";
const PULL: &str = "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){pullRequest(number:$number){id state isDraft headRefOid baseRefName baseRef{target{oid}} mergeQueueEntry{id position}}}}";
const ENQUEUE: &str = "mutation($id:ID!,$head:GitObjectID!){enqueuePullRequest(input:{pullRequestId:$id,expectedHeadOid:$head}){mergeQueueEntry{id position pullRequest{number headRefOid}}}}";

struct Candidate {
    owner: String,
    name: String,
    pr: u64,
    head: String,
    base: String,
}

enum Pull {
    /// Not yet in the queue, with its node id.
    Ready(String),
    Queued(u64),
}

/// One GraphQL call of the GitHub CLI, which holds the credentials.
fn graphql(args: &[String]) -> Result<Value, String> {
    let mut command = Command::new("gh");
    command.args(["api", "graphql"]).args(args);
    let output = host_command::capture(&mut command, Duration::from_secs(60))
        .map_err(|error| format!("gh api graphql: {error}"))?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        let cause = text.lines().last().unwrap_or("no output").trim();
        return Err(format!("gh api graphql: {}", redact::redact(cause)));
    }
    let answer: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "gh api graphql: invalid JSON".to_owned())?;
    if !answer["errors"].is_null() {
        return Err("gh api graphql: GitHub answered with errors".into());
    }
    Ok(answer)
}

fn variable(flag: &str, name: &str, value: &str) -> [String; 2] {
    [flag.into(), format!("{name}={value}")]
}

impl Candidate {
    /// Read the pull request and refuse unless it is still the reviewed one on the named base.
    fn read(&self) -> Result<Pull, String> {
        let answer = graphql(
            &[
                variable("-f", "query", PULL),
                variable("-f", "owner", &self.owner),
                variable("-f", "name", &self.name),
                variable("-F", "number", &self.pr.to_string()),
            ]
            .concat(),
        )?;
        let pull = &answer["data"]["repository"]["pullRequest"];
        let text = |value: &Value| value.as_str().unwrap_or("unknown").to_owned();
        let pr = self.pr;
        if pull["state"] != "OPEN" || pull["isDraft"] != false {
            return Err(format!(
                "PR #{pr} is not an open, ready pull request (state {})",
                text(&pull["state"])
            ));
        }
        if pull["headRefOid"] != self.head.as_str() {
            return Err(format!(
                "PR #{pr} is at head {}, not at the reviewed head {}",
                text(&pull["headRefOid"]),
                self.head
            ));
        }
        let tip = &pull["baseRef"]["target"]["oid"];
        let queued = pull["mergeQueueEntry"]["position"].as_u64();
        // A queued pull request may sit behind a main that has moved, but only main counts.
        if pull["baseRefName"] != "main" || (queued.is_none() && *tip != self.base.as_str()) {
            return Err(format!(
                "PR #{pr} targets {} at {}, not main at {}",
                text(&pull["baseRefName"]),
                text(tip),
                self.base
            ));
        }
        if let Some(position) = queued {
            return Ok(Pull::Queued(position));
        }
        pull["id"]
            .as_str()
            .map(|id| Pull::Ready(id.to_owned()))
            .ok_or_else(|| format!("PR #{pr} has no node id"))
    }

    fn queued(&self, position: u64) -> String {
        format!(
            "ALREADY-QUEUED PR #{} head {} is at position {position} of the merge queue",
            self.pr, self.head
        )
    }

    fn subject(&self) -> String {
        format!("pr-{}", self.pr)
    }

    /// Append the queue status to the landing stage ledger.
    fn record(&self, home: &Path, started: i64, result: &str) -> Result<(), String> {
        timeline::append(
            &timeline::ledger(home),
            &timeline::Stage {
                subject: self.subject(),
                head: self.head.clone(),
                stage: "queue_admit".into(),
                host: "github".into(),
                start: started,
                end: chrono::Utc::now().timestamp(),
                result: result.into(),
            },
        )
    }

    /// Report an entry already in the queue. An applying run records it when this head has no row
    /// yet, as after a run that stopped or could not write once GitHub had accepted.
    fn found(&self, home: &Path, position: u64, apply: bool) -> Vec<String> {
        let mut lines = vec![self.queued(position)];
        if apply {
            let recorded = timeline::load(&timeline::ledger(home)).and_then(|rows| {
                let known = rows.iter().any(|row| {
                    row.stage == "queue_admit"
                        && row.head == self.head
                        && row.subject == self.subject()
                });
                if known {
                    return Ok(());
                }
                self.record(home, chrono::Utc::now().timestamp(), "found_queued")
            });
            lines.extend(recorded.err().map(not_recorded));
        }
        lines
    }

    /// Queue exactly the reviewed head; GitHub refuses when the head moved.
    fn enqueue(&self, node: &str) -> Result<String, String> {
        let again = "the request may have reached GitHub; run queue-admit again to read the queue";
        let answer = graphql(
            &[
                variable("-f", "query", ENQUEUE),
                variable("-f", "id", node),
                variable("-f", "head", &self.head),
            ]
            .concat(),
        )
        .map_err(|error| format!("{error}; {again}"))?;
        let entry = &answer["data"]["enqueuePullRequest"]["mergeQueueEntry"];
        let position = entry["position"].as_u64().filter(|_| {
            entry["id"].is_string()
                && entry["pullRequest"]["number"] == self.pr
                && entry["pullRequest"]["headRefOid"] == self.head.as_str()
        });
        let position = position
            .ok_or_else(|| format!("GitHub returned no queue entry for this head; {again}"))?;
        Ok(format!(
            "QUEUED PR #{} head {} at position {position} of the merge queue",
            self.pr, self.head
        ))
    }
}

/// The pull request is queued by now, so a failed record is reported, not refused.
fn not_recorded(error: String) -> String {
    format!("queue status not recorded: {error}")
}

fn parse(args: &[String]) -> Result<(BTreeMap<String, String>, bool), String> {
    let mut flags = BTreeMap::new();
    let mut apply = false;
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let name = flag.strip_prefix("--").ok_or(USAGE)?;
        match name {
            "apply" => apply = true,
            "repo" | "pr" | "head" | "base" | "hosts" | "deploy-ledgers" => {
                let value = rest.next().ok_or(USAGE)?;
                if flags.insert(name.to_owned(), value.clone()).is_some() {
                    return Err(format!("{USAGE}\n{flag} is given twice"));
                }
            }
            _ => return Err(format!("{USAGE}\nunknown flag {flag}")),
        }
    }
    Ok((flags, apply))
}

pub(super) fn run_cli(home: &Path, args: &[String]) -> Result<Vec<String>, String> {
    let (flags, apply) = parse(args)?;
    let need = |name: &str| {
        flags
            .get(name)
            .ok_or_else(|| format!("{USAGE}\nmissing --{name}"))
    };
    let repo = PathBuf::from(need("repo")?);
    let commit = |name: &str| {
        need(name).and_then(|value| {
            (value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
                .then(|| value.to_ascii_lowercase())
                .ok_or_else(|| format!("{USAGE}\n--{name} needs a full commit id"))
        })
    };
    let slug = github::repository(&git::out(&repo, &["remote", "get-url", "origin"])?)?;
    let (owner, name) = slug
        .split_once('/')
        .ok_or("origin must name an owner/repository")?;
    let candidate = Candidate {
        owner: owner.into(),
        name: name.into(),
        pr: need("pr")?
            .parse()
            .map_err(|_| format!("{USAGE}\n--pr needs a number"))?,
        head: commit("head")?,
        base: commit("base")?,
    };
    if let Pull::Queued(position) = candidate.read()? {
        return Ok(candidate.found(home, position, apply));
    }
    let started = chrono::Utc::now().timestamp();
    // A preview records nothing; an applied admission keeps the ledgers it was judged by.
    let mut lines = deploy_guard::admit(home, &repo, &candidate.base, &flags, apply)
        .map_err(|refusals| format!("queue admission refused:\n{refusals}"))?;
    if !apply {
        lines.push(format!(
            "QUEUE-PREVIEW PR #{} head {} may be queued; nothing changed. Run again with --apply to queue it.",
            candidate.pr, candidate.head
        ));
        return Ok(lines);
    }
    // Asking the hosts takes time: the pull request and main are read again before the write.
    match candidate.read()? {
        Pull::Queued(position) => lines.extend(candidate.found(home, position, apply)),
        Pull::Ready(node) => {
            lines.push(candidate.enqueue(&node)?);
            lines.extend(
                candidate
                    .record(home, started, "queued")
                    .err()
                    .map(not_recorded),
            );
        }
    }
    Ok(lines)
}
