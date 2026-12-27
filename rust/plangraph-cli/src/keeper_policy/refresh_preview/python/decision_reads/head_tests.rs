use super::*;
use crate::{
    keeper_policy::refresh_preview::daemon::test_support::interpreter_with,
    land::{finish_row::DECISIONS_LOG, git},
};
use std::fs;

/// Startup can use the same origin's pinned proof when a stalled fetch exhausts its budget.
#[test]
fn startup_uses_the_tracking_ref_after_a_stalled_fetch() {
    let Some(py) = interpreter_with(
        module_path!(),
        "startup_uses_the_tracking_ref_after_a_stalled_fetch",
        |child| {
            let bin = tempfile::tempdir().unwrap();
            let git =
                pg_worker_core::env_check::find_cli("git", std::env::var_os("PATH").as_deref())
                    .unwrap();
            pg_worker_core::executable_test_support::write_private_executable(
            bin.path().join("git"),
            format!("#!/bin/sh\nif [ -e \"$FIXTURE_STALL\" ]; then\ncase \" $* \" in *' fetch '*|*' ls-remote '*) exec sleep 8;; esac\nfi\nexec \"{}\" \"$@\"\n", git.display()),
        );
            let path = std::env::var_os("PATH").unwrap();
            child.env(
                "PATH",
                std::env::join_paths(
                    std::iter::once(bin.path().to_owned()).chain(std::env::split_paths(&path)),
                )
                .unwrap(),
            );
            child.env("FIXTURE_STALL", bin.path().join("stall"));
            bin
        },
    ) else {
        return;
    };

    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("data");
    let path = repo.join(DECISIONS_LOG);
    let log = "| D-42 | demo | Cached decision. | fixture | |\n";
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, log).unwrap();
    git::out(root.path(), &["init", "--bare", "-q", "origin.git"]).unwrap();
    for args in [
        &["init", "-qb", "main"][..],
        &["remote", "add", "origin", "../origin.git"],
        &["add", DECISIONS_LOG],
        &["commit", "-qm", "fixture"],
        &["push", "-q", "origin", "main"],
    ] {
        git::out(&repo, args).unwrap();
    }
    let expected = git::out(&repo, &["rev-parse", "HEAD"]).unwrap();
    let config = py
        .json(&serde_json::json!({
            "decisions_file":path, "go_row_read_timeout_s":8
        }))
        .unwrap();
    assert!(
        !configured_origin(&py, &config, ProofMode::KeeperStartup)
            .unwrap()
            .unwrap()
            .cached
    );
    fs::write(std::env::var_os("FIXTURE_STALL").unwrap(), "").unwrap();
    let document = configured_origin(&py, &config, ProofMode::KeeperStartup)
        .unwrap()
        .unwrap();
    assert!(document.cached);
    assert_eq!(document.head, expected);
    assert_eq!(document.log, log);
}
