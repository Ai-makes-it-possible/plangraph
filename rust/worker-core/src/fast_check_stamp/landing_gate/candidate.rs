//! A merge candidate and the receipt that binds its workspace checks to both parents.

use super::super::{fast_check_stamp, full_oid, git_env, object_id, BudgetOverrun, Check};
use super::{matches_gate, render_gate, write, CLIPPY, FMT};
use std::path::{Path, PathBuf};

/// Commands that must pass on the candidate before the pull request can be queued.
pub const COMMANDS: &[(&str, &[&str])] = &[
    FMT,
    CLIPPY,
    (
        "workspace/test",
        &[
            "cargo",
            "test",
            "--manifest-path",
            "rust/Cargo.toml",
            "--workspace",
            "--no-fail-fast",
        ],
    ),
];

/// The exact merged tree of a pull request and the main commit it was tested against.
pub struct Candidate {
    head: String,
    main: String,
    pub tree: String,
}

impl Candidate {
    /// Compute the merged tree without changing refs, the index or the caller's checkout.
    pub fn merge(repo: &Path, head: &str, main: &str) -> Result<Self, String> {
        if !full_oid(head) || !full_oid(main) {
            return Err("merge candidate requires full head and main commit IDs".into());
        }
        let result = crate::lane_delete::run_git(
            repo,
            &[
                "--no-replace-objects",
                "merge-tree",
                "--write-tree",
                main,
                head,
            ],
            120,
        )
        .map_err(|error| format!("git merge-tree for head {head} against main {main}: {error}"))?;
        let output = String::from_utf8_lossy(&result.stdout);
        if !result.status.success() {
            return Err(format!(
                "git merge-tree for head {head} against main {main} failed ({})\n{}{}",
                result.status,
                output,
                String::from_utf8_lossy(&result.stderr)
            ));
        }
        let tree = output
            .lines()
            .next()
            .filter(|tree| full_oid(tree))
            .ok_or("git merge-tree did not return a tree ID")?;
        Ok(Self {
            head: head.into(),
            main: main.into(),
            tree: tree.into(),
        })
    }

    /// Materialize a deterministic detached-checkout commit without updating a branch.
    pub fn checkout_commit(&self, repo: &Path) -> Result<String, String> {
        if self.head == self.main {
            return Ok(self.head.clone());
        }
        let identity = [
            ("GIT_AUTHOR_NAME", "plangraph"),
            ("GIT_AUTHOR_EMAIL", "plangraph@localhost"),
            ("GIT_AUTHOR_DATE", "2000-01-01T00:00:00Z"),
            ("GIT_COMMITTER_NAME", "plangraph"),
            ("GIT_COMMITTER_EMAIL", "plangraph@localhost"),
            ("GIT_COMMITTER_DATE", "2000-01-01T00:00:00Z"),
        ];
        git_env(
            repo,
            &[
                "--no-replace-objects",
                "commit-tree",
                &self.tree,
                "-p",
                &self.main,
                "-p",
                &self.head,
                "-m",
                "fast-checks merge candidate",
            ],
            &identity,
        )
        .map_err(|error| error.to_string())
    }

    /// Publish the commands that ran against these exact parents and merged tree.
    pub fn publish(
        &self,
        repo: &Path,
        checks: &[Check],
        budget: Option<BudgetOverrun>,
    ) -> Result<(), String> {
        let metadata = format!("tree {}\nmain {}\n", self.tree, self.main);
        let text = render_gate(&self.head, &metadata, checks, COMMANDS, budget);
        write(&path(repo, &self.head)?, &text)
    }

    /// Confirm the runner produced a complete green receipt for these exact inputs.
    pub fn require_published_green(&self, repo: &Path) -> Result<(), String> {
        require_green(repo, &self.head, &self.main)
    }
}

/// Store candidate evidence independently of a lane or affected-check receipt for the same head.
fn path(repo: &Path, head: &str) -> Result<PathBuf, String> {
    fast_check_stamp(repo, head)
        .map(|path| path.with_extension("merge-candidate"))
        .map_err(|error| error.to_string())
}

/// Resolve the local tracking ref used to build a candidate.
pub fn tracking_main(repo: &Path) -> Result<String, String> {
    object_id(repo, "refs/remotes/origin/main^{commit}")
}

/// Require a green receipt for the head against the supplied current main SHA.
pub fn require_green(repo: &Path, head: &str, main: &str) -> Result<(), String> {
    if !full_oid(head) || !full_oid(main) {
        return Err("merge-candidate gate requires full head and main commit IDs".into());
    }
    let missing = || {
        format!("head {head} requires a green merge-candidate receipt (run fast-checks --merge-candidate --owned-worktree)")
    };
    let text = std::fs::read_to_string(path(repo, head)?).map_err(|_| missing())?;
    let mut stamped = text.lines().filter_map(|line| line.strip_prefix("main "));
    let base = stamped
        .next()
        .filter(|base| full_oid(base))
        .ok_or_else(missing)?;
    if stamped.next().is_some() {
        return Err(missing());
    }
    if base != main {
        return Err(format!(
            "stale merge-candidate receipt for {head}: main was {base}, now {main}"
        ));
    }
    // Read the failed check from the receipt using the command policy, not free-form log text.
    for (label, argv) in COMMANDS {
        let prefix = format!("check {label} rc=");
        if let Some(rc) = text
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .and_then(|row| row.split_once(' '))
            .and_then(|(rc, _)| rc.parse::<i32>().ok())
            .filter(|rc| *rc != 0)
        {
            return Err(format!(
                "merge candidate for {head} failed command {} (exit {rc})",
                argv.join(" ")
            ));
        }
    }
    let candidate = Candidate::merge(repo, head, main)?;
    if !matches_gate(&text, head, &candidate.tree, COMMANDS) {
        return Err(missing());
    }
    Ok(())
}
