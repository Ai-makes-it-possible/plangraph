use super::*;

/// Risk inputs reach the router, which may require more readers than the batch can dispatch.
#[test]
fn a_sensitive_single_reader_batch_stops_before_dispatch() {
    isolated(
        "review_policy_tests::a_sensitive_single_reader_batch_stops_before_dispatch",
        "sensitive",
        |actions| {
            actions.record["batch_review_risk_tags"] = json!(["secrets"]);
            let (head, _, stamp) = first_head(actions);
            assert_eq!(
                actions.review_attempt(&head, &stamp).err().unwrap(),
                "batch review policy requires two independent readers; this batch has one"
            );
            assert!(!actions.host.state.join("review-starts").exists());
        },
    );
}
