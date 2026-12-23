//! The finish reason of a gateway attempt when the gateway stores no contents of calls.
use super::*;

/// Return the served row as the gateway keeps it without stored contents.
fn bare(url: &Url) -> Result<Value, &'static str> {
    if url.path() != "/api/usage/call-logs" {
        return Err("no stored detail");
    }
    let mut rows = matched(url)?;
    rows[2].as_object_mut().unwrap().remove("finishReason");
    Ok(rows)
}

/// Save one completed review whose closed event log ends with the given step frames.
fn reviewed(fetch: Fetch, steps: &[Value]) -> (Value, Value) {
    reviewed_after(fetch, steps, json!([]))
}

/// The same review on a run that already holds these capture events.
fn reviewed_after(fetch: Fetch, steps: &[Value], events: Value) -> (Value, Value) {
    let state = tempfile::tempdir().unwrap();
    let run = format!("run-{:032x}", 7);
    let leg =
        json!({"id":"opencode-go-muse-ember","harness":"opencode","family":"muse","model":MUSE});
    let mut spec = launch(MUSE, "opencode-go", Some(URL));
    let mut attempt = bind_attempt(&mut spec, &leg, &run, JOB, || Some(URL.into())).unwrap();
    attempt.fetch = fetch;
    attempt.delay = Duration::ZERO;
    let mut record = crate::runs::create(
        state.path(),
        &run,
        "fixture",
        json!({"role":"review","attempts":[{"leg":leg}],"job_id":JOB,"head_sha":HEAD,
            "exit_code":0,"test_gaming":false,"verdict":"PASS","stdout_tail":"","events":events}),
        Status::Running,
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let answer = format!("HEAD: {HEAD}\nFILES READ: src/item.rs\nTEST-GAMING: no\nVERDICT: PASS");
    let mut frames = vec![
        json!({"type":"step_start","part":{}}),
        json!({"type":"text","part":{"text":answer}}),
    ];
    frames.extend_from_slice(steps);
    let log = record.path().with_file_name("live.log");
    let text: String = frames.iter().map(|frame| format!("{frame}\n")).collect();
    std::fs::write(&log, text).unwrap();
    record.set("live_log", json!(log));
    crate::runs::finish_with_allowlist(
        &mut record,
        Status::Completed,
        &leg,
        1,
        &Default::default(),
        &Value::Null,
        Some(&attempt),
    );
    let evidence = std::fs::read(log.with_file_name("seat").join("evidence.json")).unwrap();
    (
        record.to_value(),
        serde_json::from_slice(&evidence).unwrap(),
    )
}

/// The last step event of a run, as OpenCode writes it.
fn step(reason: &str) -> Value {
    json!({"type":"step_finish","part":{"reason":reason}})
}

/// A row without contents takes the client's stop, and the evidence says so.
#[test]
fn bare_row_takes_the_client_stop_and_names_its_source() {
    let (record, evidence) = reviewed(bare, &[step("stop")]);
    for row in [&record, &record["attempts"][0]] {
        assert_eq!(row["witness_kind"], WITNESS_KIND);
        assert_eq!(row["finish_reason"], "stop");
        assert_eq!(row["finish_reason_source"], "client");
    }
    assert_eq!(evidence["finish_reason_source"], "client");
    assert_eq!(evidence["verdict"], "PASS", "{evidence}");
}

/// A truncated or unfinished client run is never a pass.
#[test]
fn bare_row_refuses_a_length_stop_and_a_missing_step_event() {
    for (steps, finish) in [
        (vec![step("length")], json!("length")),
        (vec![], Value::Null),
        (
            vec![step("stop"), json!({"type":"step_start","part":{}})],
            Value::Null,
        ),
    ] {
        let (record, evidence) = reviewed(bare, &steps);
        assert_eq!(record["finish_reason"], finish, "{steps:?}");
        assert_eq!(evidence["verdict"], "HALT", "{steps:?}");
    }
}

/// Two present and different finish reasons withdraw the whole witness.
#[test]
fn row_and_step_event_that_differ_are_refused() {
    let (record, evidence) = reviewed(matched, &[step("length")]);
    for row in [&record, &record["attempts"][0]] {
        assert_eq!(row["served_model"], "unwitnessed");
        assert_eq!(
            row["served_witness_reason"],
            "gateway and client finish reasons differ"
        );
        assert!(row["witness_kind"].is_null());
        assert!(row["finish_reason"].is_null());
    }
    assert_eq!(evidence["verdict"], "HALT");
}

/// A log that lost an append may end on an earlier step, so it names no reason.
#[test]
fn a_cut_live_log_names_no_client_reason() {
    let lost = json!([{"event":"live_log_error","error":"StorageFull"}]);
    let (record, evidence) = reviewed_after(bare, &[step("stop")], lost);
    assert!(record["finish_reason"].is_null(), "{record}");
    assert_eq!(evidence["verdict"], "HALT", "{evidence}");
    // The log of an attempt before a retry was archived; its lost append says nothing here.
    let before =
        json!([{"event":"live_log_error"},{"event":"review_transport_retry","from":"a","to":"a"}]);
    let (record, evidence) = reviewed_after(bare, &[step("stop")], before);
    assert_eq!(record["finish_reason"], "stop", "{record}");
    assert_eq!(evidence["verdict"], "PASS", "{evidence}");
}

/// A row that agrees with the client stays the named source.
#[test]
fn row_and_step_event_that_agree_name_the_gateway() {
    let (record, evidence) = reviewed(matched, &[step("stop")]);
    assert_eq!(record["finish_reason"], "stop");
    assert_eq!(evidence["finish_reason_source"], "gateway");
    assert_eq!(evidence["verdict"], "PASS", "{evidence}");
}
