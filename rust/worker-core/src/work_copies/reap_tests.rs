use super::super::checkout_path;
use super::{verify_disposable, CopyState, WorkCopy};
use crate::{git::git, testutil, work_disks::CheckoutKind, workspace_launch::git_worktree_path};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// Owner-ended partial clones can be recovered only if they contain no unique data.
#[test]
fn round2_reaps_only_empty_ended_unborn_clones() {
    let (source, _) = testutil::repo();
    let layout = tempfile::tempdir().unwrap();
    let root = git_worktree_path(&layout.path().canonicalize().unwrap());
    let tree = root.join("sample/review/partial");
    std::fs::create_dir_all(&tree).unwrap();
    git(&tree, &["init", "--quiet"]).unwrap();
    let mut row = WorkCopy {
        host: "fixture".into(),
        project: "sample".into(),
        path: checkout_path(&tree).unwrap(),
        repository: Some(source.path().into()),
        kind: CheckoutKind::Review,
        run_id: None,
        item_keys: vec![],
        head: None,
        creation_head: None,
        state: CopyState::Orphan,
        size_bytes: 0,
        last_use: 0,
        present: true,
    };
    assert!(verify_disposable(&row, std::slice::from_ref(&root)).is_err());
    row.state = CopyState::Ended;
    verify_disposable(&row, std::slice::from_ref(&root)).unwrap();
    testutil::write(&tree, "local.txt", "keep this");
    assert!(verify_disposable(&row, std::slice::from_ref(&root)).is_err());
    git(&tree, &["add", "local.txt"]).unwrap();
    assert!(verify_disposable(&row, &[root]).is_err());
}

/// A registered clone can be reaped only after it ends and has no unique commits.
#[test]
fn reap_checks_live_state_and_refuses_an_unpushed_commit() {
    let (source, original) = testutil::repo();
    let layout = tempfile::tempdir().unwrap();
    let tree = layout.path().join("sample/review/checkout");
    std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
    git(
        source.path(),
        &[
            "clone",
            "--quiet",
            "--shared",
            "--",
            source.path().to_str().unwrap(),
            tree.to_str().unwrap(),
        ],
    )
    .unwrap();
    let root = git_worktree_path(&layout.path().canonicalize().unwrap());
    let roots = [root];
    let mut row = WorkCopy {
        host: "fixture".into(),
        project: "sample".into(),
        path: checkout_path(&tree).unwrap(),
        repository: Some(git_worktree_path(&source.path().canonicalize().unwrap())),
        kind: CheckoutKind::Review,
        run_id: None,
        item_keys: Vec::new(),
        head: Some(original.clone()),
        creation_head: Some(original),
        state: CopyState::Live,
        size_bytes: 0,
        last_use: 0,
        present: true,
    };
    assert!(verify_disposable(&row, &roots)
        .unwrap_err()
        .to_string()
        .contains("still live"));
    row.state = CopyState::Ended;
    verify_disposable(&row, &roots).unwrap();
    testutil::write(&row.path, "local.txt", "private change\n");
    testutil::commit_all(&row.path, "only in this checkout");
    assert!(verify_disposable(&row, &roots)
        .unwrap_err()
        .to_string()
        .contains("unpushed"));
    assert!(row.path.join("local.txt").exists());

    git(
        source.path(),
        &[
            "fetch",
            "--no-tags",
            "--",
            row.path.to_str().unwrap(),
            "HEAD:refs/remotes/origin/lane",
        ],
    )
    .unwrap();
    verify_disposable(&row, &[layout.path().into()]).unwrap();

    let published = git(&row.path, &["rev-parse", "HEAD"]).unwrap();
    git(
        source.path(),
        &["update-ref", "refs/heads/alpha", &published],
    )
    .unwrap();
    git(
        source.path(),
        &["update-ref", "-d", "refs/remotes/origin/lane"],
    )
    .unwrap();
    verify_disposable(&row, &[layout.path().into()]).unwrap();

    testutil::write(&row.path, "draft.txt", "unpublished change\n");
    let unpublished = testutil::commit_all(&row.path, "unpublished draft");
    git(&row.path, &["tag", "draft", &unpublished]).unwrap();
    git(&row.path, &["checkout", "--detach", &published]).unwrap();
    git(&row.path, &["branch", "-f", "main", &published]).unwrap();
    assert!(verify_disposable(&row, &[layout.path().into()])
        .unwrap_err()
        .to_string()
        .contains("unpushed"));

    // Removing the tag leaves the abandoned commit only in the clone's reflogs.
    git(&row.path, &["tag", "-d", "draft"]).unwrap();
    assert!(verify_disposable(&row, &[layout.path().into()])
        .unwrap_err()
        .to_string()
        .contains("unpushed"));
    git(
        source.path(),
        &[
            "fetch",
            "--",
            row.path.to_str().unwrap(),
            &format!("{unpublished}:refs/heads/draft"),
        ],
    )
    .unwrap();
    verify_disposable(&row, &[layout.path().into()]).unwrap();
}

