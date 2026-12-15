#![cfg(unix)]

//! Ported open-PR merge vectors exercise the offline entry point shared with the push hook.
use pg_worker_core::git_test_support;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

struct Repo {
    dir: tempfile::TempDir,
    base: String,
}

impl Repo {
    /// Create one root and write synthetic merge parents without relying on worktree conflict resolution.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        git(dir.path(), &["commit", "-qm", "root", "--allow-empty"]);
        let base = git(dir.path(), &["rev-parse", "HEAD"]);
        Self { dir, base }
    }

    /// Create exact ancestry, including merges with any number of parents.
    fn commit(&self, name: &str, parents: &[&str]) -> String {
        let tree = git(self.dir.path(), &["rev-parse", "HEAD^{tree}"]);
        let mut args = vec!["commit-tree", &tree, "-m", name];
        for parent in parents {
            args.extend(["-p", parent]);
        }
        git(self.dir.path(), &args)
    }

    /// Supply a snapshot on disk, separate from the Git object query.
    fn snapshot(&self, name: &str, data: &str) -> PathBuf {
        let file = self.dir.path().join(name);
        std::fs::write(&file, data).unwrap();
        file
    }

    /// Call the Rust gate with an offline set of open and folded heads.
    fn check(&self, base: &str, head: &str, open: &Path, folded: &Path) -> i32 {
        pg_hook::pre_push::run(
            &[
                "--snapshot",
                base,
                head,
                open.to_str().unwrap(),
                folded.to_str().unwrap(),
                self.dir.path().to_str().unwrap(),
            ]
            .map(str::to_owned),
        )
    }
}

/// Run fixture Git with an isolated identity.
fn git(repo: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    git_test_support::configure(&mut cmd, repo);
    let output = cmd.current_dir(repo).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Direct, advanced and octopus parents are tested against the original base.
#[test]
fn pre_push_snapshot_checks_foreign_ancestry_and_exact_folds() {
    let f = Repo::new();
    let base = &f.base;
    let writer = f.commit("writer", &[base]);
    let one = f.commit("one", &[base]);
    let two = f.commit("two", &[base]);
    let merge = f.commit("merge", &[&writer, &one, &two]);
    let advanced = f.commit("advanced", &[&two]);
    let stacked = f.commit("stacked", &[&merge]);
    let separate = f.commit("separate", &[base]);
    let absent = Path::new("");
    let exact = f.snapshot("folded", &format!("{two}\n"));
    for (floor, heads, folded, expected) in [
        (base.as_str(), format!("{one}\n"), absent, 1),
        (
            base,
            format!("\u{feff}\n{}\n", advanced.to_uppercase()),
            absent,
            1,
        ),
        (
            base,
            format!("{two}\n{one}\n{stacked}\n{merge}\n"),
            &exact,
            1,
        ),
        (base, format!("{stacked}\n{merge}\n{separate}\n"), absent, 0),
        (&two, format!("{advanced}\n"), absent, 0),
        (base, format!("{two}\n"), &exact, 0),
        (base, format!("{advanced}\n"), &exact, 1),
        (base, format!("{one}\n{two}\n"), absent, 1),
        (base, "\n  \n\t\n".into(), absent, 0),
    ] {
        let open = f.snapshot("open", &heads);
        assert_eq!(f.check(floor, &merge, &open, folded), expected, "{heads:?}");
    }
}

/// Malformed snapshots and failed Git probes refuse the gate as input errors.
#[test]
fn pre_push_snapshot_distinguishes_git_errors_and_bad_head_lines() {
    let f = Repo::new();
    let tree = git(f.dir.path(), &["rev-parse", "HEAD^{tree}"]);
    let missing = "0".repeat(40);
    let absent = Path::new("");
    for input in ["not-a-sha", "abc1234", &missing, &tree] {
        let open = f.snapshot("open", &format!("{}\n{input}\n", f.base));
        assert_eq!(f.check(&f.base, &f.base, &open, absent), 2);
    }
    let open = f.snapshot("open", &f.base);
    assert_eq!(f.check(&missing, &f.base, &open, absent), 2);
    assert_eq!(f.check(&f.base, &missing, &open, absent), 2);
    assert_eq!(f.check(&f.base, &f.base, absent, absent), 2);
    assert_eq!(
        f.check(&f.base, &f.base, &f.dir.path().join("missing"), absent),
        2
    );
}
