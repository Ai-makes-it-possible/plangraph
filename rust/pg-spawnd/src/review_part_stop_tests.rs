//! A split review must not repeat an answer that cannot change, nor outlive its writer run.
use super::*;
use pg_worker_core::run::record::Status;

const GONE: &str = "Model first-free has been deprecated. Use first instead.";

/// A seat process that ends like a provider error frame of the real harness.
fn provider_error(status: u16, message: &str) -> String {
    let frame = json!({"type":"error","error":{"message":message,"status":status}});
    format!("printf '%s\\n' '{frame}'; exit 1")
}

fn parts(count: usize) -> crate::review_part_scope::ScopePlan {
    let mut scopes = fixture_scopes();
    let manifest = &mut scopes.plan.manifest;
    manifest.parts.resize(count, manifest.parts[0].clone());
    scopes
        .plan
        .patches
        .resize(count, scopes.plan.patches[0].clone());
    scopes.limits.max_attempts_per_part = 2;
    scopes
}

/// One seat at a time per leg, so each answer is known before the next part starts.
fn single_seat_route(legs: &[&Value]) -> Value {
    let limits: serde_json::Map<String, Value> = legs
        .iter()
        .map(|leg| (leg["id"].as_str().unwrap().to_owned(), json!(1)))
        .collect();
    json!({"first_leg":legs[0], "legs":legs, "seat_admission":
        {"queue_wait_seconds":0, "legs":limits, "routed_at":crate::seat_admission::clock()}})
}

/// Run the executor with shell seats and return its envelope and the legs it launched.
fn review(
    state: &Path,
    scopes: &crate::review_part_scope::ScopePlan,
    route: &Value,
    args: Value,
    script: impl Fn(&Value) -> String,
) -> (Value, Vec<String>) {
    let runs = fixture_runs(state);
    let leg = route["first_leg"].clone();
    let mut launched = Vec::new();
    let result = crate::review_part_executor::run(
        &runs,
        state,
        args.as_object().unwrap(),
        "local",
        &json!("review"),
        route,
        &leg,
        state.parent().unwrap(),
        false,
        scopes,
        &mut |_, request| {
            launched.push(request["leg"]["id"].as_str().unwrap().to_owned());
            Ok(LaunchSpec {
                argv: vec!["/bin/sh".into(), "-c".into(), script(&request["leg"])],
                cwd: state.parent().unwrap().into(),
                env: Default::default(),
                stdin: Some("review".into()),
                prompt: Some("review".into()),
                warnings: None,
                events: None,
                max_request_tokens: None,
                split_inline_diff: false,
            })
        },
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    (result, launched)
}

#[test]
fn a_gone_model_is_refused_for_the_writer_run_and_the_next_leg_reviews() {
    let work = tempfile::tempdir().unwrap();
    let state = work.path().join("state");
    let scopes = parts(4);
    let dead = json!({"id":"fixture-dead","harness":"fixture","model":"first-free","family":"f"});
    let live = json!({"id":"fixture-live","harness":"fixture","model":"first","family":"f"});
    let route = single_seat_route(&[&dead, &live]);
    let seat = |leg: &Value| {
        if leg["id"] == "fixture-dead" {
            provider_error(410, GONE)
        } else {
            "printf 'VERDICT: PASS\\n'".into()
        }
    };
    let card = json!({"native_writer_run":"run-00000000000000000000000000000001"});
    let args = |prompt: &str| json!({"prompt":prompt, "wait_seconds":60, "card":card});
    let (result, launched) = review(&state, &scopes, &route, args("review"), seat);
    let dead_launches = launched.iter().filter(|leg| *leg == "fixture-dead").count();
    assert_eq!(dead_launches, 1, "{launched:?}");
    assert_eq!(launched.len(), 5, "{launched:?}");
    let refused = &result["refused_legs"][0];
    assert_eq!(refused["model"], "first-free", "{result}");
    assert_eq!(refused["answer"], GONE);

    // A later review of the same writer run does not ask that model again.
    let (result, launched) = review(&state, &scopes, &route, args("review again"), seat);
    assert_eq!(launched, ["fixture-live"; 4]);
    assert_eq!(result["refused_legs"][0]["model"], "first-free");
}

#[test]
fn three_parts_with_the_same_permanent_reason_stop_the_review() {
    let work = tempfile::tempdir().unwrap();
    let state = work.path().join("state");
    let leg = json!({"id":"fixture","harness":"fixture","model":"m","family":"f"});
    let route = single_seat_route(&[&leg]);
    let args = json!({"prompt":"review", "wait_seconds":60, "card":{}});
    let (result, launched) = review(&state, &parts(6), &route, args, |_| {
        provider_error(401, "Invalid API key")
    });
    assert_eq!(launched.len(), 3, "{result}");
    let reason = result["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("unauthorized: m answered: Invalid API key"),
        "{reason}"
    );
    assert_eq!(result["passed"], false);
}

#[test]
fn a_review_of_a_cancelled_or_published_writer_run_ends_at_once() {
    for (status, extra, reason) in [
        (Status::Cancelled, json!({}), "review_writer_cancelled"),
        (
            Status::Completed,
            json!({"pushed":"origin/codex/batch-fixture"}),
            "review_writer_published",
        ),
    ] {
        let work = tempfile::tempdir().unwrap();
        let state = work.path().join("state");
        let writer = "run-00000000000000000000000000000001";
        std::fs::create_dir_all(&state).unwrap();
        crate::runs::create(&state, writer, "local", extra, status)
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        let leg = json!({"id":"fixture","harness":"fixture","model":"m","family":"f"});
        let args = json!({"prompt":"review", "wait_seconds":60,
            "card":{"native_writer_run":writer}});
        let (result, launched) =
            review(&state, &parts(3), &single_seat_route(&[&leg]), args, |_| {
                "exit 1".into()
            });
        assert!(launched.is_empty(), "{launched:?}");
        assert_eq!(result["reason"], reason, "{result}");
    }
}
