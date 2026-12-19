use super::*;
use std::cell::Cell;

#[test]
fn split_polling_refreshes_only_after_a_slot_has_been_reserved() {
    let work = tempfile::tempdir().unwrap();
    let state = work.path();
    let scopes = fixture_scopes();
    let runs = fixture_runs(state);
    let leg =
        json!({"id":"fixture","harness":"opencode","model":"opencode-go/fixture","family":"muse"});
    let capacity = json!({"legs":{"fixture":1}});
    let plan = json!({"first_leg":leg,"legs":[leg],"seat_admission":capacity});
    let held = crate::seat_admission::reserve_now(state, &leg, &capacity)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message))
        .unwrap();
    let calls = Cell::new(0);
    let refresh = &mut |_: &Value| {
        calls.set(calls.get() + 1);
        Err(crate::errors::ToolError::Refused {
            kind: crate::errors::RefusalKind::LegBinding("conflicting_binding"),
            message: "conflicting_binding: queued fixture changed".into(),
            legs: vec![],
        })
    };
    let mut dispatch = |seconds| {
        let args = json!({"role":"review","prompt":"fixture","wait_seconds":seconds,"card":{"review_parts":true}});
        crate::review_part_executor::run(
            &runs,
            state,
            args.as_object().unwrap(),
            "fixture",
            &json!("review"),
            &plan,
            &leg,
            state,
            false,
            &scopes,
            refresh,
            &mut |_, _| panic!("blocked binding reached rendering"),
        )
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message))
    };
    assert_eq!(dispatch(0.25)["reason"], "review_parts_waiting_for_slots");
    assert_eq!(calls.get(), 0);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(120));
            drop(held);
        });
        assert_eq!(
            dispatch(1.5)["reason"],
            "conflicting_binding: queued fixture changed"
        );
    });
    assert_eq!(calls.get(), 1);
    assert!(crate::seat_admission::reserve_now(state, &leg, &capacity).is_ok());
}

#[test]
fn split_refusals_report_the_first_binding_denied() {
    let work = tempfile::tempdir().unwrap();
    let state = work.path();
    let scopes = fixture_scopes();
    let runs = fixture_runs(state);
    let initial =
        json!({"id":"z-first","harness":"opencode","model":"opencode-go/first","family":"muse"});
    let alternate =
        json!({"id":"a-second","harness":"opencode","model":"opencode-go/second","family":"muse"});
    let plan = json!({"first_leg":initial,"legs":[initial,alternate]});
    let args =
        json!({"role":"review","prompt":"fixture","wait_seconds":1,"card":{"review_parts":true}});
    let result = crate::review_part_executor::run(
        &runs,
        state,
        args.as_object().unwrap(),
        "fixture",
        &json!("review"),
        &plan,
        &initial,
        state,
        false,
        &scopes,
        &mut |row| {
            Err(crate::errors::ToolError::Refused {
                kind: crate::errors::RefusalKind::LegBinding("stale_binding"),
                message: format!("stale_binding: {}", row["id"].as_str().unwrap()),
                legs: vec![],
            })
        },
        &mut |_, _| panic!("denied binding reached rendering"),
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(result["reason"], "stale_binding: z-first");
}
