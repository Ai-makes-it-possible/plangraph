//! Exercise the native batch's real review dispatch, saved attempts and exact-head vote.
use super::{tests::*, *};
use pg_spawnd::step_runner::ReviewAttempt;
use pg_worker_core::{executable_test_support::write_private_executable, run::chain_record};
use std::fs;

const FIXTURE: &str = "PG_BATCH_CHAIN_FIXTURE";
const ORIGIN: &str = "ssh://example.invalid/Demo/Repo.git";

/// Refuse a checked range that would need a second review part before launching a reader.
#[test]
fn above_limit_batch_review_refuses_instead_of_waiting() {
    isolated(
        "above_limit_batch_review_refuses_instead_of_waiting",
        "oversize",
        |actions| {
            actions.claim(&ITEMS.map(str::to_owned)).unwrap();
            let limits = pg_worker_core::review_split::preview_limits(&Value::Null);
            fs::write(
                actions.host.cwd.join("large.txt"),
                "fixture line\n".repeat(limits.max_changed_lines + 1),
            )
            .unwrap();
            git(&actions.host.cwd, &["add", "large.txt"]);
            let message = format!(
                "large fixture\n\nPlan-Item: {}\nWriter: {} {}",
                ITEMS[0],
                crate::native_writer_host::WRITER_MODEL,
                actions.host.run_id,
            );
            git(&actions.host.cwd, &["commit", "-qm", &message]);
            let head = actions.host.head().unwrap();
            let checks = actions.fast_checks(&head).unwrap();
            let refusal = actions.review_attempt(&head, &checks.stamp).err();
            assert_eq!(
                refusal.as_deref(),
                Some(pg_spawnd::step_runner::BATCH_REVIEW_TOO_LARGE)
            );
            let starts = actions.host.state.join("review-starts");
            assert!(!starts.try_exists().unwrap());
        },
    );
}

#[test]
fn batch_review_recovers_a_reader_when_dispatch_loses_its_stdout() {
    isolated(
        "batch_review_recovers_a_reader_when_dispatch_loses_its_stdout",
        "lost-review-stdout",
        |actions| {
            let (head, _, stamp) = first_head(actions);
            let first = actions.review_attempt(&head, &stamp);
            let decision = match first {
                Ok(ReviewAttempt::Decided(review)) => review,
                _ => decided(actions.review_attempt(&head, &stamp).unwrap()),
            };
            assert!(matches!(decision.verdict, Verdict::Accept));
            assert_eq!(review_starts(actions), 1);
        },
    );
}

#[path = "native_batch_chain_deadline_tests.rs"]
mod deadline_tests;

/// A process that returns a completed reader after its deadline cannot cast a vote.
#[test]
fn native_batch_command_refuses_a_reader_that_already_ended_late() {
    isolated(
        "native_batch_command_refuses_a_reader_that_already_ended_late",
        "late-completion",
        |actions| {
            let (head, _, stamp) = first_head(actions);
            let error = actions.review_attempt(&head, &stamp).err().unwrap();
            assert!(
                error.contains("deadline exceeded: late completion"),
                "{error}"
            );
            assert_eq!(review_starts(actions), 1);
            assert!(
                chain_record::review_vote(&actions.host.state, &actions.record)
                    .unwrap()
                    .is_none()
            );
        },
    );
}

#[test]
fn batch_review_reports_a_pinned_executable_spawn_failure() {
    isolated(
        "batch_review_reports_a_pinned_executable_spawn_failure",
        "missing-reviewer",
        |actions| {
            let (head, _, stamp) = first_head(actions);
            actions.host.review_override = Some(("fixture-leg".into(), "fixture pin".into()));
            actions.host.review_cli[0] = actions
                .host
                .state
                .join("missing-reviewer")
                .to_str()
                .unwrap()
                .into();
            actions.bind_review_attempt(4, 1);
            for _ in 0..2 {
                let error = actions
                    .review_attempt(&head, &stamp)
                    .err()
                    .expect("launch error");
                assert!(error.contains("No such file or directory"), "{error}");
            }
        },
    );
}

