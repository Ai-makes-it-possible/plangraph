//! A removed Python test case needs a parity row in the commit that removes it.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

mod inventory;
mod repo;
mod table;
use inventory::{cases, holds, Cases, Inherited, Inventory};
use repo::{collected, protected, Repo};
use table::Row;

/// A base carrying this file holds its range to the parity rule.
const MARKER: &str = "rust/pg-policy/src/python_ports/test_removal.rs";
const TABLES: &str = "docs/test-parity/";

type Key = (String, String, String);
/// The removals one commit owns, each with what else must be said about it.
type Removed = BTreeMap<Key, BTreeSet<String>>;

/// The revisions one comparison is made against.
struct Comparison<'a> {
    old: &'a str,
    new: &'a str,
    /// A case must exist here to be protected.
    base: &'a str,
    /// A case must be absent here to count as removed.
    end: &'a str,
}

/// Add the cases that `old` collects and `new` does not.
fn compare(
    repo: &Repo<'_>,
    revs: &Comparison<'_>,
    only: &dyn Fn(&str) -> bool,
    removed: &mut Removed,
    diagnostics: &mut BTreeSet<String>,
) -> Result<(), String> {
    for (old_path, new_path) in repo.changes(revs.old, revs.new)? {
        if !protected(&old_path) || !only(&old_path) {
            continue;
        }
        let kept = new_path
            .as_deref()
            .filter(|new| protected(new) && (collected(new) || !collected(&old_path)));
        let Some(old) = repo.inventory(revs.old, &old_path)? else {
            continue;
        };
        let new = match kept {
            Some(path) => repo.inventory(revs.new, path)?,
            None => None,
        };
        let base_path = match repo.file(revs.base, &old_path)? {
            Some(_) => old_path.clone(),
            None => repo.renamed(revs.old, revs.base, &old_path)?,
        };
        let end_path = repo.renamed(revs.new, revs.end, kept.unwrap_or(&old_path))?;
        let Some(base) = repo.inventory(revs.base, &base_path)? else {
            continue;
        };
        let end = repo.inventory(revs.end, &end_path)?;
        if old_path.ends_with("conftest.py")
            && !old.provides.source.is_empty()
            && new
                .as_ref()
                .is_none_or(|n| n.provides.source != old.provides.source)
        {
            diagnostics.insert(format!(
                "FAIL {}: {old_path}: parametrization changed and its cases cannot be enumerated",
                revs.new
            ));
        }
        for (name, listed) in &old.tests {
            let Some(landed) = base.tests.get(name) else {
                continue;
            };
            let now = new.as_ref().and_then(|n| n.tests.get(name));
            let last = end.as_ref().and_then(|n| n.tests.get(name));
            let unlisted = |diagnostics: &mut BTreeSet<String>| {
                diagnostics.insert(format!(
                    "FAIL {}: {old_path}::{name}: cases cannot be enumerated, so their deletion is refused",
                    revs.new
                ));
            };
            let axes = match listed {
                Cases::Static(axes) => axes,
                Cases::Opaque(before) => {
                    let same = |other: Option<&Cases>| matches!(other, Some(Cases::Opaque(after)) if after == before);
                    if !same(now) && !same(last) {
                        unlisted(diagnostics);
                    }
                    continue;
                }
            };
            let listed = cases(axes)
                .map_err(|error| format!("{old_path}::{name}: {error}; cannot be enumerated"))?;
            for case in listed {
                let protected = matches!(landed, Cases::Opaque(_)) || holds(Some(landed), &case);
                if protected && !holds(now, &case) && !holds(last, &case) {
                    removed
                        .entry((old_path.clone(), name.clone(), case.key.clone()))
                        .or_default()
                        .insert(case.identity());
                }
            }
        }
    }
    Ok(())
}