#[test]
fn a_placement_skips_hot_drives_in_order_and_refuses_an_all_hot_host() {
    use crate::{disk_runtime::DiskSpace, work_disks, writer_start};

    let mounts = std::env::join_paths(["/preferred", "/fallback"]).unwrap();
    let select = |fallback_free| {
        let lookup = |key: &str| match key {
            work_disks::WORKTREE_MOUNTS => Some(mounts.clone()),
            "PLANGRAPH_WORKTREE_DRIVE_POLICY" => Some("ordered:8:8".into()),
            _ => None,
        };
        writer_start::next_work_drive(
            &lookup,
            &[],
            writer_start::Intent::Ask,
            |drive: &std::path::Path| {
                Ok(DiskSpace {
                    free: (if drive.ends_with("preferred") {
                        14
                    } else {
                        fallback_free
                    }) << 30,
                    total: 100 << 30,
                })
            },
        )
    };
    assert!(select(15).unwrap().unwrap().0.starts_with("/fallback"));
    assert!(select(14).unwrap_err().to_string().contains("high-water"));
}

/// Source branches and tags retain the extra refs in a clone of an older revision.
#[test]
fn beta_regression_pristine_clone_of_older_revision_is_disposable() {
    let (source, creation_head) = testutil::repo();
    testutil::write(source.path(), "advanced.txt", "advanced\n");
    let newer = testutil::commit_all(source.path(), "advance default branch");
    git(source.path(), &["checkout", "--detach", &newer]).unwrap();
    testutil::write(source.path(), "released.txt", "released\n");
    let released = testutil::commit_all(source.path(), "create tag-only history");
    git(source.path(), &["tag", "release", &released]).unwrap();
    git(source.path(), &["checkout", "main"]).unwrap();
    let (_layout, root, row) = terminal_clone(source.path(), &creation_head);
    verify_disposable(&row, &[root]).unwrap();
}

/// Keep the temporary layout alive while exercising a terminal clone.
fn terminal_clone(
    source: &std::path::Path,
    creation_head: &str,
) -> (tempfile::TempDir, std::path::PathBuf, WorkCopy) {
    let layout = tempfile::tempdir().unwrap();
    let tree = layout.path().join("sample/review/checkout");
    std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
    git(
        source,
        &[
            "clone",
            "-q",
            "--shared",
            "--",
            source.to_str().unwrap(),
            tree.to_str().unwrap(),
        ],
    )
    .unwrap();
    git(&tree, &["checkout", "--detach", creation_head]).unwrap();
    let row = WorkCopy {
        host: "fixture".into(),
        project: "sample".into(),
        path: crate::workspace_launch::git_worktree_path(&tree.canonicalize().unwrap()),
        repository: Some(source.into()),
        kind: CheckoutKind::Review,
        run_id: None,
        item_keys: Vec::new(),
        head: Some(creation_head.into()),
        creation_head: Some(creation_head.into()),
        state: CopyState::Ended,
        size_bytes: 0,
        last_use: 0,
        present: true,
    };
    let root = crate::workspace_launch::git_worktree_path(&layout.path().canonicalize().unwrap());
    (layout, root, row)
}

