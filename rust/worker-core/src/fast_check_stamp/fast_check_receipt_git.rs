use super::tests::{check, tip};
use super::*;
use crate::testutil::{commit_all, repo, write};

#[test]
/// Two separate writers at the same base cannot both reserve one branch on a bare forge.
fn two_hosts_racing_the_same_lane_get_one_new_ref() {
    let (source, base) = repo();
    let temp = tempfile::tempdir().unwrap();
    let forge = temp.path().join("forge.git");
    git(temp.path(), &["init", "--bare", forge.to_str().unwrap()]).unwrap();
    let worktrees = ["first", "second"].map(|name| {
        git(
            temp.path(),
            &["clone", source.path().to_str().unwrap(), name],
        )
        .unwrap();
        let root = temp.path().join(name);
        git(
            &root,
            &["remote", "set-url", "origin", forge.to_str().unwrap()],
        )
        .unwrap();
        publish(&root, &base, &[check("base-checked", 0)]).unwrap();
        root
    });
    let branch = "refs/heads/lane/shared";
    let barrier = std::sync::Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let contenders = worktrees.each_ref().map(|root| {
            let base = &base;
            let barrier = &barrier;
            scope.spawn(move || {
                reserve_lane(
                    root,
                    base,
                    branch,
                    None,
                    || Ok(()),
                    |args| {
                        if args.contains(&"push") {
                            barrier.wait();
                        }
                        git(root, args).map_err(|error| error.to_string())
                    },
                )
            })
        });
        contenders.map(|result| result.join().unwrap())
    });
    let [one, two] = results;
    assert_ne!(one.is_ok(), two.is_ok(), "{one:?} {two:?}");
    assert!(one.err().or_else(|| two.err()).unwrap().contains(branch));
    assert_eq!(git(&forge, &["rev-parse", branch]).unwrap(), base);
}

#[test]
/// Persist intent before the real push and recover when its acknowledgement is lost.
fn a_lost_reservation_reply_can_resume_only_the_intended_head() {
    let (dir, head) = repo();
    let root = dir.path();
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "-q", "--bare"]).unwrap();
    git(
        root,
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    )
    .unwrap();
    publish(root, &head, &[check("fmt", 0)]).unwrap();
    let lane = "refs/heads/lane/x";
    let intent = root.join("intent");
    let run = |args: &[&str]| git(root, args).map_err(|error| error.to_string());
    let error = reserve_lane(
        root,
        &head,
        lane,
        None,
        || std::fs::write(&intent, &head).map_err(|error| error.to_string()),
        |args| {
            if args.contains(&"push") {
                assert_eq!(std::fs::read_to_string(&intent).unwrap(), head);
                run(args)?;
                return Err("lost push reply".into());
            }
            run(args)
        },
    )
    .unwrap_err();
    assert!(error.contains("lost push reply"), "{error}");
    let saved = std::fs::read_to_string(intent).unwrap();
    reserve_lane(
        root,
        &head,
        lane,
        Some(&saved),
        || panic!("already saved"),
        run,
    )
    .unwrap();
    git(remote.path(), &["update-ref", lane, &tip(root, &head)]).unwrap();
    assert!(reserve_lane(
        root,
        &head,
        lane,
        Some(&saved),
        || panic!("already saved"),
        run
    )
    .is_err());
}

#[test]
fn fetched_lane_receipt_requires_the_same_canonical_validation() {
    let (dir, head) = repo();
    let root = dir.path();
    write(root, "second.txt", "2\n");
    let other_head = commit_all(root, "second");
    publish(root, &other_head, &[check("fmt", 0)]).unwrap();
    let wrong_head = tip(root, &other_head);
    publish(root, &head, &[check("fmt", 1)]).unwrap();
    let red = tip(root, &head);
    publish(root, &head, &[check("fmt", 0)]).unwrap();
    let valid = tip(root, &head);
    let tree = git(root, &["rev-parse", &format!("{valid}^{{tree}}")]).unwrap();
    let bad_message = receipt_commit(root, &tree, "another message", RECEIPT_IDENTITY).unwrap();
    let blob = git(root, &["rev-parse", &format!("{valid}:{head}")]).unwrap();
    let executable_tree =
        git_stdin(root, &["mktree"], &format!("100755 blob {blob}\t{head}\n")).unwrap();
    let executable =
        receipt_commit(root, &executable_tree, RECEIPT_MESSAGE, RECEIPT_IDENTITY).unwrap();

    let reader = tempfile::tempdir().unwrap();
    let reader = reader.path();
    git(reader, &["init", "-q"]).unwrap();
    git(reader, &["remote", "add", "origin", root.to_str().unwrap()]).unwrap();

    let lane = "refs/heads/lane/x";
    let designated = receipt_ref_for(lane);
    git(root, &["update-ref", lane, &head]).unwrap();
    assert!(
        fetch_lane_receipt(reader, &head, lane).is_err(),
        "lane alone"
    );
    for (receipt, expected, case) in [
        (&valid, true, "canonical green receipt"),
        (&wrong_head, false, "receipt for a different head"),
        (&red, false, "red receipt"),
        (&bad_message, false, "noncanonical commit message"),
        (&executable, false, "executable blob"),
    ] {
        git(root, &["update-ref", &designated, receipt]).unwrap();
        assert_eq!(
            notes_commit_green(root, receipt, Some(&head)).is_ok(),
            expected,
            "{case}"
        );
        assert_eq!(
            fetch_lane_receipt(reader, &head, lane).is_ok(),
            expected,
            "{case}"
        );
        assert_eq!(git(reader, &["for-each-ref"]).unwrap(), "", "{case}");
    }
    // Previously fetched objects and stamps cannot make a split or stale pair green.
    git(reader, &["update-ref", &local_receipt_ref(&head), &valid]).unwrap();
    assert!(green(reader, &head));
    git(root, &["update-ref", &designated, &valid]).unwrap();
    git(root, &["update-ref", "-d", lane]).unwrap();
    assert!(
        fetch_lane_receipt(reader, &head, lane).is_err(),
        "receipt alone"
    );
    git(root, &["update-ref", lane, &other_head]).unwrap();
    assert!(
        fetch_lane_receipt(reader, &head, lane).is_err(),
        "wrong lane head"
    );
    assert!(!reader.join(".git/FETCH_HEAD").exists());
    assert_eq!(
        git(reader, &["for-each-ref", "--format=%(refname)"]).unwrap(),
        local_receipt_ref(&head)
    );
}

