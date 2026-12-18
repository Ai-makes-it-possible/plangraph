use super::{discover, store::registry_test_dsn, CopyState, Registry, WorkCopy};
use crate::testutil::repo;
use crate::work_disks::CheckoutKind;

/// Discovery uses the same path identity as new registrations.
#[test]
fn discover_registers_only_git_checkouts_at_managed_depth() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("sample/runs");
    std::fs::create_dir_all(&runs).unwrap();
    let (source, head) = repo();
    let tree = runs.join("attempt");
    crate::git::git(
        source.path(),
        &[
            "worktree",
            "add",
            "--detach",
            "--",
            tree.to_str().unwrap(),
            &head,
        ],
    )
    .unwrap();
    std::fs::create_dir(runs.join("ordinary")).unwrap();
    let rows = discover(root.path(), "test-host").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].project, "sample");
    assert_eq!(rows[0].path, super::checkout_path(&tree).unwrap());
    assert_eq!(rows[0].head, Some(head));
    assert_eq!(rows[0].state, CopyState::Orphan);
}

/// Check that reconciling a used checkout refreshes its head without losing ownership.
#[test]
fn postgres_tracks_creation_use_removal_and_vanishing_across_connections() {
    let Some(dsn) = registry_test_dsn() else {
        eprintln!("SKIP work-copy lifecycle fixture: test DSN is unset");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (source, head) = repo();
    let runs = dir.path().join("sample/runs");
    std::fs::create_dir_all(&runs).unwrap();
    let run_id = crate::run::record::new_run_id();
    let path = runs.join(&run_id);
    let host = run_id.as_str();
    let mut creator = Registry::connect(&dsn).unwrap();
    let mut reader = Registry::connect(&dsn).unwrap();
    creator
        .created(
            WorkCopy {
                host: host.into(),
                project: "sample".into(),
                path: path.clone(),
                repository: Some(source.path().into()),
                kind: CheckoutKind::Runs,
                run_id: Some(run_id.clone()),
                item_keys: vec!["sample:ITEM".into()],
                head: None,
                creation_head: None,
                state: CopyState::Live,
                size_bytes: 0,
                last_use: 0,
                present: true,
            },
            || {
                crate::git::git(
                    source.path(),
                    &[
                        "worktree",
                        "add",
                        "--detach",
                        "--",
                        path.to_str().unwrap(),
                        &head,
                    ],
                )
                .map_err(std::io::Error::other)
            },
        )
        .unwrap();
    let row = reader.run_copies(&run_id).unwrap().pop().unwrap();
    assert_eq!(row.head.as_deref(), Some(head.as_str()));
    assert_eq!(row.host, host);
    assert_eq!(row.item_keys, ["sample:ITEM"]);
    assert!(creator
        .reap_ended(host, &path, |_| -> std::io::Result<()> {
            panic!("live row must never be reaped")
        })
        .is_err());
    crate::git::git(
        &path,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "checkout used outside the launcher",
        ],
    )
    .unwrap();
    let new_head = super::head(&path).unwrap();
    assert_ne!(new_head, head);
    assert!(reader.reconcile(host, &[dir.path()]).unwrap().is_empty());
    let row = reader.run_copies(&run_id).unwrap().pop().unwrap();
    assert_eq!(row.head.as_deref(), Some(new_head.as_str()));
    assert_eq!(row.creation_head.as_deref(), Some(head.as_str()));
    assert_eq!(row.state, CopyState::Live);
    assert_eq!(row.item_keys, ["sample:ITEM"]);
    creator.observe(host, &path, CopyState::Ended).unwrap();
    let row = reader.run_copies(&run_id).unwrap().pop().unwrap();
    assert_eq!(row.state, CopyState::Ended);
    assert!(row.last_use > 0 && row.size_bytes > 0);
    creator
        .removed(host, &path, || {
            crate::git::git(
                source.path(),
                &["worktree", "remove", "--", path.to_str().unwrap()],
            )
            .map_err(std::io::Error::other)
        })
        .unwrap();
    assert!(reader.run_copies(&run_id).unwrap().is_empty());
    assert!(reader
        .list()
        .unwrap()
        .iter()
        .any(|row| row.path == path && !row.present && row.state == CopyState::Ended));

    crate::git::git(
        source.path(),
        &[
            "worktree",
            "add",
            "--detach",
            "--",
            path.to_str().unwrap(),
            &head,
        ],
    )
    .unwrap();
    let orphan = reader
        .reconcile(host, &[dir.path()])
        .unwrap()
        .pop()
        .unwrap();
    assert!(orphan.present && orphan.state == CopyState::Orphan);
    std::fs::remove_dir_all(&path).unwrap();
    let vanished = reader
        .reconcile(host, &[dir.path()])
        .unwrap()
        .pop()
        .unwrap();
    assert!(!vanished.present && vanished.state == CopyState::Orphan);
}

/// An owner can end an interrupted checkout before Git creates its first commit.
#[test]
fn round2_postgres_ends_a_checkout_with_unborn_head() {
    let Some(dsn) = registry_test_dsn() else {
        eprintln!("SKIP work-copy lifecycle fixture: test DSN is unset");
        return;
    };
    let fixture = tempfile::tempdir().unwrap();
    let path = fixture.path().join("partial");
    std::fs::create_dir(&path).unwrap();
    let (source, _) = repo();
    let host = crate::run::record::new_run_id();
    let mut registry = Registry::connect(&dsn).unwrap();
    registry
        .created(
            WorkCopy {
                host: host.clone(),
                project: "fixture".into(),
                path: path.clone(),
                repository: Some(source.path().into()),
                kind: CheckoutKind::Review,
                run_id: None,
                item_keys: vec![],
                head: None,
                creation_head: None,
                state: CopyState::Live,
                size_bytes: 0,
                last_use: 0,
                present: true,
            },
            || crate::git::git(&path, &["init", "--quiet"]).map_err(std::io::Error::other),
        )
        .unwrap();
    assert_eq!(
        registry.local_copies(&host).unwrap()[0].state,
        CopyState::Orphan
    );
    registry.observe(&host, &path, CopyState::Ended).unwrap();
    let row = registry.local_copies(&host).unwrap().pop().unwrap();
    assert_eq!(row.state, CopyState::Ended);
    assert_eq!(row.head, None);
}
