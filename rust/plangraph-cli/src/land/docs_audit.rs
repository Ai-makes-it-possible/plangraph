//! Audit the exact landed range and deliver a follow-up per missing mapped update.
use super::docs_fold_git::read;
use crate::ci_watch::keeper::{self, SliceKeeper};
use pg_worker_core::changelog_docs::{self, MissingDocs};
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::Path,
};

const KEEPER_DESCRIPTION_CAP: usize = 2000;

/// Apply the CI policy to the landed range, list stale citations, and file missing-doc gaps.
pub(super) fn run(root: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    if base == head {
        return Ok(Vec::new());
    }
    let report = changelog_docs::check(root, base, head, None)?;
    let mut lines = vec![format!(
        "docs check {base}..{head}: {} gap(s), {} policy error(s), {} warning(s), {}",
        report.missing_docs.len(),
        report.docs_errors.len() + report.problems.len(),
        report.docs_warnings.len(),
        report.unmapped_sources.map_or_else(
            || "coverage ratchet unavailable on this revision".into(),
            |count| format!("{count} existing unmapped source path(s)"),
        )
    )];
    lines.extend(
        report
            .problems
            .iter()
            .chain(&report.docs_errors)
            .map(|line| format!("docs check: {line}")),
    );
    lines.extend(
        report
            .docs_warnings
            .iter()
            .map(|line| format!("docs check warning: {line}")),
    );
    lines.extend(stale_citations(root, base, head)?);
    if !report.missing_docs.is_empty() {
        let settings = ["PG_URL", "PG_TOKEN_FILE"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok().map(|value| (key.to_owned(), value)))
            .collect();
        let definitions = definitions(root, base, head, &report.missing_docs)?;
        match keeper::http(&settings) {
            Ok(mut keeper) => {
                let delivery = file_gaps(&mut keeper, definitions);
                lines.extend(
                    delivery
                        .filed
                        .into_iter()
                        .map(|key| format!("docs gap filed: {key}")),
                );
                lines.extend(
                    delivery.refused.into_iter().map(|error| {
                        format!("docs gap delivery failed for {base}..{head}: {error}")
                    }),
                );
            }
            Err(error) => lines.push(format!(
                "docs gap delivery failed for {base}..{head}: {error}"
            )),
        }
    }
    Ok(lines)
}

/// Resolve the commits responsible for each changed path and build stable Keeper definitions.
fn definitions(
    root: &Path,
    base: &str,
    head: &str,
    gaps: &[MissingDocs],
) -> Result<BTreeMap<String, Value>, String> {
    let range = format!("{base}..{head}");
    let range_label = bounded(&range, 160);
    let mut definitions = BTreeMap::new();
    for gap in gaps {
        let history = read(
            root,
            &[
                "--literal-pathspecs",
                "log",
                "--full-history",
                "--format=%H",
                &range,
                "--",
                &gap.path,
            ],
        )?;
        let digest = Sha256::digest(format!(
            "{range}\0{}\0{}\0{}",
            gap.path,
            gap.source,
            gap.docs.join("\0")
        ));
        let hex = format!("{digest:x}");
        let id = format!("LAND-DOCS-{}", &hex[..24]);
        let prefix = format!(
            "Why: Documentation for {} was missing in landed range {range_label}. Touching commits: ",
            bounded(&gap.path, 320),
        );
        let suffix = format!(
            ".\nHow: Update one of the docs mapped by '{}': {}.",
            bounded(&gap.source, 320),
            bounded(&gap.docs.join(", "), 600),
        );
        let budget = KEEPER_DESCRIPTION_CAP - prefix.chars().count() - suffix.chars().count();
        let commits = commit_summary(&history, budget);
        let description = format!("{prefix}{commits}{suffix}");
        definitions.insert(
            format!("plangraph:{id}"),
            json!({
                "project": "plangraph", "id": id, "kind": "task", "priority": 8,
                "title": format!("Update documentation for {}",
                    gap.path.chars().take(160).collect::<String>()),
                "description": description,
                "done_criteria": "At least one of the mapped docs explains the landed change.",
            }),
        );
    }
    Ok(definitions)
}

/// Clip free-form fields using Keeper's character limit.
fn bounded(text: &str, cap: usize) -> String {
    if text.chars().count() <= cap {
        return text.to_owned();
    }
    text.chars()
        .take(cap - 1)
        .chain(std::iter::once('…'))
        .collect()
}

/// Keep complete commit IDs and reserve room for the number of additional commits.
fn commit_summary(history: &str, budget: usize) -> String {
    let commits: Vec<_> = history.split_whitespace().collect();
    let full_size = commits
        .iter()
        .map(|sha| sha.len() + 2)
        .sum::<usize>()
        .saturating_sub(2);
    if full_size <= budget {
        return commits.join(", ");
    }
    let reserve = format!(", plus {} additional commits", commits.len()).len();
    let mut visible = Vec::new();
    let mut used = 0;
    for commit in &commits {
        let bytes = if visible.is_empty() {
            commit.len()
        } else {
            commit.len() + 2
        };
        if used + bytes + reserve > budget {
            break;
        }
        visible.push(*commit);
        used += bytes;
    }
    let additional = commits.len() - visible.len();
    if visible.is_empty() {
        format!("{additional} additional commits")
    } else {
        format!(
            "{}, plus {additional} additional commits",
            visible.join(", ")
        )
    }
}

#[derive(Default)]
struct Delivery {
    filed: Vec<String>,
    refused: Vec<String>,
}

