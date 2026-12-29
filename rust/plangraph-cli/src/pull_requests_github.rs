//! The open pull requests and the merge queue, read by paged GraphQL queries: one list query
//! carries everything about a head, so no field of a row can come from another head.
use crate::{ci_watch::github::Github, wait_ci::rollup::FAILED};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Pull requests per list page, and commits per follow-up request for further checks.
const PAGE: usize = 25;
/// Commit messages read per pull request: the newest ones, as the list query asks for them.
const COMMITS: u64 = 100;

macro_rules! contexts {
    () => {
        "pageInfo{hasNextPage endCursor} nodes{__typename \
         ... on CheckRun{name status conclusion startedAt completedAt databaseId \
         checkSuite{createdAt}} \
         ... on StatusContext{context state createdAt}}"
    };
}
const LIST: &str = concat!(
    "query($owner:String!,$name:String!,$after:String){repository(owner:$owner,name:$name){",
    "pullRequests(states:OPEN,first:25,after:$after,orderBy:{field:CREATED_AT,direction:DESC}){",
    "pageInfo{hasNextPage endCursor} nodes{",
    "number title url body isDraft mergeable reviewDecision createdAt updatedAt ",
    "author{__typename login} labels(first:100){nodes{name}} ",
    "baseRefName baseRefOid headRefName headRefOid headRepository{nameWithOwner} ",
    "history:commits(last:100){totalCount nodes{commit{message}}} ",
    "head:commits(last:1){nodes{commit{oid statusCheckRollup{contexts(first:100){",
    contexts!(),
    "}}}}}",
    "}}}}"
);
const QUEUE: &str = concat!(
    "query($owner:String!,$name:String!,$after:String){repository(owner:$owner,name:$name){",
    "mergeQueue(branch:\"main\"){entries(first:100,after:$after){",
    "pageInfo{hasNextPage endCursor} nodes{position pullRequest{number headRefOid} headCommit{oid}}}}}}"
);

/// A check run's place among the runs of its name: the creation of its check suite, whether it
/// has no start yet, its start and its `databaseId`.
type Age = (String, bool, String, u64);

/// The newest check run and the newest commit status of one name, and whether each failed
/// (`None`: running).
#[derive(Default)]
pub(super) struct Report {
    /// The run's place, its time against a commit status and its outcome.
    run: Option<(Age, String, Option<bool>)>,
    status: Option<(String, Option<bool>)>,
}

impl Report {
    /// The outcome of the newer of the two.
    pub(super) fn failed(&self) -> Option<bool> {
        match (&self.run, &self.status) {
            (Some((_, ran, run)), Some((set, status))) => {
                if set > ran {
                    *status
                } else {
                    *run
                }
            }
            (Some((_, _, run)), None) => *run,
            (None, status) => status.as_ref().and_then(|(_, failed)| *failed),
        }
    }
}

pub(super) type Reports = BTreeMap<String, Report>;

/// One open pull request as GitHub reported it in one answer.
pub(crate) struct Pull {
    /// The fields the stored review rules read, in the shape of the REST pull request list.
    pub rest: Value,
    /// `None` while GitHub has not computed it.
    pub mergeable: Option<bool>,
    pub labels: Vec<String>,
    pub review_decision: Value,
    pub messages: Vec<String>,
    /// The head has more commits than those whose messages were read.
    pub older_commits: bool,
    /// The reports of exactly this head; `None` when they cannot be read.
    pub(super) checks: Option<Reports>,
    /// The cursor of the checks still to read.
    more: Option<String>,
}

/// The cursor of the following page; `None` when the page information has not the expected form.
fn next(page: &Value) -> Option<Option<String>> {
    if page["pageInfo"]["hasNextPage"].as_bool()? {
        page["pageInfo"]["endCursor"]
            .as_str()
            .map(|cursor| Some(cursor.to_owned()))
    } else {
        Some(None)
    }
}

/// Every node of the connection at `path` below `repository`; a page without the expected form
/// is an error, never an empty page.
fn connection(
    gh: &mut dyn Github,
    query: &str,
    slug: &str,
    path: &[&str],
) -> Result<Vec<Value>, String> {
    let (owner, name) = slug.split_once('/').ok_or("invalid repository")?;
    let invalid = || "unexpected GraphQL answer".to_owned();
    let mut nodes = Vec::new();
    let mut after = None::<String>;
    loop {
        let mut variables = vec![("owner", owner), ("name", name)];
        if let Some(after) = &after {
            variables.push(("after", after));
        }
        let reply = gh.graphql(query, &variables)?;
        if !reply["errors"].is_null() {
            return Err(invalid());
        }
        let page = path
            .iter()
            .fold(&reply["data"]["repository"], |value, key| &value[*key]);
        nodes.extend(
            page["nodes"]
                .as_array()
                .ok_or_else(invalid)?
                .iter()
                .cloned(),
        );
        match next(page).ok_or_else(invalid)? {
            Some(cursor) => after = Some(cursor),
            None => return Ok(nodes),
        }
    }
}