/// Read-only checkout verification preserves the age proof in preview and apply.
#[cfg(target_os = "linux")]
#[test]
fn disposable_clone_pass_reclaims_an_idle_clone_and_keeps_a_nested_project() {
    use std::{
        fs, io,
        os::unix::ffi::OsStringExt,
        path::Path,
        time::{Duration, Instant, SystemTime},
    };

    fn age(path: &Path, before: SystemTime) {
        let metadata = fs::symlink_metadata(path).unwrap();
        if metadata.is_dir() {
            for child in fs::read_dir(path).unwrap() {
                age(&child.unwrap().path(), before);
            }
        }
        if !metadata.is_symlink() {
            fs::File::open(path).unwrap().set_modified(before).unwrap();
        }
    }

    let (source, base) = testutil::repo();
    for protected in [true, false] {
        let (layout, root, row) = terminal_clone(source.path(), &base);
        // Reset the stat cache without changing tracked data, so status would refresh the index.
        for entry in fs::read_dir(&row.path).unwrap().flatten() {
            if entry.file_type().unwrap().is_file() {
                let contents = fs::read(entry.path()).unwrap();
                fs::write(entry.path(), contents).unwrap();
            }
        }
        if protected {
            fs::write(row.path.join(".git/info/exclude"), "notes-*\n").unwrap();
            let nested = std::ffi::OsString::from_vec(b"notes-basic-analysis-\xff".to_vec());
            fs::write(row.path.join(nested), "keep").unwrap();
        }
        let cutoff = SystemTime::now() - crate::disk_hygiene::HYGIENE_IDLE;
        age(&row.path, cutoff - Duration::from_secs(60));
        let end = Instant::now() + Duration::from_secs(30);
        let guard = |path: &Path| crate::disk_hygiene::idle_tree(path, cutoff, end);
        let none = None::<fn(&WorkCopy) -> io::Result<u64>>;
        let report = super::reap_candidates(
            std::slice::from_ref(&row),
            std::slice::from_ref(&root),
            end,
            guard,
            none,
        );
        assert_eq!(report.actions.len(), usize::from(!protected), "{report:?}");
        let apply = |fresh: &WorkCopy| {
            super::remove_disposable(
                fresh,
                std::slice::from_ref(&root),
                Some(layout.path()),
                end,
                guard,
                &|| true,
            )?;
            Ok(fresh.size_bytes)
        };
        let report = super::reap_candidates(
            std::slice::from_ref(&row),
            std::slice::from_ref(&root),
            end,
            guard,
            Some(apply),
        );
        assert_eq!(row.path.exists(), protected, "{report:?}");
    }
}

/// A clean clone can acquire either working changes or an unpublished commit during inventory.
#[test]
fn beta_regression_reaper_rechecks_after_process_inventory() {
    use std::time::{Duration, Instant};
    let (source, base) = testutil::repo();
    for commit in [false, true] {
        let (layout, root, row) = terminal_clone(source.path(), &base);
        let result = super::remove_disposable(
            &row,
            &[root],
            Some(layout.path()),
            Instant::now() + Duration::from_secs(30),
            |path| {
                testutil::write(path, "new-work.txt", "new work\n");
                if commit {
                    testutil::commit_all(path, "new work during inventory");
                }
                Ok(true)
            },
            &|| true,
        );
        assert!(result.unwrap_err().to_string().contains(if commit {
            "unpushed"
        } else {
            "working changes"
        }));
        assert!(row.path.join("new-work.txt").exists());
    }
}

