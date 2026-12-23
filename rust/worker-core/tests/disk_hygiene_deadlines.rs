//! Every Git identity read ends at the deadline its caller hands down.
#![cfg(target_os = "linux")]
#[path = "support/disk_hygiene.rs"]
#[allow(dead_code)]
mod support;
use pg_worker_core::{
    cleanup_policy::{remove_until, Policy},
    disk_hygiene::{sweep_checked_in, Guards, Thresholds},
};
use std::{
    cell::Cell,
    fs, io,
    path::Path,
    process::Command,
    time::{Duration, Instant, SystemTime},
};

/// Put a `git` first on the child's PATH whose common-directory read first runs `delay`.
fn slow_git(child: &mut Command, tools: &Path, delay: &str) {
    let path = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .unwrap();
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *--git-common-dir*) {delay};; esac\nexec '{}' \"$@\"\n",
        real.display()
    );
    pg_worker_core::executable_test_support::write_script(tools, "git", &script);
    let dirs = std::iter::once(tools.to_path_buf()).chain(std::env::split_paths(&path));
    child.env("PATH", std::env::join_paths(dirs).unwrap());
}

#[test]
fn a_repository_read_has_the_shared_limit_and_ends_at_the_deadline_handed_down() {
    let tools = tempfile::tempdir().unwrap();
    if !support::isolated_test(|child| slow_git(child, tools.path(), "sleep 4")) {
        return;
    }
    let (tmp, repo, trees) = support::fixture();
    let policy = Policy::load().unwrap();
    // Four seconds is a slow host, not a fault.
    assert!(!policy.protects_repo(&repo).unwrap());
    let target = trees.join("clean/target");
    let state = Some(tmp.path());
    let began = Instant::now();
    let end = Some(began + Duration::from_secs(1));
    let removal = remove_until(&target, Some(&repo), state, "fixture", end, || {
        fs::remove_dir_all(&target)
    });
    assert_eq!(removal.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(began.elapsed() < Duration::from_secs(3));
    assert!(target.exists());
    // Once the deadline has passed nothing is unlinked, with or without a read.
    let bare = tmp.path().join("bare");
    fs::create_dir(&bare).unwrap();
    let passed = Some(Instant::now());
    let removal = remove_until(&bare, None, state, "fixture", passed, || {
        fs::remove_dir(&bare)
    });
    assert_eq!(removal.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(bare.exists());
}

#[test]
fn a_maintenance_removal_is_timed_after_its_last_read() {
    let tools = tempfile::tempdir().unwrap();
    let slow = tools.path().join("slow");
    let delay = format!("[ -e '{}' ] && sleep 60", slow.display());
    if !support::isolated_test(|child| {
        slow_git(child, tools.path(), &delay);
        child.env("PG_FIXTURE_SLOW", &slow);
    }) {
        return;
    }
    let slow = std::env::var_os("PG_FIXTURE_SLOW").unwrap();
    let (tmp, repo, trees) = support::fixture();
    let cache = trees.join("clean/target");
    let later = SystemTime::now() + Duration::from_secs(25 * 3600);
    let timed = Cell::new(0);
    let began = Instant::now();
    // The proof is taken, then Git turns slow: the read before the unlink runs out of time.
    let report = sweep_checked_in(
        &repo,
        &trees,
        &Guards::default(),
        later,
        0,
        Thresholds::default(),
        true,
        Some(tmp.path()),
        Some(began + Duration::from_secs(5)),
        &|| timed.set(timed.get() + 1),
        |tree| {
            if tree.ends_with("clean") {
                fs::write(&slow, "")?;
            }
            Ok(tree.ends_with("clean"))
        },
    )
    .unwrap();
    assert!(began.elapsed() < Duration::from_secs(20), "{report:?}");
    assert!(cache.exists(), "{report:?}");
    assert_eq!(timed.get(), 0, "{report:?}");
}
