//! Exercise the earliest seat deadline at both review transport boundaries.
use super::*;

/// The earlier seat deadline applies whether the CLI returns the group or only saves it.
#[test]
fn batch_review_uses_the_same_group_deadline_without_cli_output() {
    isolated(
        "deadline_tests::batch_review_uses_the_same_group_deadline_without_cli_output",
        "pair-deadline",
        |actions| {
            actions.record["batch_review_pair"] = json!(true);
            let (head, _, stamp) = first_head(actions);
            let direct = actions.review_attempt(&head, &stamp);
            actions.bind_review_attempt(4, 2);
            let recovered = actions.review_attempt(&head, &stamp);
            for result in [direct, recovered] {
                assert!(
                    matches!(result, Err(ref reason) if reason.contains("deadline exceeded: late completion"))
                );
            }
            assert_eq!(review_starts(actions), 2);
        },
    );
}

/// A live seat owns the head even after the group deadline.
#[test]
fn batch_review_retains_live_seats_past_the_shared_deadline() {
    isolated(
        "deadline_tests::batch_review_retains_live_seats_past_the_shared_deadline",
        "pair-live-expired",
        |actions| {
            actions.record["batch_review_pair"] = json!(true);
            let (head, _, stamp) = first_head(actions);
            let direct = actions.review_attempt(&head, &stamp);
            actions.bind_review_attempt(4, 2);
            let recovered = actions.review_attempt(&head, &stamp);
            for result in [direct, recovered] {
                assert!(matches!(result, Ok(ReviewAttempt::Waiting(_))));
            }
            assert!(actions.batch_review_retry_at(&head).unwrap().unwrap() > chrono::Utc::now());
            assert_eq!(review_starts(actions), 1);
        },
    );
}

/// A verdict received after an observed timeout cannot decide the interrupted attempt.
#[test]
fn native_batch_command_retries_a_timed_out_review_after_restart() {
    isolated_actions(
        "deadline_tests::native_batch_command_retries_a_timed_out_review_after_restart",
        "pending-dead",
        |actions, args| {
            let state = actions.host.state.clone();
            if std::env::var_os("PG_BATCH_CHAIN_RESUME").is_none() {
                let intent = args.steps.with_file_name("batch-steps-intent.json");
                run_command_with_clock(actions, &args, &mut || {
                    if commands::read_record(&intent).is_ok_and(|row| row["step"] == "review") {
                        // The action returned, and the runner has yet to save the row.
                        std::process::exit(77);
                    }
                    chrono::Utc::now().timestamp_millis()
                });
                panic!("the review did not return its timeout");
            }
            run_command(actions, &args);
            let rows = commands::read_record(&args.steps).unwrap();
            let failed = &rows["rows"][4];
            assert_eq!(failed["stage"]["attempt"], 1);
            assert_eq!(failed["step"]["result"]["status"], "failed", "{failed}");
            let reason = failed["step"]["result"]["reason"].as_str().unwrap();
            assert!(
                reason.contains("deadline") && reason.contains("run-accepted"),
                "{failed}"
            );
            let retried = &rows["rows"][5];
            assert_eq!(retried["stage"]["attempt"], 2);
            assert_eq!(
                retried["step"]["result"]["output"]["review"],
                "run-refreshed"
            );
            assert_eq!(
                fs::read_to_string(state.join("review-starts")).unwrap(),
                "start\nstart\n"
            );
            let reviews = state.join("runs/run-fixture/reviews");
            assert!(!fs::read_dir(reviews).unwrap().flatten().any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".run-accepted.txt")
            }));
        },
    );
}
