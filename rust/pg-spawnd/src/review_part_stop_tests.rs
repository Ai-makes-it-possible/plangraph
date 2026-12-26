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
            let answer = json!({"event":"result",
                "result":{"status":"SUCCESS", "response":"FILES READ: a/x\nVERDICT: PASS\n"}});
            format!("printf '%s\\n' '{answer}'")
        }
    };
    let card = json!({"native_writer_run":"run-00000000000000000000000000000001"});
    let args = |prompt: &str| json!({"prompt":prompt, "wait_seconds":60, "card":card});
    let (result, launched) = review(&state, &scopes, &route, args("review"), seat);
    let dead_launches = launched.iter().filter(|leg| *leg == "fixture-dead").count();
    assert_eq!(dead_launches, 1, "{launched:?}");
    assert_eq!(launched.len(), 5, "{launched:?}");
    // Every part ends with a replacement seat of the live leg that completed and passed.
    let part_attempts = result["part_attempts"].as_array().unwrap();
    assert_eq!(part_attempts.len(), 4);
    for attempts in part_attempts {
        let last = attempts.as_array().unwrap().last().unwrap()["id"]
            .as_str()
            .unwrap();
        let path = state.join("runs").join(last).join("record.json");
        let replacement: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(replacement["attempts"][0]["leg"]["id"], "fixture-live");
        assert_eq!(replacement["exit_code"], 0, "{replacement}");
        assert_eq!(replacement["review_verdict"], "PASS", "{replacement}");
    }
    let refused = &result["refused_legs"][0];
    assert_eq!(refused["model"], "first-free", "{result}");
    assert_eq!(refused["answer"], GONE);

    // A later review of the same writer run does not ask that model again.
    let (result, launched) = review(&state, &scopes, &route, args("review again"), seat);
    assert_eq!(launched, ["fixture-live"; 4]);
    assert_eq!(result["refused_legs"][0]["model"], "first-free");
}

/// The refusals of the writer run are asked again before each seat, not once per review.
#[test]
fn a_leg_another_review_refuses_while_this_one_runs_gets_no_later_part() {
    let work = tempfile::tempdir().unwrap();
    let state = work.path().join("state");
    let first = json!({"id":"fixture-first","harness":"fixture","model":"a","family":"f"});
    let next = json!({"id":"fixture-next","harness":"fixture","model":"b","family":"f"});
    let writer = "run-00000000000000000000000000000001";
    let card = json!({"native_writer_run":writer});
    let args = json!({"prompt":"review", "wait_seconds":60, "card":card});
    let route = single_seat_route(&[&first, &next]);
    let (_, launched) = review(&state, &parts(3), &route, args, |leg| {
        if leg["id"] == "fixture-first" {
            // Another review of this writer run meets the retired model just now.
            let extra = json!({"stderr_tail":"HTTP 410: gone"});
            let other = "run-00000000000000000000000000000002";
            let mut record = crate::runs::create(&state, other, "local", extra, Status::Failed)
                .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
            assert!(crate::review_part_executor::stop::refuse_gone(
                &state,
                Some(writer),
                &mut record,
                leg
            ));
        }
        let answer = json!({"event":"result",
            "result":{"status":"SUCCESS", "response":"FILES READ: a/x\nVERDICT: PASS\n"}});
        format!("printf '%s\\n' '{answer}'")
    });
    // Every later seat, the replacement of the first part's included, goes to the next leg.
    assert_eq!(
        launched,
        [
            "fixture-first",
            "fixture-next",
            "fixture-next",
            "fixture-next"
        ]
    );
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
    assert_eq!(result["stopped"], reason);

    // The resumed review reads the same stop and starts nothing.
    let args = json!({"prompt":"review", "wait_seconds":60, "card":{}});
    let (again, launched) = review(&state, &parts(6), &route, args, |_| "exit 1".into());
    assert!(launched.is_empty(), "{launched:?}");
    assert_eq!(again["stopped"], reason, "{again}");
    assert_eq!(again["passed"], false);
}

/// The writer run is asked again between any two seat starts, also when the call does not wait.
#[test]
fn a_writer_cancelled_between_two_seat_starts_starts_no_later_part() {
    for wait in [0, 60] {
        let work = tempfile::tempdir().unwrap();
        let state = work.path().join("state");
        let writer = "run-00000000000000000000000000000001";
        std::fs::create_dir_all(&state).unwrap();
        crate::runs::create(&state, writer, "local", json!({}), Status::Running)
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        let cancelled = pg_worker_core::run::record::run_dir(&state, writer)
            .unwrap()
            .join("cancelled");
        let leg = json!({"id":"fixture","harness":"fixture","model":"m","family":"f"});
        let route = json!({"first_leg":leg, "legs":[leg], "seat_admission":
            {"queue_wait_seconds":0, "legs":{"fixture":3}, "routed_at":crate::seat_admission::clock()}});
        let args = json!({"prompt":"review", "wait_seconds":wait,
            "card":{"native_writer_run":writer}});
        let (result, launched) = review(&state, &parts(3), &route, args, |_| {
            std::fs::write(&cancelled, "").unwrap();
            "exit 1".into()
        });
        assert_eq!(launched.len(), 1, "{wait}: {result}");
        assert_eq!(
            result["stopped"], "review_writer_cancelled",
            "{wait}: {result}"
        );
        assert_eq!(
            result["reason"], "review_writer_cancelled",
            "{wait}: {result}"
        );
        assert_eq!(result["verdict"], "FAIL", "{wait}: {result}");
    }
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

/// A surviving child process outranks the provider's answer as the seat's reason.
#[test]
fn a_gone_model_never_hides_an_incomplete_kill() {
    let work = tempfile::tempdir().unwrap();
    let state = work.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let writer = "run-00000000000000000000000000000001";
    let extra = json!({"reason":"kill_incomplete", "survivors":[42],
        "stderr_tail":format!("HTTP 410: {GONE}")});
    let mut record = crate::runs::create(&state, writer, "local", extra, Status::Running)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let leg = json!({"id":"fixture","harness":"fixture","model":"first-free","family":"f"});
    assert!(crate::review_part_executor::stop::refuse_gone(
        &state,
        Some(writer),
        &mut record,
        &leg
    ));
    assert_eq!(record.get("reason"), Some(&json!("kill_incomplete")));
    assert_eq!(
        record.get("refused_legs").unwrap()[0]["model"],
        "first-free"
    );
}