/// Failure to establish process ownership is evidence to keep the checkout.
#[test]
fn round3_reaper_retains_clone_after_inventory_error() {
    use std::{
        io,
        time::{Duration, Instant},
    };
    let (source, base) = testutil::repo();
    let (layout, root, row) = terminal_clone(source.path(), &base);
    let error = super::remove_disposable(
        &row,
        &[root],
        Some(layout.path()),
        Instant::now() + Duration::from_secs(30),
        |_| Err(io::Error::other("fixture process inventory incomplete")),
        &|| true,
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "fixture process inventory incomplete");
    assert!(row.path.join(".git").is_dir());
}

/// A dry run reports only clones that process inventory allows removing.
#[test]
fn reaper_dry_run_requires_process_inventory() {
    use std::{
        io,
        time::{Duration, Instant},
    };
    let (source, base) = testutil::repo();
    let (layout, root, row) = terminal_clone(source.path(), &base);
    let none = None::<fn(&WorkCopy) -> io::Result<u64>>;
    let plan = |can_remove: fn(&std::path::Path) -> io::Result<bool>| {
        super::reap_candidates(
            std::slice::from_ref(&row),
            std::slice::from_ref(&root),
            Instant::now() + Duration::from_secs(30),
            can_remove,
            none,
        )
    };
    let allowed = plan(|_| Ok(true));
    assert_eq!(allowed.actions.len(), 1);
    assert!(allowed.actions[0].starts_with("would-remove "));
    let denied = plan(|_| Ok(false));
    assert!(denied.actions.is_empty());
    assert_eq!(denied.skipped.len(), 1);
    assert!(denied.skipped[0].contains("process inventory protects checkout"));
    let unavailable = plan(|_| Err(io::Error::other("fixture process inventory incomplete")));
    assert!(unavailable.actions.is_empty());
    assert_eq!(unavailable.skipped.len(), 1);
    assert!(unavailable.skipped[0].contains("fixture process inventory incomplete"));
    assert!(row.path.join(".git").is_dir());
    assert!(!layout.path().join("cleanup.ndjson").exists());
}

/// A process inventory that runs past the budget prevents cleanup before journaling starts.
#[test]
fn reaper_stops_before_journaling_when_inventory_exhausts_the_budget() {
    use std::time::{Duration, Instant};
    let (source, base) = testutil::repo();
    let (layout, root, row) = terminal_clone(source.path(), &base);
    let ran_inventory = std::cell::Cell::new(false);
    let end = Instant::now() + Duration::from_secs(2);
    let error = super::remove_disposable(
        &row,
        &[root],
        Some(layout.path()),
        end,
        |_| {
            ran_inventory.set(true);
            std::thread::sleep(end.saturating_duration_since(Instant::now()));
            Ok(true)
        },
        &|| true,
    )
    .unwrap_err();
    assert!(ran_inventory.get());
    assert!(row.path.join(".git").is_dir());
    assert!(!layout.path().join("cleanup.ndjson").exists());
    assert_eq!(
        error.to_string(),
        "cleanup budget or process inventory protects checkout"
    );
}

/// A clean clone with a stash or other custom ref still contains local commits.
#[test]
fn round_two_ref_only_work_prevents_reaping() {
    let (source, base) = testutil::repo();
    for reference in ["refs/stash", "refs/notes/fixture", "refs/custom/fixture"] {
        let (_layout, root, row) = terminal_clone(source.path(), &base);
        testutil::write(&row.path, "draft.txt", "fixture draft\n");
        let draft = testutil::commit_all(&row.path, "draft");
        git(&row.path, &["update-ref", reference, &draft]).unwrap();
        git(&row.path, &["checkout", "--detach", &base]).unwrap();
        assert!(verify_disposable(&row, &[root])
            .unwrap_err()
            .to_string()
            .contains("unpushed"));
    }
}

