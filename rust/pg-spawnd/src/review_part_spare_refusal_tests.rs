use super::*;
use crate::errors::{RefusalKind, ToolError};
use crate::launch::PreparedLaunch;
use pg_worker_core::run::record::Status;

/// A fallback queue refusal replaces the earlier launch refusal for the same scope.
#[test]
fn review_part_spare_reports_latest_refusal_for_one_scope() {
    let state = tempfile::tempdir().unwrap();
    let runs = fixture_runs(state.path());
    let mut scopes = fixture_scopes();
    scopes.spare = true;
    scopes.covered.extend(1..scopes.plan.manifest.parts.len());
    let args = json!({"card":{"review_parts":true},"prompt":"review","wait_seconds":1})
        .as_object()
        .unwrap()
        .clone();
    let first = json!({"id":"fixture-first"});
    let fallback = json!({"id":"fixture-fallback"});
    let policy = json!({"legs":{"fixture-first":1,"fixture-fallback":1},"routed_at":crate::seat_admission::clock()});
    let route = json!({"first_leg":first,"legs":[first,fallback],"seat_admission":policy});
    let _held = crate::seat_admission::reserve_now(state.path(), &fallback, &policy)
        .ok()
        .flatten()
        .unwrap();
    let first_reason = "seat_leg_limited: fixture-first quota";
    let result = crate::review_part_executor::run::<PreparedLaunch>(
        &runs,
        state.path(),
        &args,
        "local",
        &json!("review"),
        &route,
        &first,
        state.path(),
        false,
        &scopes,
        &mut |state, request| {
            assert_eq!(request["leg"], first, "fallback must refuse in admission");
            let id = request["run_id"].as_str().unwrap();
            crate::runs::create(
                state,
                id,
                "local",
                json!({"role":"review","exit_code":2,"attempts":[{"leg":first}]}),
                Status::Failed,
            )
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
            Err(ToolError::Refused {
                kind: RefusalKind::Spawn,
                message: first_reason.into(),
                legs: vec![],
            })
        },
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(result["part_attempts"][0][0]["failure"], first_reason);
    let refusals = result["spare_refusals"].as_array().unwrap();
    assert_eq!(refusals.len(), 1);
    assert_eq!(refusals[0]["leg"], fallback["id"], "{refusals:?}");
    let reason = refusals[0]["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("seat_queue_timeout: fixture-fallback "),
        "{reason}"
    );
}
