use super::*;

/// Acceptance releases the writer slot and keeps the exact session and checkout for a fix.
#[test]
fn accepted_batch_releases_capacity_and_preserves_its_resume_identity() {
    let checkout = tempfile::tempdir().unwrap();
    let mut driver = fake();
    let record = run(&mut driver, json!({"cwd": checkout.path()}), "brief");

    assert_eq!(record["status"], "completed");
    assert!(record["ended"].is_number());
    assert!(pg_worker_core::run_finished(&record).unwrap());
    assert_eq!(driver.calls, [None]);
    let acceptance = &record["reviews"][0]["head_acceptance"];
    assert_eq!(acceptance["head"], record["final_head"]);
    assert_eq!(acceptance["writer"]["session_id"], "same-session");
    assert_eq!(acceptance["writer"]["cwd"], json!(checkout.path()));

    let session = acceptance["writer"]["session_id"].as_str().unwrap();
    let resumed = run_resume(&mut driver, record.clone(), session, "fix a landing issue");
    assert_eq!(driver.calls, [None, Some("same-session".into())]);
    assert_eq!(resumed["cwd"], record["cwd"]);
    assert_eq!(resumed["final_head"], "final-head-2");
    assert_eq!(resumed["reviews"][0]["head_acceptance"], *acceptance);
}

/// A host cache refusal leaves the accepted head eligible for push-only resume.
#[test]
fn accepted_head_retries_host_cargo_preflight_without_a_writer_or_review() {
    let mut driver = Fake {
        push_failures: 1,
        push_error: Some(concat!(
            "command failed (exit status: 1):\n",
            "  pg-policy build: cargo lease unavailable: OSError: [Errno 30] ",
            "Read-only file system: '/readonly/plangraph/cargo-target.plangraph-lock'\n",
            "error: failed to push some refs"
        )),
        ..fake()
    };
    let blocked = run(&mut driver, json!({}), "brief");
    assert_eq!(blocked["push_pending"], "final-head", "{blocked}");
    assert_eq!(driver.calls, [None]);
    assert_eq!(driver.reviews.len(), 1);

    let mut stale = blocked.clone();
    stale["push_pending"] = json!("other-head");
    let refused = run_resume(&mut driver, stale, "same-session", "retry");
    assert_eq!(refused["status"], "failed", "{refused}");
    assert_eq!(driver.pushed, ["final-head"]);
    assert_eq!(driver.calls, [None]);

    let done = run_resume(&mut driver, blocked, "same-session", "retry");
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["pushed"], "refs/heads/lane/fixture");
    assert!(done["push_pending"].is_null());
    assert_eq!(driver.pushed, ["final-head", "final-head"]);
    assert_eq!(driver.calls, [None]);
    assert_eq!(driver.reviews.len(), 1);
}

/// Recover a legacy marker only with exact checks and seats for the admitted writer.
#[test]
fn follow_up_push_retry_recovers_a_legacy_seated_head() {
    let mut driver = Fake {
        push_failures: 1,
        push_error: Some("cargo push preflight: fixture lease held"),
        ..fake()
    };
    let mut blocked = run(&mut driver, json!({"cwd":"/fixture/worktree"}), "brief");
    assert_eq!(blocked["push_pending"], "final-head");
    blocked["review_status"] = json!(REVIEW_DEFERRED);
    blocked["reviews"][0]["head_acceptance"]["fast_checks"] = blocked["fast_checks"].clone();

    for changed in ["seat", "session", "deferred", "checks-only"] {
        let mut unproven = blocked.clone();
        match changed {
            "seat" => unproven["reviews"][0]["head_acceptance"]["seat_runs"] = json!([""]),
            "session" => {
                unproven["reviews"][0]["head_acceptance"]["writer"]["session_id"] =
                    json!("another-session")
            }
            "deferred" => unproven["review_deferred_head"] = json!("final-head"),
            "checks-only" => unproven["writer_checks_only"] = json!({"head":"final-head"}),
            _ => unreachable!(),
        }
        let refused = run_resume(&mut driver, unproven, "same-session", "retry");
        assert_eq!(refused["status"], "failed", "{changed}: {refused}");
        assert_eq!(driver.pushed, ["final-head"]);
    }

    let resumed = run_resume(&mut driver, blocked, "same-session", "retry");
    assert_eq!(resumed["status"], "completed", "{resumed}");
    assert!(resumed["review_status"].is_null());
    assert_eq!(resumed["pushed"], "refs/heads/lane/fixture");
    assert_eq!(driver.calls, [None]);
    assert_eq!(driver.reviews.len(), 1);
}