/// A removal that may not be timed does not happen.
#[test]
fn a_refused_last_step_keeps_the_clone() {
    let (source, base) = testutil::repo();
    let (layout, root, row) = terminal_clone(source.path(), &base);
    let end = Instant::now() + Duration::from_secs(60);
    let refused = super::remove_disposable(
        &row,
        &[root],
        Some(layout.path()),
        end,
        |_| Ok(true),
        &|| false,
    );
    assert_eq!(refused.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    assert!(row.path.join(".git").is_dir());
}

/// Only an ended checkout that is gone from a directory that still stands counts as removed.
#[test]
fn a_gone_checkout_is_told_apart_from_an_unmounted_drive_and_a_live_run() {
    let (source, base) = testutil::repo();
    let (_layout, _, row) = terminal_clone(source.path(), &base);
    assert!(!super::removal_unrecorded(&row));
    std::fs::remove_dir_all(&row.path).unwrap();
    assert!(super::removal_unrecorded(&row));
    let live = WorkCopy {
        state: CopyState::Live,
        ..row.clone()
    };
    assert!(!super::removal_unrecorded(&live));
    let unmounted = WorkCopy {
        path: row.path.join("below/gone"),
        ..row.clone()
    };
    assert!(!super::removal_unrecorded(&unmounted));
}

/// Needs the registry fixture database.
#[test]
fn a_removal_a_stopped_process_left_unrecorded_is_recorded_on_the_next_pass() {
    let Some(dsn) = super::super::store::registry_test_dsn() else {
        eprintln!("SKIP work-copy lifecycle fixture: test DSN is unset");
        return;
    };
    let host = crate::run::record::new_run_id();
    let mut registry = super::super::Registry::connect(&dsn).unwrap();
    let (source, base) = testutil::repo();
    let (_layout, _, mut row) = terminal_clone(source.path(), &base);
    row.host = host.clone();
    let path = row.path.clone();
    registry.created(row, || Ok(())).unwrap();
    registry.observe(&host, &path, CopyState::Ended).unwrap();
    std::fs::remove_dir_all(&path).unwrap();
    super::record_removals(&mut registry, &host).unwrap();
    let rows = registry.local_copies(&host).unwrap();
    assert!(!rows[0].present, "{rows:?}");
}

/// The Git of a clone verification that never returns: the process is ended from its watchdog.
#[cfg(target_os = "linux")]
#[test]
fn the_hard_stop_ends_a_clone_verification_that_never_returns() {
    const CHILD: &str = "PG_HYGIENE_HARD_STOP_CHILD";
    let name = std::thread::current().name().unwrap().to_owned();
    if let Some(state) = std::env::var_os(CHILD).map(PathBuf::from) {
        let (source, base) = testutil::repo();
        let (_layout, root, row) = terminal_clone(source.path(), &base);
        std::fs::write(state.join("slow"), "").unwrap();
        let now = Instant::now();
        let second = Duration::from_secs(1);
        crate::hygiene_watchdog::watch(state.clone(), Duration::ZERO, now + second, second);
        crate::hygiene_watchdog::stage("work_copies");
        let end = now + Duration::from_secs(3600);
        let free = |_: &std::path::Path| Ok(true);
        let _ = super::remove_disposable(&row, &[root], Some(&state), end, free, &|| true);
        panic!("the verification returned");
    }
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .unwrap();
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *status*) [ -e '{}' ] && sleep 60;; esac\nexec '{}' \"$@\"\n",
        state.join("slow").display(),
        real.display()
    );
    crate::executable_test_support::write_script(tmp.path(), "git", &script);
    let dirs = std::iter::once(tmp.path().to_path_buf()).chain(std::env::split_paths(&path));
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args(["--exact", &name, "--nocapture"])
        .env(CHILD, &state);
    child
        .env("PATH", std::env::join_paths(dirs).unwrap())
        .env("TMPDIR", tmp.path());
    let began = Instant::now();
    let output = crate::host_command::capture(&mut child, Duration::from_secs(40)).unwrap();
    assert!(began.elapsed() < Duration::from_secs(20));
    assert!(output.status.success(), "{output:?}");
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(printed.contains("\"hard_stop\":true"), "{printed}");
    let journal = std::fs::read_to_string(state.join("disk-hygiene.ndjson")).unwrap();
    assert!(journal.contains("\"stage\":\"work_copies\""), "{journal}");
}
