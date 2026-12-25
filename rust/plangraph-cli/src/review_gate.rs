//! Review gate of the alpha -> beta step (owner 2026-12-15): a head may enter beta only when a
//! passing review approval of `plangraph review` exists for it, or for a reviewed ancestor whose
//! approval names the base it was reviewed against, with enough distinct reviewer families outside
//! the writer families. The fix tail counts changes outside the current base, including changes
//! introduced while resolving a merge.
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const USAGE: &str =
    "usage: plangraph review --gate --repo <path> --head <sha> [--base origin/main] \
[--families 2] [--max-fix-lines 300] [--post-status <owner/repo>]";

const MAX_FIX_LINES: u64 = 300;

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

#[derive(Debug)]
enum GateError {
    Refused(String),
    Git { code: Option<i32>, reason: String },
}

impl std::fmt::Display for GateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(reason) | Self::Git { reason, .. } => f.write_str(reason),
        }
    }
}

/// Read Git output and keep its exit code so predicate calls can distinguish an absent result.
fn git(repo: &Path, args: &[&str]) -> Result<String, GateError> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|error| GateError::Git {
            code: None,
            reason: format!("git {}: {error}", args.join(" ")),
        })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(GateError::Git {
            code: out.status.code(),
            reason: format!("git {}: {} {}", args.join(" "), out.status, stderr.trim()),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Interpret exit 1 for Git queries that use it to indicate a missing match.
fn git_match(result: Result<String, GateError>) -> Result<Option<String>, GateError> {
    match result {
        Err(GateError::Git { code: Some(1), .. }) => Ok(None),
        other => other.map(Some),
    }
}

/// Resolve a revision to a commit, allowing callers to distinguish a missing revision.
fn resolve_commit(repo: &Path, rev: &str) -> Result<String, GateError> {
    git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ],
    )
}

/// Ask Git whether one resolved commit is reachable from another.
fn is_ancestor(repo: &Path, ancestor: &str, head: &str) -> Result<bool, GateError> {
    Ok(git_match(git(repo, &["merge-base", "--is-ancestor", ancestor, head]))?.is_some())
}

/// Count changes outside current base history, using the automatic remerge as the merge baseline.
fn fix_lines(repo: &Path, reviewed: &str, head: &str, base: &str) -> Result<u64, GateError> {
    let range = format!("{reviewed}..{head}");
    let numstat = git(
        repo,
        &[
            "log",
            "--diff-merges=remerge",
            "--format=parents:%P",
            "--raw",
            "--numstat",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            &range,
            "--not",
            base,
        ],
    )?;
    let mut lines = 0u64;
    for line in numstat.lines().filter(|line| !line.is_empty()) {
        if let Some(parents) = line.strip_prefix("parents:") {
            if parents.split_whitespace().count() > 2 {
                return Err(GateError::Refused(
                    "fix tail contains a merge with more than two parents".into(),
                ));
            }
        } else if let Some(raw) = line.strip_prefix(':') {
            if raw.split_whitespace().take(2).any(|mode| mode == "160000") {
                return Err(GateError::Refused(
                    "fix tail contains submodule changes".into(),
                ));
            }
        } else {
            let mut counts = line.splitn(3, '\t').map(str::parse::<u64>);
            let (Some(Ok(added)), Some(Ok(deleted)), Some(_)) =
                (counts.next(), counts.next(), counts.next())
            else {
                return Err(GateError::Refused(
                    "fix tail contains binary or uncountable changes".into(),
                ));
            };
            lines = lines.saturating_add(added).saturating_add(deleted);
        }
    }
    Ok(lines)
}

fn approvals_dir(repo: &Path) -> Result<PathBuf, GateError> {
    let common = PathBuf::from(git(repo, &["rev-parse", "--git-common-dir"])?);
    let common = if common.is_absolute() {
        common
    } else {
        repo.join(common)
    };
    Ok(common.join("reviews"))
}

/// Check whether both bases yield the same unique, nonempty review range.
fn covers_current_range(
    repo: &Path,
    approval_base: &str,
    reviewed: &str,
    base: &str,
) -> Result<bool, GateError> {
    if !is_ancestor(repo, approval_base, base)? {
        return Ok(false);
    }
    let fork = |base| git_match(git(repo, &["merge-base", "--all", base, reviewed]));
    let expected = fork(base)?;
    Ok(expected == fork(approval_base)?
        && expected.is_some_and(|fork| !fork.contains('\n') && fork != reviewed))
}

/// The base an approval says it was reviewed against, empty when it names none.
fn approval_base(text: &str) -> &str {
    text.lines()
        .find_map(|line| line.strip_prefix("BASE:").map(str::trim))
        .unwrap_or_default()
}

