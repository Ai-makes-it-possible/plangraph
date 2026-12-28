use super::*;

/// A router-required pair uses the same dispatch and two-family vote as an explicit pair.
#[test]
fn router_required_pair_dispatches_two_families() {
    isolated(
        "review_policy_tests::router_required_pair_dispatches_two_families",
        "sensitive-pair",
        |actions| {
            actions.record["batch_review_risk_tags"] = json!(["secrets"]);
            actions.host.review_override =
                Some(("fixture-leg".into(), "fixture review pin".into()));
            let (head, _, stamp) = first_head(actions);
            let result = decided(actions.review_attempt(&head, &stamp).unwrap());
            assert!(matches!(result.verdict, Verdict::Accept));
            let vote = chain_record::review_vote(&actions.host.state, &actions.record)
                .unwrap()
                .unwrap();
            assert_eq!(vote.detail.seats.len(), 2);
            assert_ne!(
                vote.detail.seats[0].served_family,
                vote.detail.seats[1].served_family
            );
            assert_eq!(review_starts(actions), 1);
            assert_pair_preview(actions);
        },
    );
}

/// Only a confirmed shortage ends the batch before dispatch.
#[test]
fn router_required_pair_without_two_families_refuses() {
    isolated(
        "review_policy_tests::router_required_pair_without_two_families_refuses",
        "sensitive-unavailable",
        |actions| {
            actions.record["batch_review_risk_tags"] = json!(["secrets"]);
            let (head, _, stamp) = first_head(actions);
            assert_eq!(
                actions.review_attempt(&head, &stamp).err().unwrap(),
                pg_spawnd::step_runner::BATCH_REVIEW_PAIR_REQUIRED
            );
            assert!(!actions.host.state.join("review-starts").exists());
            assert_pair_preview(actions);
        },
    );
}

/// The first preview requests one reader and the next carries the router's requirement.
fn assert_pair_preview(actions: &Actions) {
    let routes = fs::read_to_string(actions.host.state.join("review-routes")).unwrap();
    let cards: Vec<Value> = routes
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0]["required_review_pair"], false);
    assert_eq!(cards[1]["required_review_pair"], true);
}
