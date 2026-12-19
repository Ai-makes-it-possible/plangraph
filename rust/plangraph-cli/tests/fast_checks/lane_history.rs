use super::{assert_exit, fast_check_stamp, write_executable, Repo, SELECTOR};
use std::fs;

/// The file-size ratchet keeps the selected SHA even if its tracking ref moves during formatting.
#[test]
fn lane_history_keeps_the_original_base_when_the_ref_moves() {
    let repo = Repo::new();
    let base = repo.commit("original main");
    repo.write("a.txt", "checked input\n");
    let head = repo.commit("branch head");
    repo.git(&["update-ref", "refs/remotes/origin/main", &base]);
    let bin = repo.home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    write_executable(
        bin.join("cargo"),
        "#!/bin/sh\nif test \"$1\" = fmt; then git update-ref refs/remotes/origin/main HEAD; fi\n",
    );
    write_executable(
        bin.join("python3"),
        "#!/bin/sh\ntest \"$FILESIZE_REQUIRE_BASE\" = \"$EXPECTED_BASE\"\n",
    );
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = repo
        .command(env!("CARGO_BIN_EXE_plangraph"))
        .args(["fast-checks", "--lane", "--owned-worktree"])
        .env("PATH", path)
        .env("EXPECTED_BASE", &base)
        .env("CARGO_HOME", repo.home.path())
        .env("PLANGRAPH_POOL_SLOTS", "2")
        .env(
            "PLANGRAPH_CARGO_TARGET_DIR",
            repo.home.path().join("target"),
        )
        .output()
        .unwrap();
    assert_exit(&output, 0);
    let receipt = fs::read_to_string(
        fast_check_stamp(&repo.root, &head)
            .unwrap()
            .with_extension("lane-gate"),
    )
    .unwrap();
    assert!(receipt.contains(&format!("base {base}\n")), "{receipt}");
    assert_eq!(repo.git(&["rev-parse", "origin/main"]).trim(), head);
}

/// A clean tip cannot stand in for checks of the earlier commits it introduces.
#[test]
fn lane_gate_checks_every_commit_even_when_the_tip_fixed_the_lint() {
    let repo = Repo::new();
    repo.write(SELECTOR, "");
    let base = repo.commit("base");
    repo.write("a.txt", "warning\n");
    let bad = repo.commit("introduce warning");
    repo.write("a.txt", "clean\n");
    let head = repo.commit("fix warning");

    let bin = repo.home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    write_executable(bin.join("python3"), "#!/bin/sh\nexit 0\n");
    write_executable(
        bin.join("cargo"),
        "#!/bin/sh\ncase \"$1\" in fmt) exit 0;; clippy) ! grep -q warning a.txt;; *) exit 89;; esac\n",
    );
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = repo
        .command(env!("CARGO_BIN_EXE_plangraph"))
        .args(["fast-checks", "--lane", "--owned-worktree", "--base", &base])
        .env("PATH", path)
        .env("CARGO_HOME", repo.home.path())
        .env("PLANGRAPH_POOL_SLOTS", "2")
        .env(
            "PLANGRAPH_CARGO_TARGET_DIR",
            repo.home.path().join("target"),
        )
        .output()
        .unwrap();
    assert_exit(&output, 1);
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(&bad),
        "{output:?}"
    );
    let red = fs::read_to_string(
        fast_check_stamp(&repo.root, &bad)
            .unwrap()
            .with_extension("lane-gate"),
    )
    .unwrap();
    assert!(red.contains("check gate-clippy rc=1"), "{red}");
    assert!(!fast_check_stamp(&repo.root, &head)
        .unwrap()
        .with_extension("lane-gate")
        .exists());
}
