//! The way back by hand after a sweep deleted a ref, as docs/lane-lifetime.md gives it: the
//! repository's pre-push hook, a scratch bare remote and the product's own receipts.
#![cfg(unix)]

mod lane_support;
mod walk_support;
use lane_support::{git, Fixture};
use pg_worker_core::fast_check_stamp::{self as stamp, Check};
use std::fs;
use std::path::Path;
use std::process::Command;
use walk_support::walk;

const LANE: &str = "refs/heads/lane/demo";

/// Install a copy of the hook, so that its freshness check does not judge this checkout's age.
fn install_hook(f: &Fixture) {
    let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools");
    let copy = f.root.path().join("installed/tools");
    for file in walk(&tools) {
        let target = copy.join(file.strip_prefix(&tools).unwrap());
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::copy(&file, &target).unwrap();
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
    let plangraph = Path::new(env!("CARGO_BIN_EXE_plangraph")).parent().unwrap();
    let out = Command::new("git")
        .current_dir(&f.work)
        .env_clear()
        .env("HOME", f.root.path())
        .env(
            "PATH",
            format!("{}:{}:/usr/bin:/bin", f.bin.display(), plangraph.display()),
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

/// What a green `plangraph fast-checks` run of `sha` leaves behind.
fn receipt(f: &Fixture, sha: &str, seconds: f64) {
    let check = Check {
        label: "fixture".into(),
        rc: 0,
        seconds,
    };
    stamp::publish(&f.work, sha, &[check]).unwrap();
}

#[test]
fn a_deleted_lane_comes_back_with_a_fresh_receipt_in_one_push() {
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
    install_hook(&f);
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(f.branches(), ["main"], "{text}");

    let lane = format!("refs/plangraph/restore/{sha}:{LANE}");
    let pair = format!("+{published}:{designated}");
    let (pushed, err) = push(&f, &["origin", &lane]);
    assert!(
        !pushed && err.contains("no green fast-checks receipt"),
        "{err}"
    );
    // The receipt the remote still holds is no part of a push.
    let (pushed, err) = push(&f, &["--atomic", "origin", &lane, &pair]);
    assert!(
        !pushed && err.contains("no green fast-checks receipt"),
        "{err}"
    );
    receipt(&f, &sha, 2.0);
    let (pushed, err) = push(&f, &["--atomic", "origin", &lane, &pair]);
    assert!(pushed, "{err}");

    let branch = format!("refs/plangraph/restore/{topic}:refs/heads/topic");
    let (pushed, err) = push(&f, &["origin", &branch]);
    assert!(pushed, "{err}");
    assert_eq!(f.branches(), ["lane/demo", "main", "topic"]);
}
