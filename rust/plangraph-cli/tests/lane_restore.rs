//! The way back by hand after a sweep deleted a ref, as docs/lane-lifetime.md gives it: the
//! repository's pre-push hook, a scratch bare remote and the product's own receipts.
#![cfg(unix)]

mod lane_support;
mod walk_support;
use lane_support::{git, plangraph, tools, Fixture};
use pg_worker_core::executable_test_support::write_executable_with_mode;
use pg_worker_core::fast_check_stamp::{self as stamp, Check};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use walk_support::walk;

const LANE: &str = "refs/heads/lane/demo";

/// Install a copy of the hook, so that its freshness check does not judge this checkout's age.
fn install_hook(f: &Fixture) {
    let source = tools();
    let copy = f.root.path().join("installed/tools");
    for file in walk(&source) {
        let target = copy.join(file.strip_prefix(&source).unwrap());
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        write_executable_with_mode(&target, fs::read(&file).unwrap(), mode);
    }
    let hooks = copy.join("hooks");
    git(
        &f.work,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    git(
        &f.work,
        &["config", "remote.origin.plangraph-lane-delete", "app"],
    );
}

/// A push by hand, through the installed hook.
fn push(f: &Fixture, args: &[&str]) -> (bool, String) {
    let binary = plangraph();
    let out = Command::new("git")
        .current_dir(&f.work)
        .env_clear()
        .env("HOME", f.root.path())
        .env(
            "PATH",
            format!(
                "{}:{}:/usr/bin:/bin",
                f.bin.display(),
                binary.parent().unwrap().display()
            ),
        )
        .env("FAKE_GH_DIR", &f.gh)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .arg("push")
        .args(args)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// What a green `plangraph fast-checks --owned-worktree` run of `sha` leaves behind.
fn receipt(f: &Fixture, sha: &str, seconds: f64) {
    let check = Check {
        label: "fixture".into(),
        rc: 0,
        seconds,
    };
    let tree = git(&f.work, &["rev-parse", &format!("{sha}^{{tree}}")]);
    stamp::publish_owned(&f.work, sha, &tree, &[check], None).unwrap();
}

/// Somebody makes `branch` again at the parent of `sha`, which a plain push would fast-forward.
fn made_again(f: &Fixture, branch: &str, sha: &str) -> String {
    let parent = git(&f.work, &["rev-parse", &format!("{sha}^")]);
    let spec = format!("{parent}:{branch}");
    git(
        &f.work,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "push",
            "-q",
            "origin",
            &spec,
        ],
    );
    parent
}

#[test]
fn a_deleted_ref_comes_back_by_hand_and_never_moves_one_made_again() {
    let f = Fixture::new();
    let sha = f.lane("lane/demo", "main", "demo.txt", "demo\n");
    f.main_ff("lane/demo");
    let topic = f.aged("topic", "main", "t.txt");
    f.merge_into_main(&["topic"]);
    // The remote holds the receipt the writer published with the lane.
    receipt(&f, &sha, 1.0);
    let published = stamp::local_receipt_ref(&sha);
    let designated = stamp::receipt_ref_for(LANE);
    git(
        &f.work,
        &[
            "push",
            "-q",
            "origin",
            &format!("+{published}:{designated}"),
        ],
    );
    let bare = f.work.parent().unwrap().join("fixture/origin.git");
    let held = git(&bare, &["rev-parse", &designated]);
    install_hook(&f);
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(f.branches(), ["main"], "{text}");

    let absent = format!("--force-with-lease={LANE}:");
    let lane = format!("refs/plangraph/restore/{sha}:{LANE}");
    let pair = format!("+{published}:{designated}");
    let alone = ["--atomic", &absent, "origin", &lane];
    let paired = ["--atomic", &absent, "origin", &lane, &pair];
    let (pushed, err) = push(&f, &alone);
    assert!(
        !pushed && err.contains("no green fast-checks receipt"),
        "{err}"
    );
    // The receipt the remote still holds is no part of a push.
    let (pushed, err) = push(&f, &paired);
    assert!(
        !pushed && err.contains("no green fast-checks receipt"),
        "{err}"
    );
    receipt(&f, &sha, 2.0);
    let parent = made_again(&f, LANE, &sha);
    let (pushed, err) = push(&f, &paired);
    assert!(!pushed, "{err}");
    assert_eq!(git(&bare, &["rev-parse", LANE]), parent, "{err}");
    assert_eq!(git(&bare, &["rev-parse", &designated]), held, "{err}");
    git(&bare, &["update-ref", "-d", LANE]);
    let (pushed, err) = push(&f, &paired);
    assert!(pushed, "{err}");

    let absent = "--force-with-lease=refs/heads/topic:";
    let branch = format!("refs/plangraph/restore/{topic}:refs/heads/topic");
    let parent = made_again(&f, "refs/heads/topic", &topic);
    let (pushed, err) = push(&f, &[absent, "origin", &branch]);
    assert!(!pushed, "{err}");
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/topic"]), parent);
    git(&bare, &["update-ref", "-d", "refs/heads/topic"]);
    let (pushed, err) = push(&f, &[absent, "origin", &branch]);
    assert!(pushed, "{err}");
    assert_eq!(f.branches(), ["lane/demo", "main", "topic"]);
}
