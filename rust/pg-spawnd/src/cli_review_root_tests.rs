//! A review copy lies under the host's one work root, or the review is refused.
use super::*;
use std::{path::Path, process::Command};

const CHILD: &str = "PG_REVIEW_ROOT_FIXTURE";

/// Run Git on the fixture repository and return its output.
fn run(repo: &Path, args: &[&str]) -> String {
    git(repo, args).ok().expect("fixture git")
}

#[test]
fn review_checkout_lands_under_the_work_root_and_never_falls_back_to_temp() {
    let Some(root) = std::env::var_os(CHILD) else {
        // The drive list is process environment, so the case runs in its own process.
        let layout = tempfile::tempdir().unwrap();
        let root = layout.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("drive/plangraph/worktrees")).unwrap();
        std::fs::create_dir(root.join("bin")).unwrap();
        pg_worker_core::executable_test_support::write_executable(
            root.join("bin/mountpoint"),
            "#!/bin/sh\nexit 0\n",
        );
        let path = std::env::var("PATH").unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "cli_review::root_tests::review_checkout_lands_under_the_work_root_and_never_falls_back_to_temp",
                "--nocapture",
            ])
            .env(CHILD, &root)
            .env("PATH", format!("{}:{path}", root.join("bin").display()))
            .env("PLANGRAPH_WORKTREE_MOUNTS", root.join("drive"));
        for name in [
            "PLANGRAPH_WORKTREE_DRIVE_POLICY",
            "PLANGRAPH_WORKTREE_MOUNT_SELECTION",
            "PLANGRAPH_DISK_MIN_FREE_PERCENT",
            "PLANGRAPH_WORK_COPY_DSN",
        ] {
            command.env_remove(name);
        }
        let output = command.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed;"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let root = Path::new(&root);
    let repo = root.join("demo");
    std::fs::create_dir(&repo).unwrap();
    run(&repo, &["init", "-q"]);
    run(
        &repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "--allow-empty",
            "-qm",
            "fixture",
        ],
    );
    let head = run(&repo, &["rev-parse", "HEAD"]);
    let leg = json!({"harness":"agy"});
    let launch = || LaunchSpec {
        max_request_tokens: None,
        split_inline_diff: false,
        argv: vec!["agy".into(), "--settings".into(), "{}".into()],
        cwd: repo.clone(),
        env: Default::default(),
        stdin: None,
        prompt: None,
        warnings: None,
        events: None,
    };
    let mut first = launch();
    let checkout = isolate(&mut first, &leg, Some(&head), Some("run-root"))
        .ok()
        .flatten()
        .expect("review checkout");
    assert!(
        first
            .cwd
            .starts_with(root.join("drive/plangraph/worktrees/demo/review")),
        "{}",
        first.cwd.display()
    );
    checkout.close().unwrap();

    std::fs::rename(root.join("drive"), root.join("unplugged")).unwrap();
    let mut second = launch();
    let refusal = isolate(&mut second, &leg, Some(&head), Some("run-gone"))
        .err()
        .expect("an unusable work drive refuses the review")
        .into_error_data()
        .message;
    assert!(refusal.starts_with("disk_low:"), "{refusal}");
    assert_eq!(second.cwd, repo);
}
