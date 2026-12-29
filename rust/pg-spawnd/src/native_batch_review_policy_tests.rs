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

/// Both public route CLI shortage responses leave the batch waiting for a pair.
#[test]
fn router_required_pair_without_two_families_waits() {
    isolated(
        "review_policy_tests::router_required_pair_without_two_families_waits",
        "sensitive-unavailable",
        |actions| {
            actions.record["batch_review_risk_tags"] = json!(["secrets"]);
            let (head, _, stamp) = first_head(actions);
            for remaining in [1, 0] {
                let expected = record_pair_route(&actions.host.state, remaining);
                let reason = match actions.review_attempt(&head, &stamp).unwrap() {
                    ReviewAttempt::Waiting(reason) => reason,
                    _ => panic!("batch must wait for the two required families"),
                };
                assert!(reason.starts_with("two distinct review families unavailable"));
                assert_eq!(reason, expected);
                let vote = chain_record::read::<chain_record::Vote>(
                    &actions.host.state,
                    &actions.host.run_id,
                )
                .unwrap()
                .unwrap();
                assert_eq!(vote.common.state, "waiting");
                assert_eq!(vote.common.reason.as_deref(), Some(reason.as_str()));
                assert!(vote.detail.seats.is_empty());
                assert!(!actions.host.state.join("review-starts").exists());
            }
            assert_pair_preview(actions);
        },
    );
}

/// A family lost between preview and launch also leaves the required review waiting.
#[test]
fn required_pair_lost_at_dispatch_waits() {
    isolated(
        "review_policy_tests::required_pair_lost_at_dispatch_waits",
        "sensitive-race",
        |actions| {
            actions.record["batch_review_risk_tags"] = json!(["secrets"]);
            let (head, _, stamp) = first_head(actions);
            let expected = record_pair_route(&actions.host.state, 1);
            assert!(matches!(
                actions.review_attempt(&head, &stamp).unwrap(),
                ReviewAttempt::Waiting(reason) if reason == expected
            ));
            assert_eq!(actions.record["batch_review_pair"], true);
            assert!(!actions.host.state.join("review-starts").exists());
        },
    );
}

/// Capture spawner.cli's actual exit status and streams with a controlled router plan.
fn record_pair_route(state: &Path, remaining: usize) -> String {
    let output = crate::test_python::command()
        .env("HOME", state)
        .env("XDG_CONFIG_HOME", state)
        .args(["-c", r#"
import json, sys
from plangraph.planner.legs import DEFAULT_LEGS
from plangraph.planner.routing import SpawnPlan
from plangraph.planner.seats import TWO_FAMILIES_UNAVAILABLE, seat_family
from plangraph.spawner.cli import main
from plangraph.spawner.service import SpawnService
legs = (next(leg for leg in DEFAULT_LEGS if seat_family(leg.family) == "anthropic"),) if sys.argv[2] == "1" else ()
SpawnService._route = lambda *a, **kw: SpawnPlan(
    legs, (), "fixture", legs, ("required_review_pair",), TWO_FAMILIES_UNAVAILABLE)
sys.exit(main(["--state", sys.argv[1], "route", "--role", "review", "--json", "--card",
               json.dumps({"repository_review_required": True, "required_review_pair": True})]))
"#, state.join("route-state").to_str().unwrap(), &remaining.to_string()])
        .output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(if remaining == 0 { 0 } else { 2 }),
        "{output:?}"
    );
    let reason = if remaining == 0 {
        let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(plan["legs"], json!([]));
        plan["error"].as_str().unwrap().to_owned()
    } else {
        assert!(output.stdout.is_empty(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        stderr
            .lines()
            .find(|line| line.starts_with("two distinct review families unavailable: seated "))
            .unwrap()
            .to_owned()
    };
    fs::write(state.join("route.stdout"), output.stdout).unwrap();
    fs::write(state.join("route.stderr"), output.stderr).unwrap();
    fs::write(
        state.join("route.status"),
        output.status.code().unwrap().to_string(),
    )
    .unwrap();
    reason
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
