use super::push_with_receipt::{Pending, LOCAL_HOOK_DECLINED};
use super::*;
use std::cell::Cell;

const TARGET: &str = "refs/heads/lane/fixture";

/// Supply a real green lane receipt and control the remote observations independently.
fn fixture() -> (tempfile::TempDir, String) {
    let repo = tempfile::tempdir().unwrap();
    for args in [
        vec!["init", "-q"],
        vec!["commit", "--allow-empty", "-qm", "fixture"],
    ] {
        assert!(crate::git_test_support::command(repo.path())
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let head = object_id(repo.path(), "HEAD").unwrap();
    super::super::publish(
        repo.path(),
        &head,
        &[super::super::Check {
            label: "fixture".into(),
            rc: 0,
            seconds: 0.0,
        }],
    )
    .unwrap();
    (repo, head)
}

/// A hook decline permits one effective replay whether or not the immediate read-back worked.
#[test]
fn pending_publication_retries_a_declined_hook_after_reload() {
    for lose_read in [false, true] {
        let (repo, head) = fixture();
        let declined = Cell::new(false);
        let applied = Cell::new(false);
        let mut lost_read = false;
        let desired = format!(
            "{head}\t{TARGET}\n{}\t{}\n",
            local_green_receipt(repo.path(), &head).unwrap(),
            receipt_ref_for(TARGET)
        );
        let mut run = |args: &[&str]| {
            if args[0] == "remote" {
                return Ok("fixture".to_owned());
            }
            if args[0] == "ls-remote" {
                if std::mem::take(&mut lost_read) {
                    return Err("read-back unavailable".into());
                }
                return Ok(if applied.get() {
                    desired.clone()
                } else {
                    String::new()
                });
            }
            assert!(args.contains(&"push"), "{args:?}");
            assert!(!args.contains(&"--porcelain"), "{args:?}");
            if !declined.replace(true) {
                lost_read = lose_read;
                return Err(format!("{LOCAL_HOOK_DECLINED}fixture"));
            }
            assert!(!applied.replace(true), "duplicate push");
            Ok(String::new())
        };
        let mut pending = Pending::bind(repo.path(), &head, TARGET, &mut run).unwrap();
        let mut saved = Vec::new();
        let refusal = pending
            .publish(
                repo.path(),
                &head,
                TARGET,
                &mut run,
                || Ok(()),
                |pending| {
                    saved = serde_json::to_vec(pending).unwrap();
                    Ok(())
                },
            )
            .unwrap_err();
        assert_eq!(
            refusal.starts_with("publication pending:"),
            lose_read,
            "{refusal}"
        );
        assert!(!applied.get());
        let mut pending: Pending = serde_json::from_slice(&saved).unwrap();
        pending
            .publish(repo.path(), &head, TARGET, &mut run, || Ok(()), |_| Ok(()))
            .unwrap();
        assert!(applied.get());
        pending
            .publish(
                repo.path(),
                &head,
                TARGET,
                run,
                || panic!("duplicate preflight"),
                |_| panic!("duplicate save"),
            )
            .unwrap();
    }
}

/// Unavailable or changed authority and an unprovable fast-forward park the saved intent.
#[test]
fn pending_publication_parks_uncertain_pre_push_observations() {
    let (repo, head) = fixture();
    let checks = crate::worktree::fast_check_stamp(repo.path(), &head).unwrap();
    for failure in [
        "unreachable",
        "endpoint",
        "non-fast-forward",
        "after-preflight",
        "stamp",
    ] {
        let old = if failure == "non-fast-forward" {
            format!("{}\t{TARGET}\n", "b".repeat(40))
        } else {
            String::new()
        };
        let mut pending = Pending::bind(repo.path(), &head, TARGET, |args| {
            Ok(if args[0] == "remote" {
                "fixture".into()
            } else {
                old.clone()
            })
        })
        .unwrap();
        let ready = Cell::new(false);
        if failure == "stamp" {
            std::fs::remove_file(&checks).unwrap();
        }
        let error = pending
            .publish(
                repo.path(),
                &head,
                TARGET,
                |args| match args[0] {
                    "remote" if failure == "endpoint" => Ok("changed".into()),
                    "remote" => Ok("fixture".into()),
                    "ls-remote" if failure == "unreachable" || ready.get() => {
                        Err("fixture unavailable".into())
                    }
                    "ls-remote" => Ok(old.clone()),
                    _ => panic!("unexpected Git effect {args:?}"),
                },
                || {
                    assert_eq!(failure, "after-preflight");
                    ready.set(true);
                    Ok(())
                },
                |_| panic!("unexpected save"),
            )
            .unwrap_err();
        assert!(
            error.starts_with("publication pending:"),
            "{failure}: {error}"
        );
    }
}

/// Git may return refs with a matching suffix; only the exact requested names count.
#[test]
fn pending_publication_ignores_suffix_matches() {
    let (repo, head) = fixture();
    let desired = format!(
        "{head}\t{TARGET}\n{}\t{}\n",
        local_green_receipt(repo.path(), &head).unwrap(),
        receipt_ref_for(TARGET)
    );
    let response = format!("{head}\trefs/heads/other/{TARGET}\n{desired}");
    let run = |args: &[&str]| match args[0] {
        "remote" => Ok("fixture".into()),
        "ls-remote" => Ok(response.clone()),
        _ => panic!("unexpected Git effect {args:?}"),
    };
    let mut pending = Pending::bind(repo.path(), &head, TARGET, run).unwrap();
    pending
        .publish(
            repo.path(),
            &head,
            TARGET,
            run,
            || panic!("duplicate preflight"),
            |_| panic!("duplicate save"),
        )
        .unwrap();
}
