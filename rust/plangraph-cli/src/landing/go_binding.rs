//! The computed GO binding: a pull request's head, its item keys and the accepting reviews, read
//! from commit trailers and stored verdicts. `arm-pr` and the Keeper close share this evaluation.
use super::stored_verdicts::{Stored, Verdict};
use crate::land::git;
use pg_worker_core::{
    run::record::{normalize_item_key, valid_item_key},
    writer_families::{commit_families, keeper_family_table, python_command, KeeperFamilyTable},
};
use serde::Serialize;
use std::{collections::BTreeSet, path::Path};

pub(crate) const REVIEW: &str = "go_review_verdicts_missing";
pub(crate) const COVERAGE: &str = "go_review_coverage_unverified";
pub(crate) const CHECKS: &str = "go_required_checks_unverified";
pub(crate) const WRITER: &str = "go_writer_provenance_missing";
pub(crate) const KEYS: &str = "go_item_keys_unverified";
pub(crate) const INTEGRATION: &str = "go_integration_unverified";

/// One input of the binding that is absent or cannot be read.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Missing {
    pub input: &'static str,
    pub reason: String,
}

/// Name an absent input.
pub(crate) fn missing(input: &'static str, reason: impl Into<String>) -> Missing {
    let reason = reason.into();
    Missing { input, reason }
}

/// What the commits of `base..head` say about the pull request.
pub(crate) struct Contribution {
    pub merge_base: String,
    pub keys: BTreeSet<String>,
    pub paths: Vec<String>,
    writers: Result<BTreeSet<String>, String>,
}

/// Read keys, writer families and changed paths of `base..head` from the local checkout.
pub(crate) fn contribution(repo: &Path, base: &str, head: &str) -> Result<Contribution, String> {
    for commit in [base, head] {
        git::out(repo, &["cat-file", "-e", &format!("{commit}^{{commit}}")])
            .map_err(|_| format!("commit {commit} is not in this checkout; fetch it first"))?;
    }
    let merge_base = git::out(repo, &["merge-base", base, head])?;
    let range = format!("{base}..{head}");
    let trailer = |key: &str| format!("%x01%(trailers:key={key},valueonly,unfold,separator=%x02)");
    let format = format!(
        "--format=%H{}{}{}{}%x00",
        trailer("Writer"),
        trailer("Hand-Edit"),
        trailer("Plan-Item"),
        trailer("Plan-Item-Part")
    );
    let log = git::out(repo, &["log", "--no-merges", &format, &range])?;
    let mut keys = BTreeSet::new();
    let mut unnamed = Vec::new();
    for record in log.split('\0').map(str::trim).filter(|row| !row.is_empty()) {
        let fields: Vec<&str> = record.split('\u{1}').collect();
        let [sha, writer, hand_edit, item, part] = fields[..] else {
            return Err("commit trailers cannot be read".into());
        };
        if writer.trim().is_empty() && hand_edit.trim().is_empty() {
            unnamed.push(&sha[..12.min(sha.len())]);
        }
        keys.extend(
            item.split('\u{2}')
                .chain(part.split('\u{2}'))
                .map(|key| normalize_item_key(key.trim()))
                .filter(|key| valid_item_key(key)),
        );
    }
    let writers = if unnamed.is_empty() {
        commit_families(repo, base, head, &[], &|| python_command(None)).map(|read| {
            read.per_commit
                .into_iter()
                .flat_map(|(_, families)| families)
                .collect()
        })
    } else {
        Err(format!("no Writer trailer on {}", unnamed.join(", ")))
    };
    let diff = git::out(
        repo,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            &merge_base,
            head,
        ],
    )?;
    Ok(Contribution {
        merge_base,
        keys,
        paths: diff
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_owned)
            .collect(),
        writers,
    })
}

/// The stored reviews seen against one contribution.
struct Reviews<'a> {
    repo: &'a Path,
    merge_base: &'a str,
    verdicts: &'a [Verdict],
    writers: BTreeSet<String>,
    table: KeeperFamilyTable,
}

