//! The one check every code path that opens a pull request asks first.
//!
//! A head is published only with all three: the complete proof file of an item it completes, an
//! accepted review of a family other than every writer's, and green tests. Each missing one is
//! refused with its own reason, and the caller opens nothing when any is missing.

use crate::done_proofs;
use std::{path::Path, time::Instant};

/// The three facts on the exact head, each judged by the caller's own record.
pub struct Evidence {
    pub proof: Result<(), String>,
    pub review: Result<(), String>,
    pub tests: Result<(), String>,
}

/// Refuse with every missing item named; `Ok` only when all three hold.
pub fn require(evidence: Evidence) -> Result<(), String> {
    let mut reasons = Vec::new();
    for (label, result) in [
        ("done-point proof", evidence.proof),
        ("independent review", evidence.review),
        ("green tests", evidence.tests),
    ] {
        if let Err(reason) = result {
            reasons.push(format!("{label}: {reason}"));
        }
    }
    if reasons.is_empty() {
        return Ok(());
    }
    Err(format!(
        "pull request refused, no proof of completion on the head ({})",
        reasons.join("; ")
    ))
}

/// The head holds the complete proof file of at least one `Plan-Item` of the range.
///
/// A `Plan-Item-Part` opens nothing. Every open item the range names must be complete.
pub fn proof(root: &Path, base: &str, head: &str) -> Result<(), String> {
    let until = Instant::now() + std::time::Duration::from_secs(600);
    let keys = done_proofs::claimed(root, base, head, "Plan-Item", until)?;
    if keys.is_empty() {
        return Err("no commit of the range carries a Plan-Item trailer".into());
    }
    let (items, _) = done_proofs::snapshot()?;
    let mut judged = 0_usize;
    let mut faults = Vec::new();
    for key in keys {
        if !key.contains(':') {
            faults.push(format!("{key}: name the item as project:ID"));
            continue;
        }
        let done = match items
            .as_ref()
            .and_then(|items| items.iter().find(|item| item["key"].as_str() == Some(&key)))
        {
            Some(item) if matches!(item["state"].as_str(), Some("done" | "cancelled")) => continue,
            Some(item) => done_proofs::points(item["done_criteria"].as_str().unwrap_or_default()),
            None => Vec::new(),
        };
        judged += 1;
        faults.extend(done_proofs::read(root, head, &key, until)?.faults(&done));
    }
    if faults.is_empty() && judged > 0 {
        return Ok(());
    }
    if faults.is_empty() {
        faults.push("every named item is already closed".into());
    }
    Err(faults.join(" | "))
}

/// A review of `read` still stands for `head` when the whole difference is files under `done.d/`.
///
/// `read` must be an ancestor of `head`. Any other changed path, or a merge that brings other
/// content, needs a review of the exact head. The proof file itself is always judged on `head`.
pub fn carried(root: &Path, read: &str, head: &str) -> Result<(), String> {
    if read == head {
        return Ok(());
    }
    for sha in [read, head] {
        if !crate::lane_delete::valid_sha(sha) {
            return Err(format!("{sha} is not a full commit id"));
        }
    }
    crate::git::git(root, &["merge-base", "--is-ancestor", read, head])
        .map_err(|_| format!("the reviewed commit {read} is not an ancestor of {head}"))?;
    let changed = crate::git::git(
        root,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            read,
            head,
            "--",
        ],
    )
    .map_err(|error| format!("difference of {read}..{head} unreadable: {error}"))?;
    let prefix = format!("{}/", done_proofs::DIR);
    let other: Vec<&str> = changed
        .split('\0')
        .filter(|path| !path.is_empty() && !path.starts_with(&prefix))
        .collect();
    if other.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the review of {read} does not cover {head}: changed outside done.d/: {}",
            other.join(", ")
        ))
    }
}

/// The local record of the fast checks of the exact head is green.
pub fn tests(root: &Path, head: &str) -> Result<(), String> {
    if crate::fast_check_stamp::green(root, head) {
        Ok(())
    } else {
        Err(format!("no green check record for {head}"))
    }
}

#[cfg(test)]
mod tests_of_gate {
    use super::*;

    #[test]
    fn each_missing_item_is_named_and_none_means_open() {
        let all = require(Evidence {
            proof: Err("p".into()),
            review: Err("r".into()),
            tests: Err("t".into()),
        })
        .unwrap_err();
        for label in [
            "done-point proof: p",
            "independent review: r",
            "green tests: t",
        ] {
            assert!(all.contains(label), "{all}");
        }
        let one = require(Evidence {
            proof: Ok(()),
            review: Ok(()),
            tests: Err("t".into()),
        })
        .unwrap_err();
        assert!(
            one.contains("green tests: t") && !one.contains("proof:"),
            "{one}"
        );
        assert!(require(Evidence {
            proof: Ok(()),
            review: Ok(()),
            tests: Ok(())
        })
        .is_ok());
    }
}