/// Attribute removals to one commit, replaying a merge to leave inherited deletions alone.
fn removals(
    repo: &Repo<'_>,
    commit: &str,
    parents: &[&str],
    range: (&str, &str, &str),
    diagnostics: &mut BTreeSet<String>,
) -> Result<Removed, String> {
    let (base, head, first_parents) = range;
    let mut removed = Removed::new();
    if let [parent] = parents {
        let revs = Comparison {
            old: parent,
            new: commit,
            base,
            end: head,
        };
        compare(repo, &revs, &|_| true, &mut removed, diagnostics)?;
        return Ok(removed);
    }
    let landing = repo.text(&["rev-list", "--first-parent", base])?;
    let sync = parents.len() == 2
        && !first_parents.lines().any(|sha| sha == commit)
        && landing.lines().any(|sha| sha == parents[1]);
    let mut conflicts: Option<BTreeSet<String>> = None;
    if let [left, right] = parents {
        let output = std::process::Command::new("git")
            .current_dir(repo.0)
            .args([
                "merge-tree",
                "--write-tree",
                "--name-only",
                "--no-messages",
                "-z",
            ])
            .args([left, right])
            .output()
            .map_err(|error| format!("merge-tree: {error}"))?;
        if !matches!(output.status.code(), Some(0 | 1)) {
            return Err(format!("merge-tree failed for {commit}"));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut fields = text.split('\0');
        let tree = fields.next().unwrap_or_default();
        let listed: BTreeSet<String> = match output.status.code() {
            Some(1) => fields
                .take_while(|f| !f.is_empty())
                .map(str::to_owned)
                .collect(),
            _ => BTreeSet::new(),
        };
        let revs = Comparison {
            old: tree,
            new: commit,
            base: if sync { base } else { tree },
            end: commit,
        };
        compare(
            repo,
            &revs,
            &|p| !listed.contains(p),
            &mut removed,
            diagnostics,
        )?;
        conflicts = Some(listed);
    }
    for parent in parents {
        let revs = Comparison {
            old: parent,
            new: commit,
            base: if sync { base } else { parent },
            end: commit,
        };
        let only = |path: &str| conflicts.as_ref().is_none_or(|c| c.contains(path));
        compare(repo, &revs, &only, &mut removed, diagnostics)?;
    }
    Ok(removed)
}

/// Require one surviving row with a resolving target for every removal, and no stray row.
fn require_rows(
    repo: &Repo<'_>,
    commit: &str,
    parents: &[&str],
    removed: &Removed,
    end: (&str, &[Row]),
    diagnostics: &mut BTreeSet<String>,
) -> Result<(), String> {
    let mut old_lines = BTreeSet::new();
    let mut old_keys = BTreeSet::new();
    for parent in parents {
        for row in repo.rows(parent)? {
            old_keys.insert(row.key());
            old_lines.insert(row.line);
        }
    }
    let mut new_rows: BTreeMap<Key, Vec<Row>> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for row in repo.rows(commit)? {
        if !seen.insert(row.key()) && !old_lines.contains(&row.line) {
            let (path, test, case) = row.key();
            diagnostics.insert(format!(
                "FAIL {commit}: {path}::{test}[{case}]: duplicate parity row"
            ));
        }
        if !old_lines.contains(&row.line) {
            new_rows.entry(row.key()).or_default().push(row);
        }
    }
    let (head, head_rows) = end;
    for (key, origins) in removed {
        let (path, test, case) = key;
        let at = format!("FAIL {commit}: {path}::{test}[{case}]");
        let row = match new_rows.get(key).map(Vec::as_slice) {
            Some([row]) if origins.len() == 1 => row,
            Some(_) => {
                diagnostics.insert(format!("{at}: duplicate or ambiguous parity rows"));
                continue;
            }
            None => {
                diagnostics.insert(format!(
                    "{at}: deleted Python test case has no parity row in {TABLES}<ITEM>.tsv"
                ));
                continue;
            }
        };
        if !head_rows.iter().any(|other| other.line == row.line) {
            diagnostics.insert(format!("{at}: its parity row does not survive in the head"));
        }
        for rev in [commit, head] {
            if let Err(error) = repo.target(rev, row) {
                diagnostics.insert(format!("{at}: {error}"));
            }
        }
    }
    for (key, rows) in &new_rows {
        if removed.contains_key(key) {
            continue;
        }
        let (path, test, case) = key;
        let at = format!("FAIL {commit}: {path}::{test}[{case}]");
        if !old_keys.contains(key) {
            diagnostics.insert(format!("{at}: its row matches no case this commit removes"));
        } else {
            for row in rows {
                if let Err(error) = repo.target(commit, row) {
                    diagnostics.insert(format!("{at}: {error}"));
                }
            }
        }
    }
    Ok(())
}

/// Return every parity refusal in `base..head` of the repository at `root`.
pub fn check(root: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    let repo = Repo(root);
    let range = format!("{base}..{head}");
    if repo.file(base, MARKER)?.is_none() {
        return Ok(Vec::new());
    }
    let first_parents = repo.text(&["rev-list", "--first-parent", &range])?;
    let head_rows = repo.rows(head)?;
    let mut diagnostics = BTreeSet::new();
    for line in repo
        .text(&["log", "--no-notes", "--format=%H %P", &range, "--"])?
        .lines()
    {
        let mut parts = line.split_whitespace();
        let commit = parts.next().ok_or("missing revision")?;
        let parents: Vec<_> = parts.collect();
        if parents.is_empty() {
            continue;
        }
        let ends = (base, head, first_parents.as_str());
        let removed = removals(&repo, commit, &parents, ends, &mut diagnostics)?;
        require_rows(
            &repo,
            commit,
            &parents,
            &removed,
            (head, &head_rows),
            &mut diagnostics,
        )?;
    }
    Ok(diagnostics.into_iter().collect())
}