/// The reviewer families outside its writers of the joined split approval of exactly `head`, when
/// that approval covers the whole range against `base`. An ordinary approval records only the
/// declared leg of each seat, so it yields none: the run records of its seats vote.
pub(crate) fn exact_families(repo: &Path, head: &str, base: &str) -> Option<BTreeSet<String>> {
    let base = resolve_commit(repo, base).ok()?;
    let path = approvals_dir(repo)
        .ok()?
        .join(format!("approval-{head}.txt"));
    let text = fs::read_to_string(&path).ok()?;
    if text.lines().any(|line| line.starts_with("SEAT ")) {
        return None;
    }
    let reviewed_base = approval_base(&text);
    (resolve_commit(repo, reviewed_base).ok()? == reviewed_base
        && covers_current_range(repo, reviewed_base, head, &base).ok()?)
    .then(|| crate::review_join::approval_families(&path, &text, reviewed_base, head).ok())?
}

/// Find a passing review of the resolved head or an ancestor against the supplied base.
fn check(
    repo: &Path,
    head: &str,
    base: &str,
    min_families: usize,
    max_fix_lines: u64,
) -> Result<Pass, GateError> {
    let base = resolve_commit(repo, base)?;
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
        if git_match(resolve_commit(repo, reviewed))?.as_deref() != Some(reviewed)
            || !is_ancestor(repo, reviewed, head)?
        {
            continue;
        }
        let path = entry.path();
        let text = fs::read_to_string(&path).unwrap_or_default();
        let reviewed_base = approval_base(&text);
        if reviewed_base.is_empty()
            || git_match(resolve_commit(repo, reviewed_base))?.as_deref() != Some(reviewed_base)
        {
            refusals.push(format!("{reviewed}: approval names no base commit"));
            continue;
        }
        if !covers_current_range(repo, reviewed_base, reviewed, &base)? {
            refusals.push(format!("{reviewed}: approval base {reviewed_base} does not cover the whole range against {base}"));
            continue;
        }
        let families =
            match crate::review_join::approval_families(&path, &text, reviewed_base, reviewed) {
                Ok(families) => families,
                Err(reason) => {
                    refusals.push(format!("{reviewed}: {reason}"));
                    continue;
                }
            };
        if families.len() < min_families {
            refusals.push(format!(
                "{reviewed}: {} reviewer families ({}), {min_families} required",
                families.len(),
                families.iter().cloned().collect::<Vec<_>>().join(",")
            ));
            continue;
        }
        let lines = match fix_lines(repo, reviewed, head, &base) {
            Ok(lines) => lines,
            Err(GateError::Refused(reason)) => {
                refusals.push(format!("{reviewed}: {reason}"));
                continue;
            }
            Err(error) => return Err(error),
        };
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
        GateError::Refused(if refusals.is_empty() {
            format!(
                "no passing review approval of {head} or of an ancestor in {}: run plangraph review on the whole range first",
                dir.display()
            )
        } else {
            refusals.join("; ")
        })
    })
}

/// The reviewed head (this one or an ancestor) whose stored approval passes `head` against
/// `base`, with one reviewer family outside the writers.
pub(crate) fn approved(repo: &Path, head: &str, base: &str) -> Option<String> {
    check(repo, head, base, 1, MAX_FIX_LINES)
        .ok()
        .map(|pass| pass.reviewed)
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        repo: PathBuf::from("."),
        head: String::new(),
        base: "origin/main".into(),
        families: 2,
        max_fix_lines: MAX_FIX_LINES,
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
    let head = match resolve_commit(&options.repo, &options.head) {
        Ok(head) => head,
        Err(error) => {
            println!("REVIEW-GATE head={} verdict=ERROR {error}", options.head);
            return 2;
        }
    };
    let result = check(
        &options.repo,
        &head,
        &options.base,
        options.families,
        options.max_fix_lines,
    );
    let (code, state, verdict, line) = match result {
        Ok(pass) => (
            0,
            "success",
            "PASS",
            format!(
                "reviewed {} by {} (fix tail {} lines)",
                &pass.reviewed[..pass.reviewed.len().min(12)],
                pass.families.iter().cloned().collect::<Vec<_>>().join(","),
                pass.fix_lines
            ),
        ),
        Err(GateError::Refused(reason)) => (1, "failure", "REFUSED", reason),
        Err(GateError::Git { reason, .. }) => (2, "error", "ERROR", reason),
    };
    println!("REVIEW-GATE head={head} verdict={verdict} {line}");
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
#[cfg(all(test, unix))]
pub(crate) use tests::publish_split;