/// Observing the exact ref update after a lost reply leaves no push for a retry.
#[test]
#[cfg(unix)]
fn accepted_head_push_hooks_once() {
    use pg_worker_core::{fast_check_stamp as stamp, git_test_support};
    use std::cell::Cell;

    for target in ["refs/heads/lane/fixture", "refs/heads/topic/fixture"] {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path();
        let git = |args: &[&str]| {
            let result = git_test_support::command(repo).args(args).output().unwrap();
            if result.status.success() {
                Ok(String::from_utf8(result.stdout).unwrap().trim().to_owned())
            } else {
                Err(String::from_utf8_lossy(&result.stderr).into_owned())
            }
        };
        git(&["init", "-qb", "main"]).unwrap();
        git(&["init", "--bare", "remote.git"]).unwrap();
        git(&["remote", "add", "origin", "remote.git"]).unwrap();
        git(&["commit", "--allow-empty", "-qm", "fixture"]).unwrap();
        let head = git(&["rev-parse", "HEAD"]).unwrap();
        stamp::publish(
            repo,
            &head,
            &[stamp::Check {
                label: "fixture".into(),
                rc: 0,
                seconds: 0.0,
            }],
        )
        .unwrap();
        pg_worker_core::executable_test_support::write_executable(
            repo.join(".git/hooks/pre-push"),
            "#!/bin/sh\nprintf '%s\\n' hook >>fixture-hooks\n",
        );
        let mut pending =
            stamp::push_with_receipt::Pending::bind(repo, &head, target, git).unwrap();
        let mut durable = pending.clone();
        let hidden_read = Cell::new(false);
        let preflights = Cell::new(0);
        let lost = pending.publish(
            repo,
            &head,
            target,
            |args| {
                if args.first() == Some(&"ls-remote") && hidden_read.replace(false) {
                    return Err("fixture dropped the first read-back".into());
                }
                let output = git(args)?;
                if args.contains(&"push") {
                    hidden_read.set(true);
                    return Err("fixture lost the reply after the remote update".into());
                }
                Ok(output)
            },
            || {
                preflights.set(preflights.get() + 1);
                Ok(())
            },
            |saved| {
                durable = saved.clone();
                Ok(())
            },
        );
        assert!(lost.is_err());
        let mut reloaded = durable;
        for _ in 0..2 {
            reloaded
                .publish(
                    repo,
                    &head,
                    target,
                    git,
                    || panic!("duplicate preflight"),
                    |_| panic!("duplicate attempt"),
                )
                .unwrap();
        }
        assert_eq!(preflights.get(), 1);
        assert_eq!(
            git(&["ls-remote", "--refs", "origin", target]).unwrap(),
            format!("{head}\t{target}")
        );
        let receipt_ref = stamp::receipt_ref_for(target);
        let receipt = git(&["ls-remote", "--refs", "origin", &receipt_ref]).unwrap();
        if stamp::is_lane_target(target) {
            let expected = git(&["rev-parse", &stamp::local_receipt_ref(&head)]).unwrap();
            assert_eq!(receipt, format!("{expected}\t{receipt_ref}"));
        } else {
            assert!(receipt.is_empty());
        }
        assert_eq!(
            std::fs::read_to_string(repo.join("fixture-hooks")).unwrap(),
            "hook\n",
            "{target}"
        );
    }
}

