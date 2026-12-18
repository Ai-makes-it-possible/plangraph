//! Exact-head evidence for the whole-workspace landing gate.

use super::{
    fast_check_stamp, git, object_id, receipt_tree, render, text_is_green, BudgetOverrun, Check,
};
use std::path::{Path, PathBuf};

pub mod candidate;

/// Formatting and lint commands shared by the lane gate and merge candidate.
pub const FMT: (&str, &[&str]) = (
    "gate-fmt",
    &[
        "cargo",
        "fmt",
        "--all",
        "--check",
        "--manifest-path",
        "rust/Cargo.toml",
    ],
);
pub const CLIPPY: (&str, &[&str]) = (
    "gate-clippy",
    &[
        "cargo",
        "clippy",
        "--manifest-path",
        "rust/Cargo.toml",
        "--workspace",
        "--all-targets",
        "--",
        "-D",
        "warnings",
    ],
);

pub const COMMANDS: &[(&str, &[&str])] = &[
    FMT,
    CLIPPY,
    (
        "gate-file-size",
        &[
            "python3",
            "tools/check_file_size.py",
            "--head",
            "HEAD",
            "--doc-headroom",
        ],
    ),
];

/// Keep gate evidence separate from the affected-test receipt of the same commit.
fn path(repo: &Path, head: &str) -> Result<PathBuf, String> {
    fast_check_stamp(repo, head)
        .map(|path| path.with_extension("lane-gate"))
        .map_err(|e| e.to_string())
}

/// Bind an ordered record of the checks and their precise commands to the verified tree.
pub fn publish(
    repo: &Path,
    head: &str,
    tree: &str,
    checks: &[Check],
    budget: Option<BudgetOverrun>,
) -> Result<(), String> {
    if object_id(repo, &format!("{head}^{{tree}}"))? != tree {
        return Err(format!("receipt tree differs from commit {head}"));
    }
    let text = render_gate(head, &format!("tree {tree}\n"), checks, COMMANDS, budget);
    write(&path(repo, head)?, &text)
}

/// Render the commands that actually have a result, including failed commands.
fn render_gate(
    head: &str,
    metadata: &str,
    checks: &[Check],
    commands: &[(&str, &[&str])],
    budget: Option<BudgetOverrun>,
) -> String {
    let mut text = render(head, checks) + metadata;
    for (label, argv) in commands {
        if checks.iter().any(|check| check.label == *label) {
            text.push_str(&format!("command {label} {}\n", argv.join(" ")));
        }
    }
    if let Some(budget) = budget {
        text.push_str(&budget.line());
        text.push('\n');
    }
    text
}

/// Replace the gate record atomically so readers never see a partial proof.
fn write(stamp: &Path, text: &str) -> Result<(), String> {
    let parent = stamp.parent().ok_or("landing gate directory missing")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut file, text.as_bytes()).map_err(|e| e.to_string())?;
    file.persist(stamp).map_err(|e| e.to_string())?;
    Ok(())
}

/// Require all three successful commands and the literal tree of one commit.
pub fn require_commit_green(repo: &Path, head: &str) -> Result<(), String> {
    let refusal = || {
        format!("landing head {head} requires a green lane gate receipt (run fast-checks --lane --owned-worktree)")
    };
    let text = std::fs::read_to_string(path(repo, head)?).map_err(|_| refusal())?;
    let tree = object_id(repo, &format!("{head}^{{tree}}"))?;
    if !matches_gate(&text, head, &tree, COMMANDS) {
        return Err(refusal());
    }
    Ok(())
}

/// Verify the ordered check results, their exact commands and the verified tree.
fn matches_gate(text: &str, head: &str, tree: &str, expected: &[(&str, &[&str])]) -> bool {
    if receipt_tree(text) != Ok(Some(tree)) || !text_is_green(text, head) {
        return false;
    }
    let labels: Vec<_> = text
        .lines()
        .filter_map(|line| line.strip_prefix("check "))
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    let commands: Vec<_> = text
        .lines()
        .filter_map(|line| line.strip_prefix("command "))
        .collect();
    let expected_labels: Vec<_> = expected.iter().map(|(label, _)| *label).collect();
    let expected_commands: Vec<_> = expected
        .iter()
        .map(|(label, argv)| format!("{label} {}", argv.join(" ")))
        .collect();
    labels == expected_labels && commands == expected_commands
}