/// A newly written head reaches one review and publishes its accepted owner receipt.
#[test]
fn native_batch_checked_head_reaches_review_and_vote() {
    isolated(
        "native_batch_checked_head_reaches_review_and_vote",
        "accept",
        |actions| {
            let (head, _, stamp) = first_head(actions);
            let accepted = decided(actions.review_attempt(&head, &stamp).unwrap());
            assert!(matches!(accepted.verdict, Verdict::Accept));
            check_vote(actions, &head, 1);
        },
    );
}

/// Both empty HIGH tallies allow an exact-head acceptance.
#[test]
fn native_batch_accepts_empty_high_tallies() {
    for case in ["none", "zero"] {
        if std::env::var("PG_BATCH_REVIEW_CASE").is_ok_and(|selected| selected != case) {
            continue;
        }
        isolated("native_batch_accepts_empty_high_tallies", case, |actions| {
            let (head, _, stamp) = first_head(actions);
            assert!(matches!(
                decided(actions.review_attempt(&head, &stamp).unwrap()).verdict,
                Verdict::Accept
            ));
            check_vote(actions, &head, 1);
        });
    }
}

/// A missing verdict is a paid failure and the next attempt can reach a new valid reviewer.
#[test]
fn native_batch_retries_an_answer_without_a_verdict() {
    isolated(
        "native_batch_retries_an_answer_without_a_verdict",
        "invalid",
        |actions| {
            let (head, _, stamp) = first_head(actions);
            assert!(actions.review_attempt(&head, &stamp).is_err());
            actions.bind_review_attempt(4, 2);
            assert!(matches!(
                decided(actions.review_attempt(&head, &stamp).unwrap()).verdict,
                Verdict::Accept
            ));
            check_vote(actions, &head, 1);
            assert_eq!(review_starts(actions), 2);
        },
    );
}

