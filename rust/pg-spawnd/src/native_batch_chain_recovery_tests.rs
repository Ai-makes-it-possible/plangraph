//! Exercise review recovery when the base moves or a seat remains pending.
use super::*;

/// A finished rejection is still binding when the checked main ref moves.
#[test]
fn native_batch_keeps_rejection_when_main_moves() {
    isolated(
        "native_batch_keeps_rejection_when_main_moves",
        "pending-reject",
        |actions| {
            let (head, _, stamp) = first_head(actions);
            assert!(matches!(
                actions.review_attempt(&head, &stamp).unwrap(),
                ReviewAttempt::Running { .. }
            ));
            let moved = git(&actions.host.cwd, &["rev-parse", "HEAD"]);
            git(
                &actions.host.cwd,
                &["update-ref", "refs/remotes/origin/main", &moved],
            );
            complete_review(&actions.host.state, "run-rejected");
            assert!(matches!(
                decided(actions.review_attempt(&head, &stamp).unwrap()).verdict,
                Verdict::RequestChanges
            ));
            let vote = chain_record::review_vote(&actions.host.state, &actions.record)
                .unwrap()
                .unwrap();
            assert_eq!(vote.common.state, "request_changes");
            assert_eq!(vote.detail.seats[0].high, 1);
            assert_eq!(review_starts(actions), 1);
        },
    );
}

/// A moved base leaves the first acceptance bound to its original checks.
#[test]
fn native_batch_keeps_old_acceptance_and_rechecks_the_moved_base() {
    isolated(
        "native_batch_keeps_old_acceptance_and_rechecks_the_moved_base",
        "pending-accept-moved",
        |actions| {
            let (head, _, stamp) = first_head(actions);
            let original = actions.record["review_base"].clone();
            assert!(matches!(
                actions.review_attempt(&head, &stamp).unwrap(),
                ReviewAttempt::Running { .. }
            ));
            let moved = move_main(actions);
            complete_review(&actions.host.state, "run-accepted");
            assert!(matches!(
                actions.review_attempt(&head, &stamp),
                Ok(ReviewAttempt::Waiting(reason)) if reason.starts_with("base_stale:")
            ));
            check_vote(actions, &head, 2);
            assert_eq!(
                actions.record["batch_review_receipts"]["run-accepted"]["review_basis"],
                original
            );
            assert_eq!(actions.record["review_base"]["observed_main"], moved);
            assert_eq!(review_starts(actions), 1);
            let reviewed = decided(actions.review_attempt(&head, &stamp).unwrap());
            assert_eq!(reviewed.review, "run-refreshed");
            check_vote(actions, &head, 3);
            assert_eq!(review_starts(actions), 2);
        },
    );
}

#[test]
fn batch_review_restart_with_a_stale_vote_needs_a_reader_of_the_refreshed_basis() {
    isolated_actions(
        "batch_review_restart_with_a_stale_vote_needs_a_reader_of_the_refreshed_basis",
        "pending-accept-moved",
        |mut actions, args| {
            let (head, _, stamp) = first_head(&mut actions);
            actions.bind_review_attempt(4, 1);
            assert!(matches!(
                actions.review_attempt(&head, &stamp).unwrap(),
                ReviewAttempt::Running { .. }
            ));
            let state = actions.host.state.clone();
            let mut stale = chain_record::read::<chain_record::Vote>(&state, "run-fixture")
                .unwrap()
                .unwrap();
            stale.common.attempt += 1;
            stale.common.reason = Some("base_stale: fixture".into());
            stale.detail.waiting[0].reason = "base_stale: fixture".into();
            chain_record::write(&state, &stale).unwrap();
            let moved = move_main(&actions);
            complete_review(&state, "run-accepted");

            let record = commands::read_record(&actions.host.record_path).unwrap();
            let mut resumed = Actions::new(
                actions.host,
                record,
                actions.services,
                &args,
                "lane/fixture".into(),
            );
            resumed.claim = actions.claim;
            resumed.bind_review_attempt(4, 1);
            let reviewed = decided(resumed.review_attempt(&head, &stamp).unwrap());
            assert_eq!(reviewed.review, "run-refreshed");
            assert_eq!(resumed.record["review_base"]["observed_main"], moved);
            check_vote(&resumed, &head, 3);
        },
    );
}

