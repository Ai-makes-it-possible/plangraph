use super::super::checkout_path;
use super::{verify_disposable, CopyState, WorkCopy};
use crate::{git::git, testutil, work_disks::CheckoutKind, workspace_launch::git_worktree_path};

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
}

#[test]
fn a_placement_skips_hot_drives_in_order_and_refuses_an_all_hot_host() {
    use crate::{disk_runtime::DiskSpace, work_disks};
    use std::ffi::OsStr;

    let mounts = std::env::join_paths(["/preferred", "/fallback"]).unwrap();
    let select = |fallback_free| {
        work_disks::placement_disk_with_policy(
            Some(&mounts),
            None,
            Some(OsStr::new("ordered:8:8")),
            |drive| {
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