/// Attempt each definition even if Keeper rejects another one in the range.
fn file_gaps(keeper: &mut impl SliceKeeper, definitions: BTreeMap<String, Value>) -> Delivery {
    let mut delivery = Delivery::default();
    for (key, definition) in definitions {
        match file_gap(keeper, &key, definition) {
            Ok(()) => delivery.filed.push(key),
            Err(error) => delivery.refused.push(format!("{key}: {error}")),
        }
    }
    delivery
}

/// Treat a previously created key as delivered so settlement retries do not duplicate tasks.
fn file_gap(keeper: &mut impl SliceKeeper, key: &str, definition: Value) -> Result<(), String> {
    if keeper.show(key)?.is_some() {
        return Ok(());
    }
    if let Err(error) = keeper.create_items(vec![definition]) {
        if keeper.show(key)?.is_none() {
            return Err(error);
        }
    }
    Ok(())
}

/// Identify raw declarations removed from files that still exist in the landed tree.
fn removed_symbols(root: &Path, base: &str, head: &str) -> Result<BTreeSet<String>, String> {
    let changes = read(
        root,
        &[
            "diff",
            "--no-ext-diff",
            "--no-color",
            "--no-renames",
            "--unified=0",
            base,
            head,
            "--",
            "*.rs",
            "*.py",
        ],
    )?;
    let declaration = Regex::new(r"^\s*(?:(?:pub(?:\([^)]*\))?|async|unsafe|const|extern)\s+)*(?:fn|struct|enum|trait|type|const|static|def|class)\s+([A-Za-z_][A-Za-z0-9_]*)").unwrap();
    let mut deleted = BTreeSet::new();
    let mut added = BTreeSet::new();
    let mut path = "";
    for line in changes.lines() {
        if line.starts_with("diff --git ") {
            path = "";
        } else if let Some(file) = line.strip_prefix("+++ b/") {
            path = file;
        } else if line.starts_with("@@") || path.is_empty() {
            continue;
        } else if let Some(sign @ (b'+' | b'-')) = line.as_bytes().first() {
            if let Some(capture) = declaration.captures(&line[1..]) {
                let key = format!("{path}::{}", &capture[1]);
                if *sign == b'-' {
                    deleted.insert(key);
                } else {
                    added.insert(key);
                }
            }
        }
    }
    // A declaration can move within a file or exist in another impl. Read head to distinguish those cases.
    let mut symbols = BTreeSet::new();
    let mut files = BTreeMap::new();
    for key in deleted.difference(&added) {
        let (path, _) = key.rsplit_once("::").expect("qualified symbol");
        if !files.contains_key(path) {
            let text = read(root, &["show", &format!("{head}:{path}")])?;
            let names = text
                .lines()
                .filter_map(|line| {
                    declaration
                        .captures(line)
                        .map(|capture| capture[1].to_owned())
                })
                .collect::<BTreeSet<_>>();
            files.insert(path, names);
        }
        if let Some((_, symbol)) = key.rsplit_once("::") {
            if !files[path].contains(symbol) {
                symbols.insert(key.clone());
            }
        }
    }
    Ok(symbols)
}

/// Scan committed Markdown for references to paths or qualified declarations removed in this range.
fn stale_citations(root: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    let deleted = read(
        root,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--diff-filter=D",
            base,
            head,
            "--",
        ],
    )?;
    let mut removed = removed_symbols(root, base, head)?;
    removed.extend(
        deleted
            .split_terminator('\0')
            .filter(|path| !path.contains(['\n', '\r']))
            .map(str::to_owned),
    );
    if removed.is_empty() {
        return Ok(Vec::new());
    }
    let mut patterns = tempfile::NamedTempFile::new().map_err(|error| error.to_string())?;
    for pattern in &removed {
        writeln!(patterns, "{pattern}").map_err(|error| error.to_string())?;
    }
    let output = pg_worker_core::workspace_resolver::git_command(root)
        .args([
            "--no-replace-objects",
            "grep",
            "--no-color",
            "-I",
            "-n",
            "-z",
            "-F",
            "-f",
        ])
        .arg(patterns.path())
        .args([head, "--", "*.md"])
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.code() == Some(1) {
        return Ok(Vec::new());
    }
    if !output.status.success() {
        return Err(format!(
            "docs citation scan: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    grep_citations(&String::from_utf8_lossy(&output.stdout), head, &removed)
}

/// Decode NUL-delimited headers before finding the text terminator.
fn grep_citations(
    mut output: &str,
    head: &str,
    removed: &BTreeSet<String>,
) -> Result<Vec<String>, String> {
    let mut stale = Vec::new();
    while !output.is_empty() {
        let (document, fields) = output
            .split_once('\0')
            .ok_or("docs citation scan: missing document delimiter")?;
        let (line, fields) = fields
            .split_once('\0')
            .ok_or("docs citation scan: missing line delimiter")?;
        let (text, rest) = fields.split_once(['\0', '\n']).unwrap_or((fields, ""));
        output = rest;
        let document = document
            .strip_prefix(head)
            .and_then(|path| path.strip_prefix(':'))
            .ok_or("docs citation scan: unexpected revision")?;
        let line = line
            .parse::<usize>()
            .map_err(|_| "docs citation scan: invalid line number")?;
        for citation in removed {
            if text.match_indices(citation).any(|(offset, matched)| {
                let embedded = |c: char| c.is_alphanumeric() || "/_-.%".contains(c);
                !text[..offset].ends_with(embedded)
                    && !text[offset + matched.len()..].starts_with(embedded)
            }) {
                stale.push(format!("{document}:{line}: stale reference to {citation}"));
            }
        }
    }
    Ok(stale)
}

#[cfg(test)]
#[path = "docs_audit_tests.rs"]
mod tests;
