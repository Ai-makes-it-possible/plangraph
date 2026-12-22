//! Exercise batch admission and the affected runner in the same Git fixture.

use super::{git, replay::Fixture, runtime_paths};
use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::json;
use std::{fs, process::Command};

/// Two recorded part heads reach the affected checks, while the same lane is refused.
#[test]
fn completion_batch_open_part_heads_reach_affected_tests() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let base = git(root, &["rev-parse", "HEAD"]);
    git(root, &["update-ref", "refs/remotes/origin/main", &base]);
    let parts = ["first", "second"].map(|part| {
        git(root, &["checkout", "-qb", part, &base]);
        fs::write(root.join(format!("{part}.txt")), part).unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "part\n\nWriter: codex/gpt-test"]);
        git(root, &["rev-parse", "HEAD"])
    });
    let branch = "batch/fixture";
    git(root, &["checkout", "-qb", branch, &base]);
    git(
        root,
        &["merge", "--no-ff", "-qm", "fold parts", "first", "second"],
    );
    let head = git(root, &["rev-parse", "HEAD"]);
    fs::create_dir(root.join(".git/merge-batch")).unwrap();
    let state = root.join(".git/merge-batch/fixture.json");
    let mut batch = json!({"branch":branch,"status":"built", "merged":[
        {"pr":1,"head":parts[0]}, {"pr":2,"head":parts[1]}
    ]});
    fs::write(&state, batch.to_string()).unwrap();
    fs::write(
        root.join(".git/open-parts.json"),
        json!([
            {"number":1,"headRefName":"first","headRefOid":parts[0],"isCrossRepository":false,"body":null},
            {"number":2,"headRefName":"second","headRefOid":parts[1],"isCrossRepository":false,"body":null}
        ])
        .to_string(),
    )
    .unwrap();
    let bin = root.join(".git");
    write_ready_script(&bin, "gh", "#!/bin/sh\nexec cat .git/open-parts.json\n");
    write_ready_script(&bin, "cargo", "#!/bin/sh\ntest \"$1\" = run\n");
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();

    let run = |flags: &[&str]| {
        fixture
            .command(&base)
            .args(flags)
            .env("PATH", &path)
            .env("FIXTURE_AFFECTED_PATHS", "first.txt second.txt")
            .env_remove("PLANGRAPH_WRITER_LAUNCH_BASE")
            .output()
            .unwrap()
    };
    let green = run(&[]);
    assert!(green.status.success(), "{green:?}");
    let stdout = String::from_utf8_lossy(&green.stdout);
    let stderr = String::from_utf8_lossy(&green.stderr);
    assert!(
        stdout.contains("affected environment verified"),
        "{green:?}"
    );
    assert!(stdout.contains("affected-tests wall seconds:"), "{green:?}");
    assert!(
        stderr.contains("open_pr_merged expected (batch)"),
        "{green:?}"
    );

    batch["merged"].as_array_mut().unwrap().pop();
    fs::write(&state, batch.to_string()).unwrap();
    for flags in [&[][..], &["--owned-worktree"][..]] {
        let refused = run(flags);
        let stdout = String::from_utf8_lossy(&refused.stdout);
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(!refused.status.success(), "{refused:?}");
        assert!(
            !stdout.contains("affected environment verified"),
            "{refused:?}"
        );
        assert!(
            stderr.contains(&format!("open_pr_merged {}", parts[1])),
            "{refused:?}"
        );
    }

    let lane = Command::new(runtime_paths::plangraph_binary())
        .current_dir(root)
        .env("PATH", path)
        .env_remove("PLANGRAPH_WRITER_LAUNCH_BASE")
        .args([
            "pre-push-open-pr",
            "refs/heads/lane/fixture",
            &"0".repeat(40),
            &base,
            &head,
        ])
        .output()
        .unwrap();
    assert_eq!(lane.status.code(), Some(1), "{lane:?}");
    assert!(
        String::from_utf8_lossy(&lane.stderr).contains("open_pr_merged"),
        "{lane:?}"
    );
}
