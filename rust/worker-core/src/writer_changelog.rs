//! Changelog entries, release ledger edits, and writer status notes.
use crate::changelog_docs::{diff, git, merge_base, path_list, text_lines, Report};
use crate::writer_docs_map::is_policy_path;
use regex::Regex;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

fn is_doc_path(path: &str) -> bool {
    let path = path.replace('\\', "/");
    path.ends_with(".md")
        || path == "docs"
        || path.starts_with("docs/")
        || path == "LICENSE"
        || is_policy_path(&path)
}

fn entries(text: &str) -> HashMap<String, usize> {
    let mut found = HashMap::new();
    for raw in text_lines(text) {
        let line = raw.trim();
        if !line.is_empty() && !line.starts_with('#') {
            *found.entry(line.to_owned()).or_default() += 1;
        }
    }
    found
}

/// Read an existing changelog fragment or ledger as committed at one revision.
fn committed_text(root: &Path, rev: &str, path: &str) -> Result<Option<String>, String> {
    let listed = git(root, &["ls-tree", "-z", "--name-only", rev, "--", path])?;
    if listed.split_terminator('\0').any(|listed| listed == path) {
        git(root, &["show", &format!("{rev}:{path}")]).map(Some)
    } else {
        Ok(None)
    }
}

/// Check whether a fragment gained a non-heading entry compared with the merge base.
fn entry_added(root: &Path, base: &str, head: &str, path: &str) -> Result<bool, String> {
    let Some(after) = committed_text(root, head, path)? else {
        return Ok(false);
    };
    let before = entries(&committed_text(root, base, path)?.unwrap_or_default());
    Ok(entries(&after)
        .iter()
        .any(|(line, count)| *count > before.get(line).copied().unwrap_or_default()))
}

fn changelog_lines(root: &Path, rev: &str) -> Result<HashMap<String, usize>, String> {
    let Some(text) = committed_text(root, rev, "CHANGELOG.md")? else {
        return Ok(HashMap::new());
    };
    let mut found = HashMap::new();
    for line in text.split('\n') {
        *found.entry(line.to_owned()).or_default() += 1;
    }
    Ok(found)
}

fn changelog_edited(root: &Path, sha: &str) -> Result<bool, String> {
    let changed = git(
        root,
        &[
            "diff-tree",
            "--root",
            "--no-commit-id",
            "--name-only",
            "-r",
            "-m",
            "--no-renames",
            sha,
            "--",
            "CHANGELOG.md",
        ],
    )?;
    if changed.trim().is_empty() {
        return Ok(false);
    }
    let ancestry = git(root, &["rev-list", "--parents", "-n", "1", sha])?;
    let parents: Vec<_> = ancestry.split_whitespace().skip(1).collect();
    if parents.len() < 2 {
        return Ok(true);
    }
    let mut args = vec!["merge-base", "--octopus"];
    args.extend(&parents);
    let base = changelog_lines(root, git(root, &args)?.trim())?;
    let inherited = parents
        .iter()
        .map(|p| changelog_lines(root, p))
        .collect::<Result<Vec<_>, _>>()?;
    let merged = changelog_lines(root, sha)?;
    let keys: HashSet<_> = base
        .keys()
        .chain(merged.keys())
        .chain(inherited.iter().flat_map(|p| p.keys()))
        .collect();
    for key in keys {
        let baseline = base.get(key).copied().unwrap_or_default();
        let counts: Vec<_> = inherited
            .iter()
            .map(|p| p.get(key).copied().unwrap_or_default())
            .collect();
        let added: Vec<_> = counts.iter().map(|n| n.saturating_sub(baseline)).collect();
        // Permit parent deletions from the base and coalesced or combined
        // additions, but reject lost additions and newly invented lines.
        let lower = baseline.min(*counts.iter().min().unwrap()) + added.iter().max().unwrap();
        let upper = baseline.min(*counts.iter().max().unwrap()) + added.iter().sum::<usize>();
        let count = merged.get(key).copied().unwrap_or_default();
        if !(lower..=upper).contains(&count) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Identify the maximal trailing run of paragraphs made of trailer-shaped lines.
fn trailers(message: &str) -> Vec<&str> {
    let shape = Regex::new(r"^[A-Za-z][A-Za-z0-9-]*: \S").unwrap();
    let mut all = Vec::new();
    let mut paragraph = Vec::new();
    for line in text_lines(message).chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if !paragraph.is_empty() {
                all.push(std::mem::take(&mut paragraph));
            }
        } else {
            paragraph.push(line);
        }
    }
    let count = all
        .iter()
        .rev()
        .take_while(|p| p.iter().all(|line| shape.is_match(line)))
        .count();
    all.drain(all.len() - count..).flatten().collect()
}

/// Read the message as authored so blank-separated attribution retains policy trailers.
fn message(root: &Path, sha: &str) -> Result<String, String> {
    git(root, &["log", "-1", "--format=%B", sha])
}

