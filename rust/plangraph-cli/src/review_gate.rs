//! Review gate of the alpha -> beta step (owner 2026-12-15): a head may enter beta only when a
//! passing review approval of `plangraph review` exists for it, or for a reviewed ancestor whose
//! approval names the base it was reviewed against, with enough distinct reviewer families outside
//! the writer families; the commits after that reviewed head that are not on the current base and
//! are not merges form a small fix tail, so merging main after the review needs no new review.
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const USAGE: &str =
    "usage: plangraph review --gate --repo <path> --head <sha> [--base origin/main] \
[--families 2] [--max-fix-lines 300] [--post-status <owner/repo>]";

/// The reviewed ancestor a head passes on.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Pass {
    pub reviewed: String,
    pub families: BTreeSet<String>,
    pub fix_lines: u64,
}

struct Options {
    repo: PathBuf,
    head: String,
    base: String,
    families: usize,
    max_fix_lines: u64,
    post_status: Option<String>,
}

fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|error| format!("git {}: {error}", args.join(" ")))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn is_ancestor(repo: &Path, ancestor: &str, head: &str) -> bool {
    git(repo, &["merge-base", "--is-ancestor", ancestor, head]).is_ok()
}

/// Reviewer families of a passing approval of exactly `head`: seats with verdict PASS whose
/// family is known and not a writer family. None when the approval is not a PASS of `head`.
pub(crate) fn approval_families(text: &str, head: &str) -> Option<BTreeSet<String>> {
    let field = |prefix: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(prefix).map(str::trim))
    };
    if field("HEAD:")? != head || field("VERDICT:")? != "PASS" {
        return None;
    }
    let writers: BTreeSet<&str> = field("WRITER_FAMILIES:")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|family| !family.is_empty())
        .collect();
    let value = |line: &str, key: &str| {
        line.split_whitespace()
            .find_map(|word| word.strip_prefix(key).map(str::to_owned))
    };
    Some(
        text.lines()
            .filter(|line| line.starts_with("SEAT "))
            .filter(|line| value(line, "verdict=").as_deref() == Some("PASS"))
            .filter_map(|line| value(line, "family="))
            .filter(|family| family != "unknown" && !writers.contains(family.as_str()))
            .collect(),
    )
}

/// Changed lines of the non-merge commits in `reviewed..head` that are not on `base`.
fn fix_lines(repo: &Path, reviewed: &str, head: &str, base: &str) -> Result<u64, String> {
    let range = format!("{reviewed}..{head}");
    let numstat = git(
        repo,
        &[
            "log",
            "--no-merges",
            "--format=",
            "--numstat",
            &range,
            "--not",
            base,
        ],
    )?;
    Ok(numstat
        .lines()
        .filter_map(|line| {
            let mut cols = line.split('\t');
            let added = cols.next()?.parse::<u64>().unwrap_or(0);
            let deleted = cols.next()?.parse::<u64>().unwrap_or(0);
            Some(added + deleted)
        })
        .sum())
}

fn approvals_dir(repo: &Path) -> Result<PathBuf, String> {
    let common = PathBuf::from(git(repo, &["rev-parse", "--git-common-dir"])?);
    let common = if common.is_absolute() {
        common
    } else {
        repo.join(common)
    };
    Ok(common.join("reviews"))
}