/// List the commits the head would introduce, oldest first, and always include the requested head.
pub fn branch_commits(repo: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    let base = object_id(repo, &format!("{base}^{{commit}}"))?;
    let head = object_id(repo, &format!("{head}^{{commit}}"))?;
    let range = format!("{base}..{head}");
    let commits = git(
        repo,
        &[
            "--no-replace-objects",
            "rev-list",
            "--topo-order",
            "--reverse",
            &range,
        ],
    )
    .map_err(|error| error.to_string())?;
    if commits.is_empty() {
        return Ok(vec![head]);
    }
    Ok(commits.lines().map(str::to_owned).collect())
}

/// Refuse landing if any commit introduced relative to the supplied main lacks a green gate record.
pub fn require_branch_green(repo: &Path, base: &str, head: &str) -> Result<(), String> {
    require_commit_green(repo, head)?;
    for commit in branch_commits(repo, base, head)?
        .into_iter()
        .filter(|commit| commit != head)
    {
        require_commit_green(repo, &commit)?;
    }
    Ok(())
}

/// Verify branch evidence against the checkout's current tracking ref before a train push.
pub fn require_green(repo: &Path, head: &str) -> Result<(), String> {
    require_branch_green(repo, "refs/remotes/origin/main", head)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Any red or incomplete command sequence refuses the exact landing head.
    #[test]
    fn landing_requires_all_three_successful_gate_commands() {
        let (repo, head) = crate::testutil::repo();
        let root = repo.path();
        let tree = super::super::object_id(root, &format!("{head}^{{tree}}")).unwrap();
        let mut checks: Vec<_> = COMMANDS
            .iter()
            .map(|(label, _)| Check {
                label: (*label).to_owned(),
                rc: 1,
                seconds: 0.0,
            })
            .collect();
        assert!(require_commit_green(root, &head).is_err());
        publish(root, &head, &tree, &checks, None).unwrap();
        assert!(require_commit_green(root, &head).is_err());
        let stamp = std::fs::read_to_string(path(root, &head).unwrap()).unwrap();
        for (label, _) in COMMANDS {
            assert!(stamp.contains(&format!("check {label} rc=1")));
        }
        checks.iter_mut().for_each(|check| check.rc = 0);
        publish(root, &head, &tree, &checks[..2], None).unwrap();
        assert!(require_commit_green(root, &head).is_err());
        publish(root, &head, &tree, &checks, None).unwrap();
        assert!(require_commit_green(root, &head).is_ok());
    }

    /// A green landing gate retains the elapsed overrun and each command's timing.
    #[test]
    fn landing_gate_accepts_and_preserves_over_budget_evidence() {
        let (repo, head) = crate::testutil::repo();
        let root = repo.path();
        let tree = super::super::object_id(root, &format!("{head}^{{tree}}")).unwrap();
        let checks: Vec<_> = COMMANDS
            .iter()
            .map(|(label, _)| Check {
                label: (*label).into(),
                rc: 0,
                seconds: 151.0,
            })
            .collect();
        let budget = super::super::BudgetOverrun::new(453_000_000_000, 300).unwrap();
        let expected = budget.line();
        publish(root, &head, &tree, &checks, Some(budget)).unwrap();
        let text = std::fs::read_to_string(path(root, &head).unwrap()).unwrap();
        assert_eq!(
            super::super::read_budget(&text)
                .unwrap()
                .map(|row| row.line()),
            Some(expected)
        );
        assert!(text.contains("check gate-clippy rc=0 wall=151.000"));
        assert!(require_commit_green(root, &head).is_ok());
    }
}