/// The command counts a bad answer once before spending the next review attempt.
#[test]
fn native_batch_command_records_a_bad_answer_before_retrying() {
    isolated_actions(
        "native_batch_command_records_a_bad_answer_before_retrying",
        "invalid-command",
        |actions, args| {
            let state = actions.host.state.clone();
            run_command(actions, &args);
            let rows = commands::read_record(&args.steps).unwrap();
            assert_eq!(rows["rows"][4]["stage"]["attempt"], 1);
            assert_eq!(rows["rows"][4]["step"]["result"]["status"], "failed");
            let reason = rows["rows"][4]["step"]["result"]["reason"]
                .as_str()
                .unwrap();
            assert!(reason.contains("no verdict line") && reason.contains("run-invalid"));
            assert_eq!(rows["rows"][5]["stage"]["attempt"], 2);
            assert_eq!(
                rows["rows"][5]["step"]["result"]["output"]["review"],
                "run-accepted"
            );
            assert_eq!(
                fs::read_to_string(state.join("review-starts")).unwrap(),
                "start\nstart\n"
            );
            let vote = chain_record::read::<chain_record::Vote>(&state, "run-fixture")
                .unwrap()
                .unwrap();
            assert_eq!(vote.common.state, "accepted");
            assert_eq!(vote.detail.seats[0].run_id, "run-accepted");
        },
    );
}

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
                ReviewAttempt::Waiting(_)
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
                ReviewAttempt::Waiting(_)
            ));
            let moved = move_main(actions);
            complete_review(&actions.host.state, "run-accepted");
            assert!(matches!(
                actions.review_attempt(&head, &stamp),
                Err(reason) if reason.starts_with("base_stale:")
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
                ReviewAttempt::Waiting(_)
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

fn move_main(actions: &Actions) -> String {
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
                ReviewAttempt::Waiting(_)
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
                ReviewAttempt::Waiting(_)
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

/// A verdict received after an observed timeout cannot decide the interrupted attempt.
#[test]
fn native_batch_command_retries_a_timed_out_review_after_restart() {
    isolated_actions(
        "native_batch_command_retries_a_timed_out_review_after_restart",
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

/// Drive the real command dispatcher and native Actions against fixture admission.
fn run_command(actions: Actions, args: &pg_spawnd::batch_steps_cli::Args) -> Value {
    run_command_with_clock(actions, args, &mut || chrono::Utc::now().timestamp_millis())
}

fn run_command_with_clock(
    actions: Actions,
    args: &pg_spawnd::batch_steps_cli::Args,
    clock: &mut dyn FnMut() -> i64,
) -> Value {
    use pg_spawnd::batch_steps_cli::{dispatch_native, Admitted};
    let mut argv = Vec::new();
    for (flag, value) in [
        ("--repo", args.repo.to_str().unwrap()),
        ("--batch-key", &args.batch_key),
        ("--base", &args.base),
        ("--brief", args.brief.to_str().unwrap()),
        ("--steps", args.steps.to_str().unwrap()),
        ("--request", args.request.to_str().unwrap()),
        ("--item", ITEMS[0]),
    ] {
        argv.extend([flag.into(), value.into()]);
    }
    let admitted = Admitted {
        repo_slug: actions.services.repo.clone(),
        origin: ORIGIN.into(),
        run_id: actions.host.run_id.clone(),
        host: "fixture".into(),
        lane: "refs/heads/lane/fixture".into(),
        worktree: actions.host.cwd.clone(),
        items: args.items.clone(),
        base: args.base.clone(),
        journal: false,
        _owner: crate::writer_control::supervisor_guard(&actions.host.record_path).unwrap(),
    };
    let mut out = Vec::new();
    dispatch_native(&argv, 3, |_| Ok((admitted, actions)), &mut out, clock).unwrap();
    serde_json::from_slice(&out).unwrap()
}

/// Observe the wait only after it has settled the step intent.
fn wait_for_saved_review(state: &Path) -> bool {
    let run = state.join("runs/run-fixture");
    let until = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < until {
        if run.join("chain/vote.json").exists() && !run.join("batch-steps-intent.json").exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// The command kept its original reviewer and wrote its vote.
fn check_saved_acceptance(state: &Path) {
    let row = chain_record::read::<chain_record::Vote>(state, "run-fixture")
        .unwrap()
        .unwrap();
    assert_eq!(row.common.state, "accepted");
    assert_eq!(row.detail.seats[0].run_id, "run-accepted");
    assert_eq!(
        fs::read_to_string(state.join("review-starts")).unwrap(),
        "start\n"
    );
}

/// Count reviewer dispatches while route lookups remain free.
fn review_starts(actions: &Actions) -> usize {
    fs::read_to_string(actions.host.state.join("review-starts"))
        .unwrap()
        .lines()
        .count()
}

/// Finish the review on the same run that supplied the pending receipt.
fn complete_review(state: &Path, id: &str) {
    let path = state.join("runs").join(id).join("record.json");
    let mut row = commands::read_record(&path).unwrap();
    row["status"] = json!("completed");
    row["ended"] = json!(pg_worker_core::run::finalize::now());
    crate::late_review::save_pending(&path, &row).unwrap();
}

/// A fix after a rejected head gets a new receipt covering the full admitted range.
#[test]
fn native_batch_reviews_the_checked_fix_after_rejection() {
    isolated_actions(
        "native_batch_reviews_the_checked_fix_after_rejection",
        "fix",
        |mut actions, args| {
            let (head, session, stamp) = first_head(&mut actions);
            actions.bind_review_attempt(4, 1);
            let rejected = decided(actions.review_attempt(&head, &stamp).unwrap());
            assert!(matches!(rejected.verdict, Verdict::RequestChanges));
            actions.record["batch_turn_intent"] = json!({"step":"fix","from":head,"session":session,"log_offset":0,"launch_marker":true});
            actions.host.save(&actions.record).unwrap();
            let fixed = actions.fix(&head, &session, &rejected.review).unwrap().head;
            assert!(fs::read_to_string(actions.host.state.join("turn-prompt"))
                .unwrap()
                .contains("fix the fixture turn"));
            assert_eq!(actions.record["session_id"], session);
            let record = commands::read_record(&actions.host.record_path).unwrap();
            let mut resumed = Actions::new(
                actions.host,
                record,
                actions.services,
                &args,
                "lane/fixture".into(),
            );
            resumed.claim = actions.claim;
            resumed.bind_review_attempt(7, 1);
            assert_eq!(resumed.record["session_id"], session);
            let stamp = resumed.fast_checks(&fixed).unwrap().stamp;
            let accepted = decided(resumed.review_attempt(&fixed, &stamp).unwrap());
            assert!(matches!(accepted.verdict, Verdict::Accept));
            assert_eq!(accepted.review, "run-accepted");
            assert_eq!(resumed.record["session_id"], session);
            check_vote(&resumed, &fixed, 2);
        },
    );
}

#[test]
fn a_writer_with_no_launch_marker_can_start_on_recovery() {
    isolated(
        "a_writer_with_no_launch_marker_can_start_on_recovery",
        "unstarted-writer",
        |actions| {
            actions.record["batch_turn_intent"] = json!({"step":"write","from":actions.services.base,"session":null,"log_offset":0,"launch_marker":true});
            actions.host.save(&actions.record).unwrap();
            let (head, session, _) = first_head(actions);
            assert_eq!(session, SESSION);
            assert_eq!(actions.record["batch_saved_turn"]["head"], head);
            assert_eq!(
                fs::read_to_string(actions.host.state.join("turn-count")).unwrap(),
                "1"
            );
        },
    );
}

#[test]
fn a_first_writer_turn_can_recover_after_only_the_launch_marker_was_saved() {
    isolated(
        "a_first_writer_turn_can_recover_after_only_the_launch_marker_was_saved",
        "unstarted-writer",
        |actions| {
            actions.record["batch_turn_intent"] = json!({"step":"write","from":actions.services.base,"session":null,"log_offset":0,"launch_marker":true});
            fs::write(
                actions.host.record_path.with_file_name("native.log"),
                "native writer launching Codex\n",
            )
            .unwrap();
            actions.host.save(&actions.record).unwrap();
            let (head, session, _) = first_head(actions);
            assert_eq!(session, SESSION);
            assert_eq!(actions.record["batch_saved_turn"]["head"], head);
            assert_eq!(
                fs::read_to_string(actions.host.state.join("turn-count")).unwrap(),
                "1"
            );
        },
    );
}

/// The admitted pin cannot replace pair dispatch or let a one-seat result become a vote.
#[test]
fn native_batch_pair_cannot_be_satisfied_by_the_pinned_leg() {
    isolated(
        "native_batch_pair_cannot_be_satisfied_by_the_pinned_leg",
        "pair",
        |actions| {
            actions.record["batch_review_pair"] = json!(true);
            actions.host.review_override =
                Some(("fixture-leg".into(), "fixture review pin".into()));
            let (head, _, stamp) = first_head(actions);
            let result = actions.review_attempt(&head, &stamp);
            assert!(
                matches!(result, Err(ref reason) if reason == "review returned 1 decisions for 2 seats")
            );
            assert!(
                chain_record::review_vote(&actions.host.state, &actions.record)
                    .unwrap()
                    .is_none()
            );
        },
    );
}

/// Open the first native writer turn and run the batch's exact-head checks.
fn first_head(actions: &mut Actions) -> (String, String, String) {
    actions.claim(&ITEMS.map(str::to_owned)).unwrap();
    let dir = actions.host.cwd.to_string_lossy().into_owned();
    let written = actions.write(&dir, "fixture").unwrap();
    let checks = actions.fast_checks(&written.head).unwrap();
    (written.head, written.session, checks.stamp)
}

/// Require a verdict, including the status supplied by a deferred review on failure.
fn decided(review: ReviewAttempt) -> Review {
    match review {
        ReviewAttempt::Decided(result) => result,
        ReviewAttempt::Waiting(reason) => panic!("review waited: {reason}"),
    }
}

/// Read the vote through the owner and exact-head checks shared by both consumers.
fn check_vote(actions: &Actions, head: &str, attempt: u64) {
    let state = &actions.host.state;
    let receipt = chain_record::review_vote(state, &actions.record)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.common.attempt, attempt);
    let [seat] = receipt.detail.seats.as_slice() else {
        panic!("expected one seat")
    };
    assert_eq!(
        (&seat.from, seat.through.as_str()),
        (&actions.services.base, head)
    );
    assert_eq!(
        receipt.detail.witnesses[&seat.run_id],
        chain_record::Witness::Witnessed
    );
    assert_eq!(receipt.common.state, "accepted");
    assert_eq!(seat.verdict, "ACCEPT");
    assert_eq!(seat.high, 0);
    assert!(!receipt.detail.writer_families.contains(&seat.served_family));
}

/// Isolate the repository registry, local Git transport, and model commands from other tests.
fn isolated(name: &str, case: &str, check: impl FnOnce(&mut Actions)) {
    isolated_actions(name, case, |mut actions, _| {
        actions.bind_review_attempt(4, 1);
        check(&mut actions);
    });
}

/// Give the tests real native Actions and optionally restart the same admitted run.
fn isolated_actions(
    name: &str,
    case: &str,
    check: impl FnOnce(Actions, pg_spawnd::batch_steps_cli::Args),
) {
    if let Some(root) = std::env::var_os(FIXTURE).map(PathBuf::from) {
        let _stand_ins = crate::native_writer_host::test_seam::install(Some(node("turn_stand_in")));
        let run = root.join("runs/run-fixture");
        let repo = root.join("repo");
        let tools = root.join("tools");
        let brief = root.join("brief.md");
        let base = git(
            &repo,
            &["rev-parse", "refs/plangraph/native/run-fixture/base"],
        );
        let args = args(&run, &repo, &brief, &base);
        fs::create_dir_all(run.join("cargo")).unwrap();
        let record = json!({"run_id":"run-fixture","run_kind":"native-codex","host":"fixture",
            "status":"running","role":"implement","base_admitted":true,"base_sha":base,
            "repo":repo,"cwd":repo,"review_dir":run.join("reviews"),"base_ref":"refs/heads/main",
            "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
            "cargo_build":pg_worker_core::cargo_build_target::Placement::legacy(run.join("cargo"))});
        let record = if std::env::var_os("PG_BATCH_CHAIN_RESUME").is_some() {
            commands::read_record(&run.join("record.json")).unwrap()
        } else {
            fs::write(run.join("record.json"), record.to_string()).unwrap();
            record
        };
        let mut host = host(&root, &run, &repo, &tools);
        host.python_src = Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
        host.review_cli = vec![tools.join("reviewer").to_str().unwrap().into()];
        check(
            Actions::new(
                host,
                record,
                services(&root, &run, &tools, &base),
                &args,
                "lane/fixture".into(),
            ),
            args,
        );
        return;
    }
    let (root, _, tools) = fixture();
    let root = root.path();
    let repo = root.join("repo");
    if matches!(
        case,
        "pending" | "pending-resume" | "pending-dead" | "invalid-command"
    ) {
        git(&repo, &["checkout", "--detach", "--quiet"]);
    }
    git(&repo, &["remote", "set-url", "origin", ORIGIN]);
    let config = root.join("config");
    let registry = pg_worker_core::git_test_support::host_registry(&config, &repo, root);
    let mut hosts: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    hosts["hosts"][0]["repos"]["plangraph"]["remote"] = json!(ORIGIN);
    fs::write(registry, hosts.to_string()).unwrap();
    fs::write(root.join("brief.md"), "fixture prompt\n").unwrap();
    fs::write(
        root.join("runs/run-fixture/native-request.json"),
        json!({"prompt":"fixture prompt\n"}).to_string(),
    )
    .unwrap();
    write_private_executable(
        tools.join("git-ssh"),
        "#!/bin/sh\ncase \"$2\" in git-upload-pack*) exec git-upload-pack \"$PG_BATCH_CHAIN_FIXTURE/origin.git\";; *) exit 1;; esac\n",
    );
    write_private_executable(
        tools.join("reviewer"),
        r#"#!/bin/sh
case "$3" in
    route) printf '%s\n' '{"legs":["fixture-leg"]}'; exit 0;;
    spawn) export PG_BATCH_REVIEW_CARD="$5";;
    *) exit 90;;
esac
for arg in "$@"; do
    case "$arg" in
        --seats) export PG_BATCH_REVIEW_SEATS=1;;
        --leg) export PG_BATCH_REVIEW_LEG=1;;
    esac
done
exec "$PG_BATCH_REVIEW_TEST" --exact "$PG_BATCH_REVIEW_NODE" --nocapture
"#,
    );
    let current = std::env::current_exe().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let mut command = Command::new(&current);
    command
        .env(FIXTURE, root)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", config)
        .env("GIT_SSH_COMMAND", tools.join("git-ssh"))
        .env("GIT_SSH_VARIANT", "simple")
        .env("PG_BATCH_REVIEW_CASE", case)
        .env("PG_BATCH_REVIEW_TEST", &current)
        .env(
            "PG_BATCH_REVIEW_NODE",
            format!("{module}::reviewer_program"),
        )
        .args(["--exact", &format!("{module}::{name}"), "--nocapture"]);
    if case == "pending-resume" {
        use std::os::unix::process::ExitStatusExt;
        let mut child = command.spawn().unwrap();
        let saved = wait_for_saved_review(root);
        std::thread::sleep(Duration::from_millis(100));
        let _ = child.kill();
        let status = child.wait().unwrap();
        assert!(saved, "review wait was never saved");
        assert_eq!(
            status.signal(),
            Some(libc::SIGKILL),
            "first command exited before restart"
        );
        complete_review(root, "run-accepted");
        command.env("PG_BATCH_CHAIN_RESUME", "1");
    }
    if case == "pending-dead" {
        let output = command.output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(77),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let run = root.join("runs/run-fixture");
        let intent = commands::read_record(&run.join("batch-steps-intent.json")).unwrap();
        assert_eq!(intent["step"], "review");
        assert_eq!(intent["attempt"], 1);
        complete_review(root, "run-accepted");
        command.env("PG_BATCH_CHAIN_RESUME", "1");
    }
    let output = command.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed; 0 failed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The offline model returns its verdict after the real native-basis admission accepts the card.
#[test]
fn reviewer_program() {
    let Ok(card) = std::env::var("PG_BATCH_REVIEW_CARD") else {
        return;
    };
    let card: Value = serde_json::from_str(&card).unwrap();
    let root = PathBuf::from(std::env::var_os(FIXTURE).unwrap());
    let writer_record = root.join("runs/run-fixture/record.json");
    let writer = commands::read_record(&writer_record).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    let output = crate::test_python::command()
        .env("PYTHONPATH", source)
        .args([
            "-c",
            r#"
import json, sys
from pathlib import Path
from types import SimpleNamespace
from plangraph.spawner.base_fresh import _native_review_base
writer = json.loads(Path(sys.argv[1]).read_text())
card = json.loads(sys.argv[2])
proof = _native_review_base(SimpleNamespace(result=lambda run: writer), {'role': 'review'}, card)
assert proof and proof['diff_base'] == proof['base'], proof
"#,
            writer_record.to_str().unwrap(),
            &card.to_string(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let case = std::env::var("PG_BATCH_REVIEW_CASE").unwrap();
    let pair = matches!(
        case.as_str(),
        "pair" | "pair-deadline" | "pair-live-expired"
    );
    assert_eq!(std::env::var_os("PG_BATCH_REVIEW_SEATS").is_some(), pair);
    assert!(std::env::var_os("PG_BATCH_REVIEW_LEG").is_none());
    assert_eq!(card["required_review_pair"], pair);
    use std::io::Write as _;
    let starts = root.join("review-starts");
    let first = !starts.exists();
    writeln!(
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(starts)
            .unwrap(),
        "start"
    )
    .unwrap();
    let rejected = case == "fix" && writer["review"].is_null() || case == "pending-reject";
    let head = card["diff_ref"]["head"].as_str().unwrap();
    let text = if rejected {
        "FINDING: HIGH fixture.txt:1 - fix the fixture turn - ENTRY POINT fixture.txt:1\nVERDICT: REQUEST_CHANGES"
    } else {
        match case.as_str() {
            "none" => "FILES READ: fixture.txt:1\nHIGH: none\nVERDICT: ACCEPT",
            "zero" => "FILES READ: fixture.txt:1\nHIGH: 0\nVERDICT: ACCEPT",
            "invalid" | "invalid-command" if first => "FILES READ: fixture.txt:1",
            _ => "FILES READ: fixture.txt:1\nVERDICT: ACCEPT",
        }
    };
    let id = if rejected {
        "run-rejected"
    } else if case.starts_with("invalid") && first {
        "run-invalid"
    } else if matches!(case.as_str(), "pending-accept-moved" | "pending-dead") && !first {
        "run-refreshed"
    } else {
        "run-accepted"
    };
    let status = if case.starts_with("pending") && first {
        "running"
    } else {
        "completed"
    };
    let now = pg_worker_core::run::finalize::now();
    let expected_end = now
        + match case.as_str() {
            "late-completion" => -1.0,
            "pending-dead" => 3.0,
            _ => 60.0,
        };
    let mut record = json!({"run_id":id,"role":"review","status":status,"exit_code":0,
        "native_review_ticket":card["native_review_ticket"],
        "expected_end":expected_end,"ended":(status == "completed").then_some(now),
        "head_sha":head,"host":"fixture","native_writer_run":"run-fixture","item_keys":ITEMS,
        "chosen_leg":{"id":"fixture-leg","tool_mode":"tools"},
        "served_model":"claude-sonnet-5-6","served_family":"anthropic","witness_kind":"native_harness",
        "attempts":[{"status":"completed","served_model":"claude-sonnet-5-6","served_family":"anthropic",
                     "witness_kind":"native_harness","finish_reason":"stop"}],
        "rendered_review_answer":format!("HEAD: {head}\n{text}\n")});
    if matches!(case.as_str(), "pair-deadline" | "pair-live-expired") {
        let group = format!("seats-{}", "a".repeat(32));
        let second_id = "run-earlydeadline";
        record["seat_group"] = json!(group);
        let mut second = record.clone();
        second["run_id"] = json!(second_id);
        second["expected_end"] = json!(now - 1.0);
        second["ended"] = json!(now - 2.0);
        if case == "pair-live-expired" {
            record["status"] = json!("running");
            record["ended"] = Value::Null;
        }
        for row in [&record, &second] {
            let path = root
                .join("runs")
                .join(row["run_id"].as_str().unwrap())
                .join("record.json");
            crate::late_review::save_pending(&path, row).unwrap();
        }
        crate::late_review::save_pending(
            &root.join("seat-groups").join(format!("{group}.json")),
            &json!({"seat_group":group,"runs":[id,second_id]}),
        )
        .unwrap();
        if first {
            println!("{}", json!({"seat_group":group,"seats":[record,second]}));
        }
        std::process::exit(0);
    }
    let folder = root.join("runs").join(id);
    fs::create_dir_all(&folder).unwrap();
    if case == "lost-review-stdout" && first {
        let review_dir = writer_record.parent().unwrap().join("reviews");
        assert!(
            fs::read_dir(review_dir).unwrap().flatten().any(|file| {
                commands::read_record(&file.path()).is_ok_and(|pending| {
                    pending["launch_ticket"] == card["native_review_ticket"]
                        && pending["dispatching"] == true
                })
            }),
            "the reader must have a durable ticket before launch"
        );
    }
    fs::write(folder.join("record.json"), record.to_string()).unwrap();
    if case == "lost-review-stdout" && first {
        std::process::exit(1);
    }
    println!("{record}");
    std::io::Write::flush(&mut std::io::stdout()).unwrap();
    std::process::exit(0);
}
