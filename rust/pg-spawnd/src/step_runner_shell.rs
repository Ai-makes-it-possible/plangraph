//! The deterministic batch steps that run plain commands.

use pg_worker_core::batch_steps::Worktree;
use std::path::{Path, PathBuf};

/// Runs one command in a directory; `Ok` is its stdout, `Err` its failure text.
pub trait CommandRunner {
    fn run(&mut self, dir: &Path, argv: &[String]) -> Result<String, String>;
}

#[derive(Clone, Debug)]
pub struct ShellConfig {
    /// The checkout the worktree is created from.
    pub repo_dir: PathBuf,
    pub worktree_dir: PathBuf,
    /// Lane branch of the worktree and of the pull request.
    pub branch: String,
}

pub struct ShellSteps<R: CommandRunner> {
    pub config: ShellConfig,
    pub runner: R,
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

impl<R: CommandRunner> ShellSteps<R> {
    /// The stamp the review gate reads: the shared receipt of the worktree for this head.
    fn stamp_path(&self, head: &str) -> Result<PathBuf, String> {
        pg_worker_core::worktree::fast_check_stamp(&self.config.worktree_dir, head)
            .map_err(|err| err.to_string())
    }

    /// Create the worktree on a new lane branch at `base`. A failed add can leave a registered
    /// worktree (a failing post-checkout hook does), so it is removed and the branch is dropped
    /// when it still sits at `base`; the retry then starts clean.
    pub fn worktree(&mut self, base: &str) -> Result<Worktree, String> {
        let dir = self.config.worktree_dir.to_string_lossy().into_owned();
        let repo = self.config.repo_dir.clone();
        let branch = self.config.branch.clone();
        let prune = argv(&["git", "worktree", "prune"]);
        self.runner.run(&repo, &prune)?;
        let add = argv(&["git", "worktree", "add", "-b", &branch, &dir, base]);
        if let Err(err) = self.runner.run(&repo, &add) {
            // Cleanup is best effort; the add error is the one to report.
            let _ = self.runner.run(
                &repo,
                &argv(&["git", "worktree", "remove", "--force", &dir]),
            );
            let _ = self.runner.run(&repo, &prune);
            let at = self.runner.run(
                &repo,
                &argv(&["git", "rev-parse", &format!("refs/heads/{branch}")]),
            );
            if at.is_ok_and(|sha| sha.trim() == base) {
                let _ = self
                    .runner
                    .run(&repo, &argv(&["git", "branch", "-D", &branch]));
            }
            return Err(err);
        }
        Ok(Worktree { worktree: dir })
    }

    /// Publish the verified head and its green receipt after checking authority at transport.
    pub fn publish(
        &mut self,
        head: &str,
        stamp: &str,
        confirm: impl Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        let expected = self.stamp_path(head)?;
        let green = std::fs::read_to_string(&expected)
            .is_ok_and(|text| pg_worker_core::fast_check_stamp::text_is_green(&text, head));
        if !green || Path::new(stamp) != expected {
            return Err(format!("no fast-checks stamp for {head}"));
        }
        let dir = self.config.worktree_dir.clone();
        let branch = self.config.branch.clone();
        pg_worker_core::fast_check_stamp::push_with_receipt(
            &dir,
            head,
            &format!("refs/heads/{branch}"),
            |args| {
                let mut command = argv(&["git"]);
                command.extend(argv(args));
                if args.starts_with(&["--no-replace-objects", "push"])
                    || args.starts_with(&["push"])
                {
                    confirm()?;
                }
                self.runner.run(&dir, &command)
            },
        )
    }
}

/// Find the existing lane PR or create a draft for human review.
pub fn draft_pr(
    branch: &str,
    base: Option<&str>,
    title: &str,
    body: &str,
    mut run: impl FnMut(&[String]) -> Result<String, String>,
) -> Result<u64, String> {
    let view = argv(&[
        "gh", "pr", "view", branch, "--json", "number", "-q", ".number",
    ]);
    let number = match run(&view) {
        Ok(found) => found,
        Err(_) => {
            let mut create = argv(&[
                "gh", "pr", "create", "--draft", "--head", branch, "--title", title, "--body", body,
            ]);
            if let Some(base) = base {
                create.extend(argv(&["--base", base]));
            }
            run(&create)?;
            run(&view)?
        }
    };
    number
        .trim()
        .parse()
        .map_err(|_| "no pull request number in forge response".into())
}