/// A stale basis that cannot be refreshed exhausts the review attempts and ends the native run.
#[test]
fn native_batch_persistently_stale_basis_ends_the_run() {
    isolated_actions(
        "native_batch_persistently_stale_basis_ends_the_run",
        "invalid-command",
        |actions, args| {
            let state = actions.host.state.clone();
            let cwd = actions.host.cwd.clone();
            let record_path = actions.host.record_path.clone();
            let mut moved = false;
            let result = run_command_with_clock(actions, &args, &mut || {
                if !moved {
                    if let Some(write) =
                        chain_record::read_bound::<chain_record::Write>(&state, "run-fixture", None)
                            .unwrap()
                            .filter(|row| row.common.state == "checked")
                    {
                        let head = &write.detail.head;
                        git(
                            &cwd,
                            &[
                                "--git-dir",
                                state.join("origin.git").to_str().unwrap(),
                                "fetch",
                                cwd.to_str().unwrap(),
                                &format!("{head}:refs/heads/main"),
                            ],
                        );
                        git(&cwd, &["update-ref", "refs/remotes/origin/main", head]);
                        let mut common = write.common;
                        common.state = "waiting".into();
                        common.attempt = 1;
                        let reason = "base_stale: fixture";
                        common.reason = Some(reason.into());
                        chain_record::write(
                            &state,
                            &chain_record::Receipt {
                                common,
                                detail: chain_record::Vote {
                                    head: head.clone(),
                                    basis: write.detail.basis,
                                    writer_families: ["openai".into()].into(),
                                    seats: vec![],
                                    waiting: vec![chain_record::WaitingSeat {
                                        seat: "review".into(),
                                        reason: reason.into(),
                                        next_try: chrono::Utc::now(),
                                    }],
                                    witnesses: Default::default(),
                                },
                            },
                        )
                        .unwrap();
                        moved = true;
                    }
                }
                chrono::Utc::now().timestamp_millis()
            });
            assert!(moved);
            let reason = "base_stale: review basis is still moving";
            assert_eq!(result["outcome"], "failed", "{result}");
            assert_eq!(result["step"], "review", "{result}");
            assert_eq!(result["reason"], reason, "{result}");
            let record = commands::read_record(&record_path).unwrap();
            assert_eq!(record["status"], "failed", "{record}");
            assert_eq!(record["reason"], reason, "{record}");
            assert!(record["ended"].is_number(), "{record}");
            let saved: Value = serde_json::from_slice(&fs::read(&args.steps).unwrap()).unwrap();
            let attempts = saved["rows"].as_array().unwrap().iter().filter(|row| {
                row["step"]["type"] == "review" && row["step"]["result"]["reason"] == reason
            });
            assert_eq!(attempts.count(), pg_spawnd::step_runner::REVIEW_TRIES);
            assert!(!state.join("review-starts").exists());
        },
    );
}

pub(super) fn move_main(actions: &Actions) -> String {
    let repo = &actions.host.cwd;
    let base = &actions.services.base;
    let tree = git(repo, &["rev-parse", &format!("{base}^{{tree}}")]);
    let moved = git(
        repo,
        &["commit-tree", &tree, "-p", base, "-m", "main moved"],
    );
    let remote = actions.host.state.join("origin.git");
    git(
        repo,
        &[
            "--git-dir",
            remote.to_str().unwrap(),
            "fetch",
            repo.to_str().unwrap(),
            &format!("{moved}:refs/heads/main"),
        ],
    );
    git(repo, &["update-ref", "refs/remotes/origin/main", &moved]);
    moved
}

/// An older invalid result cannot consume the receipt of a live reviewer.
#[test]
fn native_batch_pending_seat_takes_priority_over_old_invalid_result() {
    isolated(
        "native_batch_pending_seat_takes_priority_over_old_invalid_result",
        "pending-legacy",
        |actions| {
            let (head, _, stamp) = first_head(actions);
            assert!(matches!(
                actions.review_attempt(&head, &stamp).unwrap(),
                ReviewAttempt::Running { .. }
            ));
            let pending = fs::read_dir(&actions.host.reviews)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| {
                    path.file_name()
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .starts_with("late-review-")
                        && path
                            .extension()
                            .is_some_and(|extension| extension == "json")
                })
                .unwrap();
            crate::late_review::save_pending(
                &pending.with_extension("ready.json"),
                &json!({
                    "head":head,"verdict":"no_verdict","reason":"review_tests_unavailable"
                }),
            )
            .unwrap();
            assert!(matches!(
                actions.review_attempt(&head, &stamp).unwrap(),
                ReviewAttempt::Running { .. }
            ));
            assert!(pending.exists());
            complete_review(&actions.host.state, "run-accepted");
            assert!(matches!(
                decided(actions.review_attempt(&head, &stamp).unwrap()).verdict,
                Verdict::Accept
            ));
            assert_eq!(review_starts(actions), 1);
            assert!(!pending.exists());
        },
    );
}

/// The batch command settles a live review in the process that dispatched it.
#[test]
fn native_batch_command_collects_a_running_reviewer() {
    isolated_actions(
        "native_batch_command_collects_a_running_reviewer",
        "pending",
        |actions, args| {
            let state = actions.host.state.clone();
            let finish = std::thread::spawn({
                let state = state.clone();
                move || {
                    assert!(wait_for_saved_review(&state), "review wait was never saved");
                    complete_review(&state, "run-accepted");
                }
            });
            let receipt = run_command(actions, &args);
            finish.join().unwrap();
            assert_ne!(receipt["outcome"], "waiting", "{receipt}");
            check_saved_acceptance(&state);
        },
    );
}

/// A killed batch command resumes its original review with a fresh process.
#[test]
fn native_batch_command_resumes_a_running_reviewer() {
    isolated_actions(
        "native_batch_command_resumes_a_running_reviewer",
        "pending-resume",
        |actions, args| {
            let state = actions.host.state.clone();
            let receipt = run_command(actions, &args);
            assert_ne!(receipt["outcome"], "waiting", "{receipt}");
            check_saved_acceptance(&state);
        },
    );
}

// The fixture relaunches each test by its path relative to the parent module.
fn isolated(name: &str, case: &str, check: impl FnOnce(&mut Actions)) {
    super::isolated(&format!("recovery_tests::{name}"), case, check);
}

fn isolated_actions(
    name: &str,
    case: &str,
    check: impl FnOnce(Actions, pg_spawnd::batch_steps_cli::Args),
) {
    super::isolated_actions(&format!("recovery_tests::{name}"), case, check);
}
