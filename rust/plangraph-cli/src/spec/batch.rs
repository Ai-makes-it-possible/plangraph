//! Read-only evidence for the whole proposed spec batch.
use crate::ci_watch::{github::Github, open_heads};
use pg_worker_core::workspace_resolver::git_command;
use serde_json::Value;
use std::{collections::BTreeSet, path::Path, time::Duration};

/// Return one exact collision path for each valid Plangraph item.
fn paths(keys: &[String]) -> Result<BTreeSet<String>, String> {
    keys.iter()
        .map(|key| {
            let id = if key.contains(':') {
                let (project, id) = super::key_parts(key)?;
                if project != "plangraph" {
                    return Err("expected a Plangraph key".into());
                }
                id
            } else {
                if !super::safe_stem(key) {
                    return Err("item key cannot name a spec set".into());
                }
                key
            };
            Ok(format!("docs/specs/{id}.md"))
        })
        .collect()
}

/// Verify the pinned tree and find exact entries in one literal path lookup.
fn main_matches(paths: &BTreeSet<String>) -> Result<Vec<String>, String> {
    let git = |args: &[&str]| {
        let out = pg_worker_core::host_command::capture(
            git_command(Path::new("."))
                .arg("--no-replace-objects")
                .args(args),
            Duration::from_secs(15),
        )
        .ok()
        .filter(|out| out.status.success())?;
        String::from_utf8(out.stdout).ok()
    };
    let tree = git(&["rev-parse", "--verify", "refs/remotes/origin/main^{tree}"])
        .filter(|tree| super::full_sha(tree.trim()))
        .ok_or("origin/main ref or tree unavailable")?;
    let mut args = vec![
        "ls-tree",
        "--full-tree",
        "--name-only",
        "-z",
        tree.trim(),
        "--",
    ];
    args.extend(paths.iter().map(String::as_str));
    let entries = git(&args).ok_or("origin/main tree listing unavailable")?;
    Ok(entries
        .split_terminator('\0')
        .filter(|path| paths.contains(*path))
        .map(|path| format!("{path} exists on origin/main"))
        .collect())
}

/// Collect open-PR collisions and require complete file evidence for every clear path.
fn open_matches(gh: &mut impl Github, paths: &BTreeSet<String>) -> Result<Vec<String>, String> {
    let pulls = gh
        .pages("pulls?state=open&per_page=100", None)
        .map_err(|_| "open pull requests unavailable")?;
    let mut seen = BTreeSet::new();
    let mut conflicts = BTreeSet::new();
    let mut unavailable = Vec::new();
    for pull in pulls {
        let number = pull["number"]
            .as_u64()
            .filter(|number| *number > 0 && seen.insert(*number))
            .ok_or("open pull requests list is inconsistent")?;
        if let Err(stage) = pull_files(gh, number, &pull, paths, &mut conflicts) {
            unavailable.push(format!("PR #{number} {stage}"));
        }
    }
    if !unavailable.is_empty() {
        let mut diagnostics: Vec<_> = conflicts.into_iter().collect();
        diagnostics.extend(unavailable);
        return Err(diagnostics.join("\nspec: "));
    }
    Ok(conflicts.into_iter().collect())
}

/// Match filenames including rename sources, and verify the API file count.
fn pull_files(
    gh: &mut impl Github,
    number: u64,
    listed: &Value,
    paths: &BTreeSet<String>,
    conflicts: &mut BTreeSet<String>,
) -> Result<(), &'static str> {
    let files = gh
        .pages(&format!("pulls/{number}/files?per_page=100"), None)
        .map_err(|_| "file list unavailable")?;
    let mut seen = BTreeSet::new();
    for file in &files {
        let name = file["filename"]
            .as_str()
            .filter(|path| !path.is_empty() && seen.insert(*path))
            .ok_or("file list is inconsistent")?;
        let previous = file
            .get("previous_filename")
            .and_then(serde_json::Value::as_str);
        if (file["status"] == "renamed" || file.get("previous_filename").is_some())
            && previous.is_none_or(str::is_empty)
        {
            return Err("rename source unavailable");
        }
        for path in std::iter::once(name).chain(previous) {
            if paths.contains(path) {
                conflicts.insert(format!("{path} is touched by open PR #{number}"));
            }
        }
    }
    let detail = gh
        .value(&format!("pulls/{number}"))
        .map_err(|_| "file count unavailable")?;
    let count = detail["changed_files"]
        .as_u64()
        .ok_or("file count unavailable")?;
    let state = detail["state"].as_str().ok_or("detail state unavailable")?;
    if state != "open" {
        return Err("changed during file observation");
    }
    for part in ["head", "base"] {
        let before = listed[part]["sha"]
            .as_str()
            .filter(|sha| super::full_sha(sha))
            .ok_or("listed revision unavailable")?;
        let after = detail[part]["sha"]
            .as_str()
            .filter(|sha| super::full_sha(sha))
            .ok_or("detail revision unavailable")?;
        if before != after {
            return Err("changed during file observation");
        }
    }
    if count >= 3000 || count != files.len() as u64 {
        return Err("file list is capped or inconsistent");
    }
    Ok(())
}

/// Refuse the whole batch on any collision or missing evidence.
pub(super) fn check(keys: &[String]) -> Result<Value, String> {
    let paths = paths(keys)?;
    let conflicts = main_matches(&paths)?;
    if !conflicts.is_empty() {
        return Err(conflicts.join("\nspec: "));
    }
    let mut gh = open_heads::github().map_err(|_| "origin repository unavailable")?;
    let conflicts = open_matches(&mut gh, &paths)?;
    if !conflicts.is_empty() {
        return Err(conflicts.join("\nspec: "));
    }
    Ok(serde_json::json!({"decision":"clear", "paths":paths}))
}
