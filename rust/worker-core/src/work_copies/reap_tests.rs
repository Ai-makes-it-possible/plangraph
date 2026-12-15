use super::{verify_disposable, CopyState, WorkCopy};
use crate::{git::git, testutil, work_disks::CheckoutKind};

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
    let mut row = WorkCopy {
        host: "fixture".into(),
        project: "sample".into(),
        path: tree,
        repository: Some(source.path().into()),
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
    assert!(verify_disposable(&row, &[layout.path().into()])
        .unwrap_err()
        .to_string()
        .contains("still live"));
    row.state = CopyState::Ended;
    verify_disposable(&row, &[layout.path().into()]).unwrap();
    testutil::write(&row.path, "local.txt", "private change\n");
    testutil::commit_all(&row.path, "only in this checkout");
    assert!(verify_disposable(&row, &[layout.path().into()])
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
