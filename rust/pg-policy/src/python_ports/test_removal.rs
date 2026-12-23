//! Case-level parity for deleted Python tests: every case a commit deletes needs a row in
//! `docs/test-parity/<ITEM-KEY>.tsv`, added by that commit, that names the Rust case standing for
//! it or says why it is unreachable. The policy is active when the range base carries this file.
use super::test_file;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod cases;
mod history;
mod rust_tests;
mod table;

use history::{Commit, History, Identity, Presence};
use table::{case_name, Row, DIRECTORY};

const MARKER: &str = "rust/pg-policy/src/python_ports/test_removal.rs";

/// What one commit deleted and which rows it brought.
struct Finding {
    commit: Commit,
    removed: Presence,
    refusals: Vec<String>,
}

/// The rows a commit adds: lines no parent's table holds, from tables it changes.
fn new_rows(history: &History<'_>, commit: &Commit) -> Result<Vec<String>, String> {
    let own = history.tables(&commit.id)?;
    let mut parents = Vec::new();
    for parent in &commit.parents {
        parents.push(history.tables(parent)?);
    }
    let mut inherited = BTreeSet::new();
    let changed: Vec<_> = own
        .iter()
        .filter(|(path, blob)| parents.iter().all(|tables| tables.get(*path) != Some(blob)))
        .collect();
    if changed.is_empty() {
        return Ok(Vec::new());
    }
    for tables in &parents {
        for blob in tables.values() {
            inherited.extend(history.blob(blob)?.lines().map(str::to_owned));
        }
    }
    let mut added = Vec::new();
    for (path, blob) in changed {
        let text = history.blob(blob)?;
        let lines = table::lines(path, &text)?;
        added.extend(
            lines
                .into_iter()
                .filter(|line| !inherited.contains(*line))
                .map(str::to_owned),
        );
    }
    Ok(added)
}

/// Check one added row against the commit's deletions, its Rust target and the range tip.
fn check_row(
    history: &History<'_>,
    finding: &Finding,
    line: &str,
    head: &str,
    head_rows: &BTreeSet<String>,
) -> Result<Row, String> {
    let row = Row::parse(line)?;
    let name = row.case_name();
    let deletes = finding.removed.iter().any(|(id, seen)| {
        (seen.path == row.python_path || id.origin == row.python_path)
            && id.test == row.python_test
            && seen.label == row.python_case
    });
    if !deletes {
        return Err(format!(
            "the row for {name} names a case this commit does not delete"
        ));
    }
    if !head_rows.contains(line) {
        return Err(format!("the row for {name} is gone at the range tip"));
    }
    if !row.unreachable() {
        for revision in [finding.commit.id.as_str(), head] {
            let source = history.text(revision, &row.rust_path)?;
            rust_tests::resolve(&row, source.as_ref().map(|text| text.as_str()))
                .map_err(|why| format!("the row for {name}: {why} at {revision}"))?;
        }
    }
    Ok(row)
}

/// Refusals for the range `base..head` of the repository at `repo`.
pub fn check(repo: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    let mut history = History::new(repo);
    if !history.has(base, MARKER)? {
        return Ok(Vec::new());
    }
    let mut findings = Vec::new();
    for commit in history.commits(base, head)? {
        let (removed, refusals) = history.removals(&commit)?;
        findings.push(Finding {
            commit,
            removed,
            refusals,
        });
    }
    // Retention is judged once every rename of the range is known.
    let base_present = history.present(base)?;
    let head_present = history.present(head)?;
    let mut head_rows = BTreeSet::new();
    for blob in history.tables(head)?.values() {
        head_rows.extend(history.blob(blob)?.lines().map(str::to_owned));
    }
    let lineage: BTreeSet<String> = history.first_parents(base)?.into_iter().collect();
    let landing: BTreeSet<String> = history
        .first_parents(&format!("{base}..{head}"))?
        .into_iter()
        .collect();
    let mut refused = Vec::new();
    let mut attributed: BTreeSet<Identity> = BTreeSet::new();
    for finding in &findings {
        let commit = &finding.commit;
        let sha = &commit.id;
        refused.extend(
            finding
                .refusals
                .iter()
                .map(|refusal| format!("FAIL {sha}: {refusal}")),
        );
        attributed.extend(finding.removed.keys().map(|id| history.settle(id)));
        // A side branch that syncs with main answers for the tests of the landing base.
        let sync = commit.parents.len() == 2
            && !landing.contains(sha)
            && lineage.contains(&commit.parents[1]);
        let based = commit.parents.len() == 1 || sync;
        let mut rows = Vec::new();
        if !finding.removed.is_empty() {
            let mut keys = BTreeSet::new();
            let added = match new_rows(&history, commit) {
                Ok(added) => added,
                Err(why) => {
                    refused.push(format!("FAIL {sha}: {why}"));
                    Vec::new()
                }
            };
            for line in added {
                match check_row(&history, finding, &line, head, &head_rows) {
                    Ok(row) => {
                        let key = (
                            row.python_path.clone(),
                            row.python_test.clone(),
                            row.python_case.clone(),
                        );
                        if !keys.insert(key) {
                            refused.push(format!(
                                "FAIL {sha}: the parity table names {} twice",
                                row.case_name()
                            ));
                        }
                        rows.push(row);
                    }
                    Err(why) => refused.push(format!("FAIL {sha}: {why}")),
                }
            }
        }
        let mut unknown = BTreeSet::new();
        for (id, seen) in &finding.removed {
            let id = history.settle(id);
            if head_present.contains_key(&id) || (based && !base_present.contains_key(&id)) {
                continue;
            }
            let name = case_name(&seen.path, &id.test, &seen.label);
            if let Some(why) = &seen.unknown {
                unknown.insert(format!(
                    "FAIL {sha}: {name}: the deleted cases cannot be read, so no table can cover them: {why}"
                ));
                continue;
            }
            let covered = rows.iter().any(|row| {
                (row.python_path == seen.path || row.python_path == id.origin)
                    && row.python_test == id.test
                    && row.python_case == seen.label
            });
            if !covered {
                refused.push(format!(
                    "FAIL {sha}: {name} is deleted without a parity row in {DIRECTORY}<ITEM-KEY>.tsv"
                ));
            }
        }
        refused.extend(unknown);
    }
    let mut lost = BTreeMap::new();
    for (id, seen) in &base_present {
        if !head_present.contains_key(id) && !attributed.contains(id) {
            lost.insert(case_name(&seen.path, &id.test, &seen.label), ());
        }
    }
    refused.extend(lost.keys().map(|name| {
        format!("FAIL {head}: {name} is gone and no commit of the range can be named for it")
    }));
    Ok(refused)
}

/// The writer hook proposes a one-parent commit even while a merge is staged. Judge it with
/// both parents, so deletions the merged side already covered stay covered.
pub fn check_writer(repo: &Path, base: &str, proposed: &str) -> Result<Vec<String>, String> {
    let history = History::new(repo);
    let proposed = history.with_merge_head(proposed)?;
    check(repo, base, &proposed)
}

/// A Python file whose tests the policy reads.
fn inspected(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.ends_with(".py")
        && (test_file(path)
            || path.split('/').any(|segment| segment == "test")
            || name.contains(".test.")
            || name.contains(".spec."))
}