fn push_fixture(root: &Path, head: &str, lane: &str) -> Result<(), String> {
    push_with_receipt(root, head, lane, |args| {
        git(root, args).map_err(|e| e.to_string())
    })
}

#[test]
fn receipt_validation_reads_the_literal_objects_with_replace_refs_present() {
    let (dir, head) = repo();
    let root = dir.path();
    publish(root, &head, &[check("fmt", 0)]).unwrap();
    let valid = tip(root, &head);
    let tree = git(root, &["rev-parse", &format!("{valid}^{{tree}}")]).unwrap();
    let invalid = receipt_commit(root, &tree, "another message", RECEIPT_IDENTITY).unwrap();
    assert!(notes_commit_green(root, &invalid, Some(&head)).is_err());

    git(root, &["replace", &invalid, &valid]).unwrap();
    assert!(notes_commit_green(root, &invalid, Some(&head)).is_err());
    assert!(notes_commit_green(root, &valid, Some(&head)).is_ok());
}

#[test]
fn concurrent_receipt_creation_and_push_for_colliding_legacy_names() {
    let (dir, first) = repo();
    let root = dir.path();
    write(root, "second.txt", "2\n");
    let second = commit_all(root, "second");
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "-q", "--bare"]).unwrap();
    git(
        root,
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    )
    .unwrap();
    let lanes = [("lane/a-b", first.as_str()), ("lane/a/b", second.as_str())];
    let start = std::sync::Barrier::new(lanes.len());
    std::thread::scope(|scope| {
        for (lane, head) in lanes {
            let start = &start;
            scope.spawn(move || {
                start.wait();
                publish(root, head, &[check("fmt", 0)]).unwrap();
                push_fixture(root, head, lane).unwrap();
            });
        }
    });

    for (lane, head) in lanes {
        let remote_head =
            git(remote.path(), &["rev-parse", &format!("refs/heads/{lane}")]).unwrap();
        let receipt = git(remote.path(), &["rev-parse", &receipt_ref_for(lane)]).unwrap();
        assert_eq!(remote_head, head);
        assert_eq!(receipt, tip(root, head));
        notes_commit_green(remote.path(), &receipt, Some(head)).unwrap();
    }
}

#[test]
fn an_overlapping_push_cannot_replace_the_receipt_that_won_the_lane() {
    let (dir, head) = repo();
    let root = dir.path();
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "-q", "--bare"]).unwrap();
    git(
        root,
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    )
    .unwrap();
    let lane = "refs/heads/lane/x";
    let designated = receipt_ref_for(lane);
    publish(root, &head, &[check("older", 0)]).unwrap();
    let older = tip(root, &head);
    let mut newer = None;
    let stale = push_with_receipt(root, &head, lane, |args| {
        if args.contains(&"push") {
            assert!(args.contains(&format!("{older}:{designated}").as_str()));
            publish(root, &head, &[check("newer", 0)]).unwrap();
            newer = Some(tip(root, &head));
            push_fixture(root, &head, lane).unwrap();
        }
        git(root, args).map_err(|e| e.to_string())
    })
    .unwrap_err();
    assert!(stale.contains("stale info"), "{stale}");
    let newer = newer.unwrap();
    assert_ne!(older, newer);
    assert_eq!(git(remote.path(), &["rev-parse", lane]).unwrap(), head);
    assert_eq!(
        git(remote.path(), &["rev-parse", &designated]).unwrap(),
        newer
    );
    push_fixture(root, &head, lane).unwrap();

    // The remote fast-forward check still rejects an older checked head.
    write(root, "second.txt", "2\n");
    let advanced = commit_all(root, "advance");
    publish(root, &advanced, &[check("fmt", 0)]).unwrap();
    let latest = tip(root, &advanced);
    push_fixture(root, &advanced, lane).unwrap();
    assert!(push_fixture(root, &head, lane).is_err());
    assert_eq!(git(remote.path(), &["rev-parse", lane]).unwrap(), advanced);
    assert_eq!(
        git(remote.path(), &["rev-parse", &designated]).unwrap(),
        latest
    );
}