/// Find the reviewed ancestor that lets `head` pass, or say why none does.
pub(crate) fn check(
    repo: &Path,
    head: &str,
    base: &str,
    min_families: usize,
    max_fix_lines: u64,
) -> Result<Pass, String> {
    let head = git(
        repo,
        &["rev-parse", "--verify", &format!("{head}^{{commit}}")],
    )?;
    let base = git(
        repo,
        &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
    )?;
    let dir = approvals_dir(repo)?;
    let mut best: Option<Pass> = None;
    let mut refusals = Vec::new();
    for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(reviewed) = name
            .strip_prefix("approval-")
            .and_then(|rest| rest.strip_suffix(".txt"))
        else {
            continue;
        };
        if !is_ancestor(repo, reviewed, &head) {
            continue;
        }
        let text = fs::read_to_string(entry.path()).unwrap_or_default();
        let reviewed_base = text
            .lines()
            .find_map(|line| line.strip_prefix("BASE:").map(str::trim))
            .unwrap_or_default();
        if reviewed_base.is_empty() || !is_ancestor(repo, reviewed_base, reviewed) {
            refusals.push(format!(
                "{reviewed}: approval names no base the reviewed head contains"
            ));
            continue;
        }
        let Some(families) = approval_families(&text, reviewed) else {
            refusals.push(format!("{reviewed}: approval is not a PASS of that head"));
            continue;
        };
        if families.len() < min_families {
            refusals.push(format!(
                "{reviewed}: {} reviewer families ({}), {min_families} required",
                families.len(),
                families.iter().cloned().collect::<Vec<_>>().join(",")
            ));
            continue;
        }
        let lines = fix_lines(repo, reviewed, &head, &base)?;
        if lines > max_fix_lines {
            refusals.push(format!(
                "{reviewed}: fix tail of {lines} changed lines after the review, at most {max_fix_lines}"
            ));
            continue;
        }
        let pass = Pass {
            reviewed: reviewed.to_owned(),
            families,
            fix_lines: lines,
        };
        if best.as_ref().is_none_or(|b| pass.fix_lines < b.fix_lines) {
            best = Some(pass);
        }
    }
    best.ok_or_else(|| {
        if refusals.is_empty() {
            format!(
                "no passing review approval of {head} or of an ancestor in {}: run plangraph review on the whole range first",
                dir.display()
            )
        } else {
            refusals.join("; ")
        }
    })
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        repo: PathBuf::from("."),
        head: String::new(),
        base: "origin/main".into(),
        families: 2,
        max_fix_lines: 300,
        post_status: None,
    };
    let mut rest = args;
    while let [flag, value, tail @ ..] = rest {
        match flag.as_str() {
            "--repo" => options.repo = PathBuf::from(value),
            "--head" => options.head = value.clone(),
            "--base" => options.base = value.clone(),
            "--families" => {
                options.families = value.parse().map_err(|_| "--families takes a number")?
            }
            "--max-fix-lines" => {
                options.max_fix_lines = value
                    .parse()
                    .map_err(|_| "--max-fix-lines takes a number")?
            }
            "--post-status" => options.post_status = Some(value.clone()),
            _ => return Err(format!("unknown review gate option {flag}\n{USAGE}")),
        }
        rest = tail;
    }
    if !rest.is_empty() || options.head.is_empty() {
        return Err(USAGE.into());
    }
    Ok(options)
}

fn post_status(repo_slug: &str, head: &str, state: &str, description: &str) -> Result<(), String> {
    let description: String = description.chars().take(140).collect();
    let out = Command::new("gh")
        .args([
            "api",
            &format!("repos/{repo_slug}/statuses/{head}"),
            "-f",
            &format!("state={state}"),
            "-f",
            "context=review-gate",
            "-f",
            &format!("description={description}"),
        ])
        .output()
        .map_err(|error| format!("gh api: {error}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "gh api statuses: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// `plangraph review --gate`: exit 0 when the head passes, 1 when it is refused, 2 on usage or git errors.
pub(super) fn run(args: &[String]) -> i32 {
    let options = match parse(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("plangraph review: {error}");
            return 2;
        }
    };
    let result = check(
        &options.repo,
        &options.head,
        &options.base,
        options.families,
        options.max_fix_lines,
    );
    let head = git(&options.repo, &["rev-parse", &options.head]).unwrap_or(options.head.clone());
    let (code, state, line) = match &result {
        Ok(pass) => (
            0,
            "success",
            format!(
                "reviewed {} by {} (fix tail {} lines)",
                &pass.reviewed[..pass.reviewed.len().min(12)],
                pass.families.iter().cloned().collect::<Vec<_>>().join(","),
                pass.fix_lines
            ),
        ),
        Err(reason) => (1, "failure", reason.clone()),
    };
    println!(
        "REVIEW-GATE head={head} verdict={} {line}",
        if code == 0 { "PASS" } else { "REFUSED" }
    );
    if let Some(slug) = &options.post_status {
        if let Err(error) = post_status(slug, &head, state, &line) {
            eprintln!("plangraph review: {error}");
            return 2;
        }
    }
    code
}

#[cfg(test)]
#[path = "review_gate_tests.rs"]
mod tests;