/// Keep the newest check run and the newest commit status per name.
///
/// Check runs of one name are ordered by the creation of their check suite; within one suite a
/// run without a start is the newest (the attempt that waits), else the later start; last the
/// `databaseId`, 0 when missing. Against a commit status a run stands at its completion, else its
/// start, else the creation of its suite.
fn add(reports: &mut Reports, contexts: &Value) -> Option<Option<String>> {
    for node in contexts["nodes"].as_array()? {
        let text = |key: &str| node[key].as_str();
        match text("__typename")? {
            "CheckRun" => {
                let failed = (text("status")? == "COMPLETED").then(|| {
                    text("conclusion").is_some_and(|conclusion| {
                        FAILED
                            .iter()
                            .any(|word| word.eq_ignore_ascii_case(conclusion))
                    })
                });
                let suite = node["checkSuite"]["createdAt"].as_str();
                let started = text("startedAt");
                let age = (
                    suite.unwrap_or_default().to_owned(),
                    started.is_none(),
                    started.unwrap_or_default().to_owned(),
                    node["databaseId"].as_u64().unwrap_or_default(),
                );
                let time = text("completedAt")
                    .or(started)
                    .or(suite)
                    .unwrap_or_default();
                let report = reports.entry(text("name")?.to_owned()).or_default();
                if report.run.as_ref().is_none_or(|(seen, ..)| *seen <= age) {
                    report.run = Some((age, time.to_owned(), failed));
                }
            }
            "StatusContext" => {
                let failed = match text("state")? {
                    "SUCCESS" => Some(false),
                    "FAILURE" | "ERROR" => Some(true),
                    _ => None,
                };
                let time = text("createdAt")?;
                let report = reports.entry(text("context")?.to_owned()).or_default();
                if report
                    .status
                    .as_ref()
                    .is_none_or(|(seen, _)| seen.as_str() <= time)
                {
                    report.status = Some((time.to_owned(), failed));
                }
            }
            _ => return None,
        }
    }
    next(contexts)
}

