//! Put the computed GO binding on the Keeper's close evidence of a landed pull request.
use super::{
    go_binding::{contribution, evaluate, missing, Missing, CHECKS, INTEGRATION, KEYS, WRITER},
    stored_verdicts::Stored,
};
use crate::land::git;
use serde_json::{json, Value};
use std::path::Path;

/// Add `go_bindings` for every proof with complete evidence and a named flag for every gap. A
/// bound pull request needs no decision row; a hand row stays in `go_rows` and flags nothing away.
pub(crate) fn annotate(
    evidence: &mut Value,
    item: &str,
    proofs: &[Value],
    repo: Option<&Path>,
    stored: &Stored,
) {
    let mut bindings = Vec::new();
    let mut unbound = 0;
    for proof in proofs.iter().filter(|proof| proof["lane_merge"] != true) {
        let (head, merge) = (
            proof["head"].as_str().unwrap_or(""),
            proof["merge_sha"].as_str().unwrap_or(""),
        );
        let (binding, mut absent) = match repo {
            Some(repo) => landed(repo, item, head, merge, stored),
            None => (
                None,
                vec![missing(INTEGRATION, "the project has no local checkout")],
            ),
        };
        let green = evidence["landings"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["merge_sha"] == merge && row["checks"]["verified"] == true)
        });
        if !green {
            absent.push(missing(
                CHECKS,
                "the required checks of the merged head are not verified green",
            ));
        }
        match binding {
            Some((keys, reviews)) if absent.is_empty() => bindings.push(json!({
                "pr": proof["pr"], "head": head, "merge_sha": merge,
                "keys": keys, "reviews": reviews,
            })),
            _ => unbound += 1,
        }
        for gap in absent {
            let flag = &mut evidence["flags"][gap.input];
            if flag.is_null() {
                *flag = json!([]);
            }
            if let Some(rows) = flag.as_array_mut() {
                rows.push(json!({"pr": proof["pr"], "head": head, "reason": gap.reason}));
            }
        }
    }
    if let Some(flags) = evidence["flags"].as_object_mut() {
        if unbound == 0 && !bindings.is_empty() {
            flags.remove("go_rows_unverified");
        }
        let rowless = flags.get_mut("go_row_missing");
        if let Some(prs) = rowless.and_then(|flag| flag["prs"].as_array_mut()) {
            prs.retain(|pr| !bindings.iter().any(|binding| binding["pr"] == *pr));
            if prs.is_empty() {
                flags.remove("go_row_missing");
            }
        }
    }
    evidence["go_bindings"] = Value::Array(bindings);
}

type Bound = (Vec<String>, Vec<String>);

/// The evaluation of one landing: the pull request's commits are those the merge brought in.
fn landed(
    repo: &Path,
    item: &str,
    head: &str,
    merge: &str,
    stored: &Stored,
) -> (Option<Bound>, Vec<Missing>) {
    let contribution = match contribution(repo, &format!("{merge}^1"), head) {
        Ok(contribution) => contribution,
        Err(reason) => {
            let absent = [WRITER, KEYS, INTEGRATION]
                .into_iter()
                .map(|input| missing(input, reason.clone()))
                .collect();
            return (None, absent);
        }
    };
    let (reviews, mut absent) = evaluate(repo, head, &contribution, stored);
    if !contribution.keys.is_empty() && !contribution.keys.contains(item) {
        absent.push(missing(KEYS, format!("no commit of the PR names {item}")));
    }
    if let Err(reason) = as_reviewed(repo, head, merge) {
        absent.push(missing(INTEGRATION, reason));
    }
    let keys = contribution.keys.into_iter().collect();
    (Some((keys, reviews)), absent)
}

/// The landed tree must equal a clean replay of the reviewed head onto the merge's first parent.
fn as_reviewed(repo: &Path, head: &str, merge: &str) -> Result<(), String> {
    let line = git::out(repo, &["rev-list", "--parents", "-n", "1", merge])?;
    let parts: Vec<&str> = line.split_whitespace().collect();
    let [_, first, second] = parts[..] else {
        return Err("the landing is not a two-parent merge".into());
    };
    if second != head {
        return Err("the landing does not merge the reviewed head".into());
    }
    let checkout = git::Checkout::new(repo, first)?;
    let date = git::out(repo, &["log", "-1", "--format=%cI", merge])?;
    let replay = git::merge(checkout.path(), None, head, "replay", &date)?;
    let landed = git::out(repo, &["rev-parse", &format!("{merge}^{{tree}}")])?;
    match replay {
        git::Merged::Clean { tree, .. } if tree == landed => Ok(()),
        git::Merged::Clean { .. } => Err("the landed tree has content no review saw".into()),
        git::Merged::Conflict { .. } => {
            Err("the landing resolved a conflict that no review saw".into())
        }
    }
}