impl Reviews<'_> {
    /// Every reviewer is a known family that wrote none of the contribution.
    fn outside(&self, verdict: &Verdict) -> bool {
        verdict.admitted
            && verdict.reviewers.iter().all(|name| {
                self.table.canonical.get(name).is_some_and(|family| {
                    self.table.registered.contains(family) && !self.writers.contains(family)
                })
            })
    }

    /// The reviewed range reaches the merge base, directly or over earlier reviewed heads. A
    /// rejected earlier head counts only when the same reviewer family reviewed the fix.
    fn covered<'a>(&'a self, verdict: &'a Verdict, key: &str, seen: &mut Vec<&'a str>) -> bool {
        let Some(base) = verdict.base.as_deref() else {
            return true;
        };
        if git::is_ancestor(self.repo, base, self.merge_base).unwrap_or(false) {
            return true;
        }
        if seen.contains(&base) {
            return false;
        }
        seen.push(base);
        self.verdicts.iter().any(|earlier| {
            earlier.head == base
                && covers(earlier, key)
                && self.outside(earlier)
                && (earlier.accepted || earlier.reviewers == verdict.reviewers)
                && self.covered(earlier, key, seen)
        })
    }
}

/// The verdict was given for this item key.
fn covers(verdict: &Verdict, key: &str) -> bool {
    verdict.keys.as_ref().is_none_or(|keys| keys.contains(key))
}

/// The accepting reviews of `head`, or every input that keeps it from being bound.
pub(crate) fn evaluate(
    repo: &Path,
    head: &str,
    contribution: &Contribution,
    stored: &Stored,
) -> (Vec<String>, Vec<Missing>) {
    let mut absent = Vec::new();
    let mut accepted = BTreeSet::new();
    if contribution.keys.is_empty() {
        absent.push(missing(KEYS, "no commit has a Plan-Item trailer"));
    }
    for (named, reason) in &stored.unread {
        if named.is_empty() || named == head {
            absent.push(missing(REVIEW, reason));
        }
    }
    for verdict in stored.verdicts.iter().filter(|v| v.head == head) {
        if !verdict.accepted && contribution.keys.iter().any(|key| covers(verdict, key)) {
            let reason = format!("{} rejects this head", verdict.source);
            absent.push(missing(REVIEW, reason));
        }
    }
    let writers = match &contribution.writers {
        Ok(writers) => writers,
        Err(reason) => {
            absent.push(missing(WRITER, reason));
            return (Vec::new(), absent);
        }
    };
    let names: Vec<String> = stored
        .verdicts
        .iter()
        .flat_map(|verdict| verdict.reviewers.iter())
        .chain(writers)
        .cloned()
        .collect();
    let table = match keeper_family_table(&names, &|| python_command(None)) {
        Ok(table) => table,
        Err(reason) => {
            absent.push(missing(REVIEW, reason));
            return (Vec::new(), absent);
        }
    };
    let reviews = Reviews {
        repo,
        merge_base: &contribution.merge_base,
        verdicts: &stored.verdicts,
        writers: writers
            .iter()
            .map(|name| table.canonical.get(name).unwrap_or(name).clone())
            .collect(),
        table,
    };
    for key in &contribution.keys {
        let at_head: Vec<&Verdict> = reviews
            .verdicts
            .iter()
            .filter(|v| v.head == head && v.accepted && covers(v, key) && reviews.outside(v))
            .collect();
        if at_head.is_empty() {
            let reason = format!("no accepting review of {key} by a family that did not write it");
            absent.push(missing(REVIEW, reason));
        } else if let Some(verdict) = at_head
            .iter()
            .find(|v| reviews.covered(v, key, &mut Vec::new()))
        {
            accepted.insert(verdict.source.clone());
        } else {
            let reason = format!("the reviews of {key} start after an unreviewed commit");
            absent.push(missing(COVERAGE, reason));
        }
    }
    (accepted.into_iter().collect(), absent)
}
