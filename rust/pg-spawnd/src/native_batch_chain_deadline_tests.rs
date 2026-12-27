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

/// A live seat cannot keep the direct response waiting after the group deadline.
#[test]
fn batch_review_refuses_live_seats_past_the_shared_deadline() {
    isolated(
        "deadline_tests::batch_review_refuses_live_seats_past_the_shared_deadline",
        "pair-live-expired",
        |actions| {
            actions.record["batch_review_pair"] = json!(true);
            let (head, _, stamp) = first_head(actions);
            let direct = actions.review_attempt(&head, &stamp);
            actions.bind_review_attempt(4, 2);
            let recovered = actions.review_attempt(&head, &stamp);
            for result in [direct, recovered] {
                assert!(matches!(result, Err(ref reason) if reason.contains("deadline exceeded")));
            }
            assert_eq!(review_starts(actions), 2);
        },
    );
}