/// The text at `pointer` of every node of a connection.
fn strings(connection: &Value, pointer: &str) -> Vec<String> {
    connection["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| node.pointer(pointer)?.as_str())
        .map(str::to_owned)
        .collect()
}

/// One node of the list query; `None` when it has not the expected form.
fn pull(node: &Value) -> Option<Pull> {
    let number = node["number"].as_u64()?;
    let head = node["headRefOid"]
        .as_str()
        .filter(|oid| oid.len() == 40 && oid.bytes().all(|byte| byte.is_ascii_hexdigit()))?;
    let mergeable = match node["mergeable"].as_str()? {
        "MERGEABLE" => Some(true),
        "CONFLICTING" => Some(false),
        "UNKNOWN" => None,
        _ => return None,
    };
    // The REST list names a bot `name[bot]`.
    let author = node["author"]["login"].as_str().map(|login| {
        let bot = node["author"]["__typename"] == "Bot";
        format!("{login}{}", if bot { "[bot]" } else { "" })
    });
    let rest = json!({"number":number,"title":node["title"],"html_url":node["url"],
        "user":{"login":author},"draft":node["isDraft"].as_bool()?,"body":node["body"],
        "head":{"sha":head,"ref":node["headRefName"],
            "repo":{"full_name":node["headRepository"]["nameWithOwner"]}},
        "base":{"ref":node["baseRefName"],"sha":node["baseRefOid"]},
        "created_at":node["createdAt"],"updated_at":node["updatedAt"]});
    let commit = &node["head"]["nodes"][0]["commit"];
    let (mut checks, mut more) = (None, None);
    if commit["oid"] == head {
        match commit.get("statusCheckRollup") {
            Some(Value::Null) => checks = Some(Reports::new()),
            Some(rollup) => {
                let mut reports = Reports::new();
                if let Some(cursor) = add(&mut reports, &rollup["contexts"]) {
                    (checks, more) = (Some(reports), cursor);
                }
            }
            None => {}
        }
    }
    Some(Pull {
        rest,
        mergeable,
        labels: strings(&node["labels"], "/name"),
        review_decision: node["reviewDecision"].clone(),
        messages: strings(&node["history"], "/commit/message"),
        older_commits: node["history"]["totalCount"].as_u64()? > COMMITS,
        checks,
        more,
    })
}

/// The aliases the errors of an answer name; `None` when an error names none, which leaves
/// nothing of the answer to trust.
fn named_by_errors(reply: &Value) -> Option<BTreeSet<&str>> {
    match &reply["errors"] {
        Value::Null => Some(BTreeSet::new()),
        errors => errors
            .as_array()?
            .iter()
            .map(|error| {
                let path = &error["path"];
                path[1].as_str().filter(|_| path[0] == "repository")
            })
            .collect(),
    }
}

/// Read the checks past the first page, for many heads in one request. A head whose alias is
/// null or named by an error stays without checks, as do all heads of a failed request.
fn further_checks(gh: &mut dyn Github, slug: &str, pulls: &mut [Pull]) {
    let Some((owner, name)) = slug.split_once('/') else {
        return;
    };
    let mut open: Vec<usize> = (0..pulls.len())
        .filter(|&index| pulls[index].more.is_some())
        .collect();
    while !open.is_empty() {
        let batch: Vec<usize> = open.drain(..open.len().min(PAGE)).collect();
        let mut query =
            "query($owner:String!,$name:String!){repository(owner:$owner,name:$name){".to_owned();
        for (alias, &index) in batch.iter().enumerate() {
            let oid = json!(pulls[index].rest["head"]["sha"]);
            let after = json!(pulls[index].more);
            query += &format!(
                "c{alias}:object(oid:{oid}){{... on Commit{{statusCheckRollup{{\
                 contexts(first:100,after:{after}){{"
            );
            query += contexts!();
            query += "}}}}";
        }
        query += "}}";
        let reply = gh.graphql(&query, &[("owner", owner), ("name", name)]).ok();
        let answer = reply
            .as_ref()
            .and_then(|reply| Some((reply, named_by_errors(reply)?)));
        for (alias, &index) in batch.iter().enumerate() {
            let pull = &mut pulls[index];
            let cursor = answer.as_ref().and_then(|(reply, named)| {
                let alias = format!("c{alias}");
                if named.contains(alias.as_str()) {
                    return None;
                }
                let commit = &reply["data"]["repository"][alias];
                add(
                    pull.checks.as_mut()?,
                    &commit["statusCheckRollup"]["contexts"],
                )
            });
            match cursor {
                Some(cursor) => {
                    if cursor.is_some() {
                        open.push(index);
                    }
                    pull.more = cursor;
                }
                None => (pull.checks, pull.more) = (None, None),
            }
        }
    }
}

/// All open pull requests with their heads' checks, or why the list cannot be read.
pub(crate) fn open_pulls(gh: &mut dyn Github, slug: &str) -> Result<Vec<Pull>, String> {
    let unavailable = || "pull request list unavailable".to_owned();
    let nodes = connection(gh, LIST, slug, &["pullRequests"]).map_err(|_| unavailable())?;
    let mut pulls = nodes
        .iter()
        .map(pull)
        .collect::<Option<Vec<_>>>()
        .ok_or_else(unavailable)?;
    further_checks(gh, slug, &mut pulls);
    Ok(pulls)
}

/// The merge queue of main: pull request number to its place.
pub(crate) fn merge_queue(gh: &mut dyn Github, slug: &str) -> Result<BTreeMap<u64, u64>, String> {
    connection(gh, QUEUE, slug, &["mergeQueue", "entries"])?
        .iter()
        .map(|node| {
            node["pullRequest"]["number"]
                .as_u64()
                .zip(node["position"].as_u64())
                .ok_or_else(|| "invalid merge queue entry".into())
        })
        .collect()
}

/// The head commit one queue entry names; `None` while GitHub has not built it.
fn entry_commit(node: &Value) -> Result<Option<String>, String> {
    let invalid = || "invalid merge queue entry".to_owned();
    match node.get("headCommit") {
        Some(Value::Null) => Ok(None),
        Some(commit) => Ok(Some(commit["oid"].as_str().ok_or_else(invalid)?.to_owned())),
        None => Err(invalid()),
    }
}

/// A queue entry's PR head and its generated merge group commit, from the same query.
pub(crate) struct QueueHead {
    pub head: String,
    pub group: Option<String>,
}

pub(crate) fn merge_queue_heads(
    gh: &mut dyn Github,
    slug: &str,
) -> Result<BTreeMap<u64, QueueHead>, String> {
    connection(gh, QUEUE, slug, &["mergeQueue", "entries"])?
        .iter()
        .map(|node| {
            let number = node["pullRequest"]["number"].as_u64();
            let number = number.ok_or("invalid merge queue entry")?;
            let head = node["pullRequest"]["headRefOid"]
                .as_str()
                .filter(|head| pg_worker_core::lane_delete::valid_sha(head))
                .ok_or("invalid merge queue pull request head")?;
            Ok((
                number,
                QueueHead {
                    head: head.into(),
                    group: entry_commit(node)?,
                },
            ))
        })
        .collect()
}

/// The head commits of the entries in the merge queue of main.
pub(crate) fn merge_queue_commits(
    gh: &mut dyn Github,
    slug: &str,
) -> Result<BTreeSet<String>, String> {
    connection(gh, QUEUE, slug, &["mergeQueue", "entries"])?
        .iter()
        .filter_map(|node| entry_commit(node).transpose())
        .collect()
}
