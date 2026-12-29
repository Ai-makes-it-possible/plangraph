//! Regressions at the saved batch review step and its launch transport.
use super::*;

/// Ratios and timestamps in a process remark are not code locations.
#[test]
fn repair_batch_counts_process_timestamps_and_ratios() {
    batch_review(
        &[&|head| {
            accept(
                head,
                "PROCESS: the check ended at 12:30 with a ratio of 3:2",
            )
        }],
        |_, review| assert!(matches!(review.as_ref().unwrap().verdict, Verdict::Accept)),
    );
}

/// Losing the review step checkpoint must not duplicate the already published vote.
#[test]
fn repair_batch_replays_a_receipt_once() {
    batch_review(&[&|head| accept(head, "")], |actions, review| {
        let first = review.as_ref().unwrap();
        let head = actions.host.head().unwrap();
        let stamp = actions.stamp(&head, None).unwrap();
        let history = actions.record["reviews"].clone();
        let saved = crate::records::read_record_file(&actions.host.record_path)
            .ok()
            .unwrap();
        actions.record = saved;
        let replay = actions.review(&head, &stamp).unwrap();
        assert_eq!(first.review, replay.review);
        assert_eq!(actions.record["review_rounds"], 1);
        assert_eq!(actions.record["reviews"], history);
    });
}

/// A saved vote can only be replayed against the main revision that was checked.
#[test]
fn repair_batch_rechecks_a_saved_vote_after_main_moves() {
    batch_review(
        &[&|head| accept(head, ""), &|head| accept(head, "")],
        |actions, review| {
            assert_eq!(review.as_ref().unwrap().review, "run-reader1");
            let head = actions.host.head().unwrap();
            let repo = &actions.host.cwd;
            let base = actions.services.base.clone();
            let tree = git(repo, &["rev-parse", &format!("{base}^{{tree}}")]);
            let main = git(
                repo,
                &["commit-tree", &tree, "-p", &base, "-m", "advanced main"],
            );
            git(
                repo,
                &["push", "-q", "origin", &format!("{main}:refs/heads/main")],
            );
            let stamp = actions.stamp(&head, None).unwrap();
            let replay = actions.review(&head, &stamp).unwrap();
            assert_eq!(replay.review, "run-reader2");
            assert_eq!(actions.record["review_base"]["observed_main"], main);
        },
    );
}

/// The launch handshake lasts long enough for a healthy but slow admission.
#[test]
fn repair_batch_preserves_the_spawner_admission_window() {
    batch_transport("slow-admission", |state, review| {
        assert_eq!(review.review, "run-reader1");
        assert_eq!(fs::read_to_string(state.join("spawn-count")).unwrap(), "1");
        assert!(state.join("admission-acknowledged").is_file());
    });
}

/// An explicit pre-launch refusal is enough to advance without waiting for a worker receipt.
#[test]
fn repair_batch_uses_a_confirmed_prelaunch_refusal() {
    batch_transport("refused-ack", |state, review| {
        assert_eq!(review.review, "run-reader2");
        assert!(!state.join("runs/run-reader1/record.json").exists());
        assert_eq!(fs::read_to_string(state.join("spawn-count")).unwrap(), "2");
    });
}

/// A pinned card stays pinned after an unusable answer.
#[test]
fn repair_batch_retries_the_pinned_reader() {
    batch_transport("pinned", |state, review| {
        assert_eq!(review.review, "run-reader2");
        let receipt = fs::read_to_string(state.join("runs/run-reader2/record.json")).unwrap();
        assert!(receipt.contains("fixture-first"), "{receipt}");
    });
}

/// A finished Python reader with no verdict consumes one answer and supplies its diagnosis.
#[test]
fn repair_batch_retries_a_finished_reader_without_a_verdict() {
    batch_transport("no-verdict", |state, review| {
        assert_eq!(review.review, "run-reader2");
        assert_eq!(fs::read_to_string(state.join("spawn-count")).unwrap(), "2");
    });
}

/// A real pair with one failed member can never turn into a single acceptance.
#[test]
fn repair_batch_keeps_the_failed_pair_together() {
    for mode in ["pair", "planned-pair"] {
        batch_transport_result(mode, |state, review| {
            assert!(review.unwrap_err().contains("run-pairmember"));
            assert_eq!(fs::read_to_string(state.join("spawn-count")).unwrap(), "1");
        });
    }
}

/// A forwarded receipt cannot release a local ticket or admit a replacement.
#[test]
fn repair_batch_stops_at_a_forwarded_launch() {
    batch_transport_result("forwarded", |state, review| {
        assert!(review
            .unwrap_err()
            .contains("batch_reader_launch_unresolved"));
        assert_eq!(fs::read_to_string(state.join("spawn-count")).unwrap(), "1");
        assert_eq!(
            fs::read_to_string(state.join("review-placement")).unwrap(),
            "fixture"
        );
    });
}

/// An expired wait for an acknowledgement cannot create another reader.
#[test]
fn repair_batch_expires_with_an_unacknowledged_launch() {
    batch_transport_result("expired", |state, review| {
        assert!(review
            .unwrap_err()
            .contains("batch_reader_launch_unresolved"));
        assert!(!state.join("spawn-count").exists());
        let vote = fs::read_to_string(state.join("runs/run-fixture/vote.json")).unwrap();
        assert!(vote.contains("card_hash"));
    });
}
