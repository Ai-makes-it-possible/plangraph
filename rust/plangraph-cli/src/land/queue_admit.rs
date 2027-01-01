//! `plangraph land-train queue-admit`: queue one reviewed pull request only while the deployment
//! guard passes for the revision of main it would replace. It previews unless `--apply` is given.
use super::{deploy_guard, git};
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

/// Starts the refusal of an enqueue that GitHub answered with its request limit: nothing was queued,
/// so the caller may try the same head again once the limit resets.
pub(crate) const NOT_SENT: &str = "NOT-SENT ";

/// Why a GraphQL call failed: the request limit (definitive, the request did nothing) or anything else.
enum Failure {
    Limited(String),
    Other(String),
}

impl Failure {
    fn text(self) -> String {
        match self {
            Self::Limited(text) | Self::Other(text) => text,
        }
    }
}

/// One GraphQL call of the GitHub CLI, which holds the credentials. Calls before the mutation look
/// at the stored request limit first (`gated`); the mutation was gated by its caller already, right
/// before its receipt, and is not gated a second time. The call and the limit probe share one deadline.
fn graphql(args: &[String], gated: bool) -> Result<Value, Failure> {
    github::bounded(Duration::from_secs(60), || call(args, gated))
}

fn call(args: &[String], gated: bool) -> Result<Value, Failure> {
    let mut command = Command::new("gh");
    command.args(["api", "graphql"]).args(args);
    if gated {
        if let Some(refusal) = github::gated(&command) {
            return Err(Failure::Limited(refusal));
        }
    }
    let output = host_command::capture(&mut command, Duration::from_secs(60))
        .map_err(|error| Failure::Other(format!("gh api graphql: {error}")))?;
    if !output.status.success() {
        if let Some(refusal) = github::limit_refusal(&output) {
            return Err(Failure::Limited(refusal));
        }
        let text = String::from_utf8_lossy(&output.stderr);
        let cause = text.lines().last().unwrap_or("no output").trim();
        return Err(Failure::Other(format!(
            "gh api graphql: {}",
            redact::redact(cause)
        )));
    }
    let answer: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| Failure::Other("gh api graphql: invalid JSON".to_owned()))?;
    if !answer["errors"].is_null() {
        if let Some(refusal) = github::graphql_limit_refusal(&answer) {
            return Err(Failure::Limited(refusal));
        }
        return Err(Failure::Other(
            "gh api graphql: GitHub answered with errors".into(),
        ));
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
            true,
        )
        .map_err(Failure::text)?;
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

    /// Queue exactly the reviewed head; GitHub refuses when the head moved.
    fn enqueue(&self, node: &str) -> Result<String, String> {
        self.enqueue_with(&mut || {
            graphql(
                &[
                    variable("-f", "query", ENQUEUE),
                    variable("-f", "id", node),
                    variable("-f", "head", &self.head),
                ]
                .concat(),
                false,
            )
        })
    }

    fn enqueue_with(
        &self,
        call: &mut dyn FnMut() -> Result<Value, Failure>,
    ) -> Result<String, String> {
        let again = "the request may have reached GitHub; run queue-admit again to read the queue";
        let answer = call().map_err(|failure| match failure {
            Failure::Limited(limit) => format!("{NOT_SENT}{limit}"),
            Failure::Other(error) => format!("{error}; {again}"),
        })?;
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

/// The request limit is checked once, right before the send is recorded, and the mutation follows the
/// receipt with no second check: a refused send leaves no receipt, so the same head stays retryable
/// once the limit resets, and a limit published after the receipt cannot leave a receipt for a
/// mutation that never ran.
fn send(
    gate: &dyn Fn() -> Option<String>,
    before_enqueue: &mut dyn FnMut() -> Result<(), String>,
    enqueue: &mut dyn FnMut() -> Result<String, String>,
) -> Result<String, String> {
    if let Some(refusal) = gate() {
        return Err(refusal);
    }
    before_enqueue()?;
    enqueue()
}

pub(super) fn run_cli(home: &Path, args: &[String]) -> Result<Vec<String>, String> {
    run_hooked(home, args, &mut || Ok(()))
}

/// The same admission for a caller that records the send: `before_enqueue` runs right before the
/// mutation, and when it fails nothing is sent.
pub(crate) fn run_hooked(
    home: &Path,
    args: &[String],
    before_enqueue: &mut dyn FnMut() -> Result<(), String>,
) -> Result<Vec<String>, String> {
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
        return Ok(vec![candidate.queued(position)]);
    }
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
        Pull::Queued(position) => lines.push(candidate.queued(position)),
        Pull::Ready(node) => {
            let gate = || {
                let mut command = Command::new("gh");
                command.args(["api", "graphql"]);
                github::gated(&command)
            };
            lines.push(send(&gate, before_enqueue, &mut || {
                candidate.enqueue(&node)
            })?);
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[test]
    fn a_limited_send_records_no_receipt() {
        let recorded = Cell::new(false);
        let mut record = || {
            recorded.set(true);
            Ok(())
        };
        let mut enqueue = || Ok("QUEUED".to_owned());
        let error = send(&|| Some("limit used up".into()), &mut record, &mut enqueue).unwrap_err();
        assert_eq!(error, "limit used up");
        assert!(!recorded.get());
        assert!(send(&|| None, &mut record, &mut enqueue).is_ok());
        assert!(recorded.get());
    }

    /// A limit that another reader publishes after the receipt was written must not stop the
    /// mutation: the gate ran once, before the receipt, and nothing asks it again.
    #[test]
    fn a_limit_published_after_the_receipt_does_not_stop_the_mutation() {
        let steps = RefCell::new(Vec::new());
        let limited = Cell::new(false);
        let gate = || {
            steps.borrow_mut().push("gate");
            limited.get().then(|| "limit used up".to_owned())
        };
        let mut record = || {
            steps.borrow_mut().push("receipt");
            limited.set(true);
            Ok(())
        };
        let mut enqueue = || {
            steps.borrow_mut().push("enqueue");
            Ok("QUEUED".to_owned())
        };
        assert_eq!(send(&gate, &mut record, &mut enqueue).unwrap(), "QUEUED");
        assert_eq!(*steps.borrow(), ["gate", "receipt", "enqueue"]);
    }

    /// The typed answer of GitHub counts as the request limit whatever its text.
    #[test]
    fn the_throttle_of_the_enqueue_is_a_definitive_refusal() {
        let candidate = Candidate {
            owner: "o".into(),
            name: "r".into(),
            pr: 1,
            head: "a".repeat(40),
            base: "b".repeat(40),
        };
        let error = candidate
            .enqueue_with(&mut || Err(Failure::Limited("limit used up".into())))
            .unwrap_err();
        assert_eq!(error, "NOT-SENT limit used up");
        assert!(error.starts_with(NOT_SENT));
        let error = candidate
            .enqueue_with(&mut || Err(Failure::Other("gh api graphql: cut off".into())))
            .unwrap_err();
        assert!(!error.starts_with(NOT_SENT) && error.contains("may have reached GitHub"));
    }
}