/// Apply the release requirement, including ledger edits introduced by a merge resolution.
fn check_release_edits(root: &Path, range: &str, report: &mut Report) -> Result<(), String> {
    let release = Regex::new(r"(?i)^Release:[ \t]*\S.*$").unwrap();
    for sha in git(root, &["rev-list", range])?.split_whitespace() {
        if changelog_edited(root, sha)?
            && !trailers(&message(root, sha)?)
                .iter()
                .any(|line| release.is_match(line))
        {
            report.problems.push(format!(
                "commit {} edits CHANGELOG.md outside a release; write changelog.d/<ITEM>.md or use a nonempty Release: trailer",
                &sha[..8],
            ));
        }
    }
    Ok(())
}

/// Recognize discarded writer status notes regardless of their location or quoting.
fn status_note(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|name| name.starts_with("STATUS-") && name.ends_with(".txt"))
}

/// Enforce release and changelog entries on the writer's committed range.
pub(crate) fn check(root: &Path, base: &str, head: &str) -> Result<(), String> {
    let base = merge_base(root, base, head)?;
    let changed = diff(root, &base, head, false)?;
    let added = diff(root, &base, head, true)?;
    let mut report = Report::default();
    evaluate(root, &base, head, &changed, &added, &mut report)?;
    if report.problems.is_empty() {
        Ok(())
    } else {
        Err(report.problems.join("; "))
    }
}

/// Collect changelog results while preserving all violations and individual skip reasons.
pub(super) fn evaluate(
    root: &Path,
    base: &str,
    head: &str,
    changed: &[String],
    added: &[String],
    report: &mut Report,
) -> Result<(), String> {
    let range = format!("{base}..{head}");
    for path in added.iter().filter(|path| status_note(path)) {
        report
            .problems
            .push(format!("writer status file must not be committed: {path}"));
    }
    check_release_edits(root, &range, report)?;
    let commits = git(root, &["rev-list", "--no-merges", "--reverse", &range])?;
    let skip = Regex::new(r"(?i)^\s*changelog\s*:\s*skip(?:\s*\((.*?)\))?\s*$").unwrap();
    let mut uncovered = Vec::new();
    for sha in commits.split_whitespace() {
        let inspect =
            |args: &[&str]| git(root, args).map_err(|err| format!("{err} (commit {})", &sha[..8]));
        let paths = [
            "diff-tree",
            "--root",
            "--no-commit-id",
            "--name-only",
            "-r",
            "--no-renames",
            "-z",
        ];
        let mut added = paths.to_vec();
        added.extend(["--diff-filter=A", sha]);
        for path in path_list(&inspect(&added)?)
            .iter()
            .filter(|path| status_note(path))
        {
            report.problems.push(format!(
                "commit {}: writer status file must not be committed: {path}",
                &sha[..8]
            ));
        }
        let mut any = paths.to_vec();
        any.push(sha);
        if path_list(&inspect(&any)?)
            .iter()
            .all(|path| is_doc_path(path))
        {
            continue;
        }
        let message = message(root, sha).map_err(|err| format!("{err} (commit {})", &sha[..8]))?;
        let mut reason = None;
        for capture in trailers(&message)
            .into_iter()
            .filter_map(|line| skip.captures(line))
        {
            match capture
                .get(1)
                .filter(|text| !text.as_str().trim().is_empty())
            {
                Some(text) => {
                    reason.get_or_insert(text.as_str().trim());
                }
                None => report.problems.push(format!(
                    "commit {} has 'Changelog: skip' trailer with empty reason",
                    &sha[..8]
                )),
            }
        }
        if let Some(reason) = reason {
            report
                .notes
                .push(format!("changelog: skip used by {} ({reason})", &sha[..8]));
        } else {
            uncovered.push(&sha[..8]);
        }
    }
    let mut fragment = false;
    for path in changed.iter().filter(|path| {
        path.strip_prefix("changelog.d/").is_some_and(|name| {
            !name.contains('/') && name.ends_with(".md") && !name.eq_ignore_ascii_case("readme.md")
        })
    }) {
        if entry_added(root, base, head, path)? {
            fragment = true;
            break;
        }
    }
    let non_docs = changed.iter().any(|path| !is_doc_path(path));
    report.changelog = if fragment {
        "yes"
    } else if non_docs && !report.notes.is_empty() && uncovered.is_empty() {
        "skip"
    } else {
        "no"
    };
    if non_docs && report.changelog == "no" {
        let mut problem = "non-doc change requires an entry in changelog.d/<ITEM>.md, or a 'Changelog: skip (<reason>)' trailer on every such commit".to_owned();
        if !uncovered.is_empty() {
            problem.push_str(&format!(
                " (commits without their own skip: {})",
                uncovered.join(", ")
            ));
        }
        report.problems.push(problem);
    }
    Ok(())
}
