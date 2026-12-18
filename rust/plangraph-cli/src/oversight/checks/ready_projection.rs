use super::{
    contains, gate::pull_status, number, pull_head, sha, train_pr, Github, Receipt, Status, Waiting,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(super) struct Projection<'a> {
    pub(super) receipts: BTreeMap<String, Receipt>,
    pub(super) uncounted: &'a BTreeSet<String>,
    pub(super) frozen: &'a BTreeMap<String, Vec<String>>,
}

/// Find open PRs and trains at pinned heads, including heads with a receipt but no PR.
pub(super) fn project(
    repo: &Path,
    slug: &str,
    gh: &mut impl Github,
    pulls: Vec<Value>,
    inputs: Projection<'_>,
    now: i64,
) -> Result<(Vec<Waiting>, Option<String>), String> {
    let Projection {
        receipts,
        uncounted,
        frozen,
    } = inputs;
    if receipts.is_empty() {
        return Ok((Vec::new(), None));
    }
    let main = gh.value("branches/main")?;
    let main = sha(&main["commit"]["sha"]).ok_or("main's head is unavailable")?;
    let trains: Vec<_> = pulls.iter().filter(|pr| train_pr(pr, slug)).collect();
    let mut delivered = BTreeSet::new();
    let mut unresolved = BTreeSet::new();
    for (train, heads) in frozen {
        if heads.iter().any(|head| receipts.contains_key(head)) {
            match contains(repo, gh, train, main, true) {
                Ok(Some(true)) => delivered.extend(heads.iter().map(String::as_str)),
                Ok(Some(false)) => (),
                Ok(None) | Err(_) => unresolved.extend(
                    heads
                        .iter()
                        .filter(|head| receipts.contains_key(*head))
                        .cloned(),
                ),
            }
        }
    }
    let mut required = None;
    let mut rows = Vec::new();
    for (head, receipt) in receipts {
        if delivered.contains(head.as_str()) {
            unresolved.remove(&head);
            continue;
        }
        let pull = pulls
            .iter()
            .find(|pr| pr["head"]["sha"] == head.as_str() && pr["base"]["ref"] == "main");
        match contains(repo, gh, &head, main, pull.is_some()) {
            Ok(Some(true)) => {
                unresolved.remove(&head);
                continue;
            }
            Ok(Some(false)) => (),
            Ok(None) if pull.is_none() => (),
            Ok(None) | Err(_) => {
                unresolved.insert(head);
                continue;
            }
        }
        let mut in_train = None;
        for train in &trains {
            let train_head = pull_head(train)?;
            if head == train_head {
                continue;
            }
            if frozen
                .get(train_head)
                .is_some_and(|heads| heads.contains(&head))
            {
                in_train = Some(number(train)?);
                break;
            }
            match contains(repo, gh, &head, train_head, pull.is_some()) {
                Ok(Some(true)) => {
                    in_train = Some(number(train)?);
                    break;
                }
                Ok(Some(false)) => (),
                Ok(None) if pull.is_none() => (),
                Ok(None) | Err(_) => {
                    unresolved.insert(head.clone());
                }
            }
        }
        let (status, green_at) = if let Some(pr) = in_train {
            unresolved.remove(&head);
            (Status::InTrain(pr), None)
        } else if unresolved.contains(&head) {
            continue;
        } else if uncounted.contains(&head) {
            (Status::ReviewUncounted, None)
        } else if let Some(pr) = pull {
            pull_status(repo, gh, pr, &head, &mut required)?
        } else {
            (Status::NoPullRequest, None)
        };
        let mut waiting = Waiting::new(head, receipt.at, now, status);
        waiting.green_at = green_at;
        waiting.recheck = receipt.recheck;
        rows.push(waiting);
    }
    rows.sort_by(|left, right| {
        right
            .age_seconds
            .cmp(&left.age_seconds)
            .then(left.head.cmp(&right.head))
    });
    let blind = (!unresolved.is_empty()).then(|| {
        format!(
            "ancestry unresolved for {} accepted heads",
            unresolved.len()
        )
    });
    Ok((rows, blind))
}
