use super::*;

const MUSE: &str = "opencode-go-muse-ember";
const SUBQ: &str = "opencode-go-subq-savant";
const DEEPSEEK: &str = "opencode-go-deepseek-v4-flash";
const SONNET: &str = "claude-sonnet-5-5-high";

/// Supply one leg in the adapter's admitted route format.
fn leg(id: &str, family: &str, tool_mode: &str) -> Value {
    json!({"id":id,"family":family,"tool_mode":tool_mode})
}

/// Build the two-scope manifest used to test spare dispatch.
fn scopes() -> crate::review_part_scope::ScopePlan {
    use pg_worker_core::review_split::{ReviewLimits, ReviewManifest, ReviewPart, ReviewPlan};
    crate::review_part_scope::ScopePlan {
        plan: ReviewPlan {
            manifest: ReviewManifest {
                base: "base".into(),
                head: "head".into(),
                criteria_digest: String::new(),
                parts: [None, Some("integration".into())]
                    .into_iter()
                    .map(|name| ReviewPart {
                        name,
                        dependency_digest: String::new(),
                        paths: vec![],
                        hunks: vec![],
                        changed_lines: 1,
                        file_count: 1,
                        digest: "patch".into(),
                    })
                    .collect(),
            },
            patches: vec![vec![], vec![]],
        },
        limits: ReviewLimits::from_policy(&Value::Null, &Value::Null),
        policy: Value::Null,
        inline: false,
        reused: vec![],
        covered: Default::default(),
    }
}

/// Supply a scoped seat with a terminal pass or an outstanding result.
fn seat(id: &str, run: &str, index: usize, status: &str) -> Value {
    json!({
        "run_id":run, "chosen_leg":{"id":id}, "review_group":{"index":index},
        "status":status, "exit_code":0, "stdout_tail":"VERDICT: PASS\n",
    })
}

/// A prior record's current index comes from its reuse witness.
#[test]
fn review_part_spare_coverage_uses_reuse_destination_index() {
    let state = tempfile::tempdir().unwrap();
    let groups = [
        json!({"seats":[seat(MUSE, "run-old", 1, "completed")],
            "reused":[{"run_id":"run-old","index":2}]}),
        json!({"seats":[seat(SUBQ, "run-current-1", 1, "completed"),
            seat(SUBQ, "run-current-2", 2, "completed")]}),
    ];
    assert_eq!(covered_parts(state.path(), &groups, 2), [1].into());
}

/// A running seat can finish without a verdict, so the scope stays eligible for a spare.
#[test]
fn review_part_spare_coverage_requires_a_terminal_pass() {
    let state = tempfile::tempdir().unwrap();
    let groups = [
        json!({"seats":[seat(MUSE, "run-muse", 1, "running")]}),
        json!({"seats":[seat(SUBQ, "run-subq", 1, "completed")]}),
    ];
    assert!(covered_parts(state.path(), &groups, 2).is_empty());
}

/// A spare refusal leaves the first two groups available to the next family.
#[test]
fn review_part_spare_refusal_advances_without_dropping_primary_groups() {
    let state = tempfile::tempdir().unwrap();
    let mut scopes = scopes();
    let mut groups = vec![
        json!({"seats":[seat(MUSE, "run-muse", 1, "completed")]}),
        json!({"seats":[seat(SUBQ, "run-subq-1", 1, "completed"),
            seat(SUBQ, "run-subq-2", 2, "completed")]}),
    ];
    let spares = [
        json!({"first_leg":leg(DEEPSEEK, "deepseek", "tools")}),
        json!({"first_leg":leg(SONNET, "claude", "tools")}),
    ];
    let refused = fill_uncovered(
        state.path(),
        &spares,
        &mut groups,
        &mut scopes,
        |route, scopes| {
            assert_eq!(scopes.covered, [0].into());
            if route["first_leg"]["id"] == DEEPSEEK {
                return Err(parameter("this review part group is already dispatching"));
            }
            assert_eq!(route["first_leg"]["id"], SONNET);
            Ok(json!({"seats":[seat(SONNET, "run-sonnet", 2, "completed")]}))
        },
    );
    assert_eq!(refused[0]["leg"], DEEPSEEK);
    assert_eq!(
        refused[0]["reason"],
        "this review part group is already dispatching"
    );
    assert_eq!(groups.len(), 3);
    assert_eq!(covered_parts(state.path(), &groups, 2), [0, 1].into());
}

/// A non-tool spare cannot poison a joint plan, even when an earlier leg is omitted.
#[test]
fn review_part_chain_skips_non_repository_legs() {
    let mut sonnet = leg(SONNET, "claude", "tools");
    sonnet.as_object_mut().unwrap().remove("tool_mode");
    let mut route = json!({"legs":[
        leg(MUSE, "muse", "tools"),
        leg(SUBQ, "subq", "inline"),
        leg(DEEPSEEK, "deepseek", "tools"),
        sonnet,
    ]});
    let plans = repository_seat_plans(&route).unwrap_or_else(|error| {
        panic!("{}", error.into_error_data().message);
    });
    let ids: Vec<_> = plans.iter().map(|plan| &plan["first_leg"]["id"]).collect();
    assert_eq!(ids, [&json!(MUSE), &json!(DEEPSEEK)]);
    route["legs"][0]["tool_mode"] = json!("inline");
    let Err(error) = repository_seat_plans(&route) else {
        panic!("one repository-capable family cannot fill the required pair");
    };
    assert!(error
        .into_error_data()
        .message
        .contains("1 independent review families"));
}

#[test]
fn fixround_all_no_review_families_produce_no_joined_approval() {
    let mut groups = [json!({"verdict":"NOREVIEW"}), json!({"verdict":"NOREVIEW"})];
    let head = "a".repeat(40);
    assert_eq!(
        joined_verdict(&Value::Null, &groups, &head, &[]).unwrap(),
        "NOREVIEW"
    );
    groups[1]["verdict"] = json!("PASS");
    assert!(joined_verdict(&Value::Null, &groups, &head, &[]).is_err());
}