/// Reopening an accepted request preserves it through a missing stamp and another cap refusal.
#[test]
fn saved_push_retry_requires_the_stamp_and_preserves_the_accepted_head() {
    let mut driver = Fake {
        push_failures: 2,
        push_error: Some("protected push refused:\n  cargo_target_cap: fixture cache is full"),
        ..fake()
    };
    let blocked = run(&mut driver, json!({}), "brief");
    assert_eq!(blocked["push_pending"], "final-head", "{blocked}");
    let review = blocked["review"].clone();

    let stamps = std::mem::take(&mut driver.stamped);
    let unstamped = run(&mut driver, blocked, "retry");
    assert_eq!(unstamped["status"], "failed", "{unstamped}");
    assert_eq!(unstamped["push_pending"], "final-head");
    assert!(unstamped["reason"]
        .as_str()
        .unwrap()
        .contains("green stamp"));
    assert_eq!(driver.pushed, ["final-head"]);

    driver.stamped = stamps;
    let still_blocked = run(&mut driver, unstamped, "retry");
    assert_eq!(
        still_blocked["push_pending"], "final-head",
        "{still_blocked}"
    );
    assert_eq!(still_blocked["review"], review);
    assert_eq!(still_blocked["push_failures"].as_array().unwrap().len(), 2);
    assert!(still_blocked["reason"]
        .as_str()
        .unwrap()
        .contains("cargo_target_cap"));

    let done = run(&mut driver, still_blocked, "retry");
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["pushed"], "refs/heads/lane/fixture");
    assert_eq!(done["review"], review);
    assert!(done["push_pending"].is_null());
    assert_eq!(driver.pushed, ["final-head"; 3]);
    assert_eq!(driver.calls, [None]);
    assert_eq!(driver.reviews.len(), 1);
}

#[test]
fn push_gate_fix_turn_without_new_commit_keeps_the_refusal() {
    let mut driver = Fake {
        push_failures: 1,
        head_script: vec!["base", "final-head"],
        ..fake()
    };

    let record = run(&mut driver, json!({}), "brief");

    assert_eq!(record["status"], "failed", "{record}");
    assert_eq!(driver.pushed, ["final-head"]);
    assert_eq!(driver.reviews.len(), 1);
    assert_eq!(record["resumes"], 1);
    let reason = record["reason"].as_str().unwrap();
    assert!(reason.contains("no_commit"));
    assert!(reason.contains("pre-push: fixture scrub hit"));
}

#[test]
fn push_gate_fix_turn_reviews_and_pushes_the_new_commit() {
    let mut driver = Fake {
        push_failures: 1,
        ..fake()
    };

    let record = run(&mut driver, json!({}), "brief");

    assert_eq!(record["status"], "completed", "{record}");
    assert_eq!(driver.calls, [None, Some("same-session".into())]);
    assert!(driver.prompts[1].contains("pre-push: fixture scrub hit"));
    assert_eq!(driver.pushed, ["final-head", "final-head-2"]);
    assert_eq!(driver.stamped, driver.pushed);
    assert_eq!(record["review"]["head"], "final-head-2");
    assert_eq!(record["pushed"], "refs/heads/lane/fixture");
    assert_eq!(
        record["push_failures"][0]["output"],
        "pre-push: fixture scrub hit"
    );
}

#[test]
fn push_gate_fix_turn_stops_with_gate_output_when_the_budget_is_exhausted() {
    let mut driver = Fake {
        push_failures: 99,
        ..fake()
    };

    let record = run(&mut driver, json!({}), "brief");

    assert_eq!(driver.pushed.len(), 3);
    assert_eq!(record["status"], "failed");
    assert_eq!(record["exit_code"], 7);
    assert!(record["reason"]
        .as_str()
        .unwrap()
        .contains("pre-push: fixture scrub hit"));
    assert_eq!(record["push_failures"].as_array().unwrap().len(), 3);
    assert_eq!(record["final_head"], "final-head-3");
    assert!(record["pushed"].is_null());
}

/// An explicit reopen retains incident history and gives the new attempt a fresh budget.
#[test]
fn reopening_preserves_push_refusals_and_resets_the_retry_budget() {
    let mut record = json!({});
    for _ in 0..3 {
        push_failure(&mut record, "old", "refused");
    }
    clear_ended(&mut record, RESUME_REOPEN_FIELDS);
    assert_eq!(record["push_failures"].as_array().unwrap().len(), 3);
    assert_eq!(push_failure(&mut record, "new", "refused again"), 1);
    assert_eq!(record["push_failures"].as_array().unwrap().len(), 4);
}
