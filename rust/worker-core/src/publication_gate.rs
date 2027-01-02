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
    if !done_proofs::claimed(root, base, head, "Plan-Item-Part", until)?.is_empty() {
        return Err("a Plan-Item-Part in the range opens no pull request".into());
    }
    // A base that never adopted the proof rule leaves proof checking off, as in the policy gate.
    if !done_proofs::adopted(root, base, until)? {
        return Ok(());
    }
    let keys = done_proofs::claimed(root, base, head, "Plan-Item", until)?;
    if keys.is_empty() {
        return Err("no commit of the range carries a Plan-Item trailer".into());
    }
    let (items, warning) = done_proofs::snapshot()?;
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
            Some(item) => {
                let done = done_proofs::points(item["done_criteria"].as_str().unwrap_or_default());
                if done.is_empty() {
                    faults.push(format!("{key}: the item has no usable done text"));
                    continue;
                }
                done
            }
            None => {
                // The proof file is no checklist of its own: without the done text, nothing is complete.
                faults.push(format!(
                    "{key}: the done text is not in the Keeper snapshot{}",
                    warning
                        .as_ref()
                        .map_or(String::new(), |w| format!(" ({w})"))
                ));
                continue;
            }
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
