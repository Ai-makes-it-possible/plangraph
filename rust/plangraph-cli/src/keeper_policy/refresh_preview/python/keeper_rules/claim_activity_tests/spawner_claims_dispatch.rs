use super::{
    authenticated_login, clock, dispatch, dispatch_extra, ready_routes,
    regressions::{dissent, snapshot},
    spawner, start_spawner_claims, with_postgres, Fixture, FIRST, KEY, SECOND, START,
};
use serde_json::{json, Value};

const ROLE: &str = "forbidden: role 'spawner' may not do this";
const RUN: &str = "forbidden: spawner lease requests require a valid run_id";
const ITEM_RUN: &str = "forbidden: demo:LAMPS: spawner lease requests require a valid run_id";
const LEASE_ONLY: &str = "forbidden: spawner leases authorize claim, renewal and release only";
const JOURNAL_CONFLICT: &str = "conflict: demo:LAMPS: run_id does not own this claim epoch";

/// Compare actual reads and exercise every registered write on PostgreSQL.
#[test]
fn spawner_login_dispatch_checks_every_registered_write_and_real_reads() {
    with_postgres(
        module_path!(),
        "spawner_login_dispatch_checks_every_registered_write_and_real_reads",
        exercise_dispatch,
    );
}

/// Check the exact reply and persistent claim state for every route.
fn exercise_dispatch(fixture: &Fixture<'_>) {
    let py = fixture.py;
    let clock = clock(py, fixture);
    authenticated_login(fixture, "fixture-worker", "worker", Some("codex"));
    let principal = spawner(fixture);
    let read = |verb| {
        dispatch(
            fixture,
            &principal,
            "_read",
            &[
                &py.text(verb).unwrap(),
                &py.text("").unwrap(),
                &py.json(&json!({"key":[KEY],"fmt":["json"]})).unwrap(),
            ],
        )
        .unwrap()
    };
    let read_verbs = ["whoami", "show", "snapshot"];
    let read_before = read_verbs.map(read);
    assert_eq!(read_before[0][0]["role"], "spawner");
    assert_eq!(read_before[1][0]["key"], KEY);

    let send = |verb: &str, body: &Value| {
        let extra = if verb == "locks" {
            "example%2Frepo/acquire"
        } else {
            ""
        };
        dispatch_extra(
            fixture,
            &principal,
            "_request_write",
            &[&py.text(verb).unwrap(), &py.json(body).unwrap()],
            extra,
        )
    };
    let legacy = [
        "ack_message",
        "admit_seat_verdict",
        "ask_question",
        "attempts",
        "governor_override",
        "locks",
        "post_message",
        "record_spawn_attempt",
    ];
    let legacy_before = legacy.map(|verb| {
        let (body, _) = write_case(verb, &json!(1), "").unwrap();
        send(verb, &body)
    });
    start_spawner_claims(py);
    ready_routes(py, fixture);
    assert_eq!(read_verbs.map(read), read_before);

    let old = fixture.call("claim", "lead", &[json!(KEY)]).unwrap();
    send(
        "record_run",
        &json!({"key":KEY,"run":{"run_id":"run-legacy","phase":"finished","rc":0}}),
    )
    .unwrap();
    fixture
        .call("release", "lead", &[json!(KEY), old["epoch"].clone()])
        .unwrap();
    let grant = send("claim", &json!({"key":KEY,"run_id":FIRST})).unwrap();
    let epoch = &grant[0]["epoch"];
    assert!(epoch.as_u64().unwrap() > old["epoch"].as_u64().unwrap());
    let mut journal = json!({"key":KEY,"run":{"run_id":SECOND,"phase":"finished","rc":0}});
    journal["run"]["writer"] = json!({"model":"codex"});
    let before = snapshot(fixture);
    assert_eq!(send("record_run", &journal).unwrap_err(), JOURNAL_CONFLICT);
    assert_eq!(snapshot(fixture), before);
    assert_eq!(
        fixture.text_of("SELECT CAST(COUNT(*) AS TEXT) FROM audit_log WHERE action='record_run' AND key='demo:LAMPS' AND actor='fixture-spawner' AND ok=0 AND code='conflict'"),
        "1"
    );
    journal["run"]["run_id"] = json!(FIRST);
    assert_eq!(send("record_run", &journal).unwrap()[0]["run_id"], FIRST);
    clock
        .set("return_value", &py.json(&(START + 1)).unwrap())
        .unwrap();
    let lift_hash = active_lift_hash(fixture);
    let mut before = snapshot(fixture);
    let edges = read("show")[0]["depends_on"].clone();

    let routes = py.module("plangraph.keeper.api_routes").unwrap();
    let writes = routes.attr("WRITE_VERBS").unwrap();
    writes
        .method("add", &[&py.text("fixture_future_write").unwrap()])
        .unwrap();
    let sorted = py.module("builtins").unwrap().attr("sorted").unwrap();
    let table: Vec<String> = sorted.call(&[&writes], &[]).unwrap().decode_json().unwrap();
    let mut deviations = Vec::new();
    for verb in table {
        let Some((body, expected)) = write_case(&verb, epoch, &lift_hash) else {
            deviations.push(format!(
                "{verb}: registered write needs a request and expectation"
            ));
            continue;
        };
        let after = send(&verb, &body);
        if after != expected {
            deviations.push(format!("{verb}: expected {expected:?}, got {after:?}"));
        }
        if let Some(index) = legacy.iter().position(|name| *name == verb) {
            if after != legacy_before[index] {
                deviations.push(format!(
                    "{verb}: legacy reply was {:?}, got {after:?}",
                    legacy_before[index]
                ));
            }
        }
        let stored = snapshot(fixture);
        if stored != before {
            deviations.push(format!("{verb}: item rows or events changed"));
        }
        if verb == "edit_definition" && read("show")[0]["depends_on"] != edges {
            deviations.push(format!("{verb}: dependency edges changed"));
        }
        before = stored;
    }
    assert!(deviations.is_empty(), "{}", deviations.join("\n"));
}

/// Create the active list needed for lift-answer to reach message authorization.
fn active_lift_hash(fixture: &Fixture<'_>) -> String {
    fixture.call("create_items", "router", &[json!([{
        "project":"demo","id":"QUESTION","kind":"question","title":"Fixture question",
        "operator":true,"wait":"answer",
        "done_criteria":"Answered.","description":"Decision parts:\nLive: no",
        "choices":{"options":[{"id":"yes","label":"Yes","consequence":"The lamps are lifted."},
            {"id":"no","label":"No","consequence":"The lamps stay in place."}],
            "default":"no","blocks":KEY,"refs":["item:demo:LAMPS"]}
    }, {
        "project":"demo","id":"QUESTION-GOAL","kind":"goal","title":"Decide the fixture question",
        "depends_on":["QUESTION"]
    }])]).unwrap();
    let py = fixture.py;
    let reply = dispatch(
        fixture,
        &fixture.principal("router"),
        "_request_write",
        &[
            &py.text("lift-list").unwrap(),
            &py.json(&json!({"key":"demo:QUESTION","option":"yes","keys":[KEY]}))
                .unwrap(),
        ],
    )
    .unwrap();
    reply[0]["sha256"].as_str().unwrap().to_owned()
}

/// Supply each route's required fields and pin the authorization or established reply.
fn write_case(
    verb: &str,
    epoch: &Value,
    lift_hash: &str,
) -> Option<(Value, Result<Value, String>)> {
    let key = || json!({"key":KEY});
    let binding =
        || json!({"key":KEY,"epoch":epoch,"round":0,"head":"a".repeat(40),"seat_run":"run-seat"});
    let (body, refusal) = match verb {
        "ack_alarm" => (
            json!({"alarm_id":1}),
            "forbidden: ack_alarm is router or system only",
        ),
        "ack_message" => (json!({"seq":1}), ROLE),
        "add_evidence" => (
            json!({"key":KEY,"epoch":epoch,"kind":"decision","ref":{"id":"D-1"}}),
            LEASE_ONLY,
        ),
        "add_evidence_router" => (
            json!({"key":KEY,"kind":"decision","ref":{"id":"D-1"}}),
            ROLE,
        ),
        "admit_seat_verdict" => (
            binding(),
            "round_stale: seat admission is for a different review round",
        ),
        "alarms" => (json!({"card":KEY,"reason":"fixture alarm"}), LEASE_ONLY),
        "answer" => (
            json!({"key":KEY,"text":"fixture answer","decision_id":"D-1"}),
            ROLE,
        ),
        "answer_question" => (json!({"question_id":1,"text":"fixture answer"}), ROLE),
        "apply_ops" => (json!({"ops":[{"op":"cancel","key":KEY}]}), ROLE),
        "ask_question" => (
            json!({"key":"demo:ABSENT","text":"fixture question"}),
            "not_found: no item 'demo:ABSENT'",
        ),
        "attempts" => {
            return Some((
                json!({"card":KEY,"n":1,"exit_class":"check_fail"}),
                Ok(json!([null, false])),
            ))
        }
        "bind_seat_verdict" => (json!({"key":KEY,"ok":true,"binding":binding()}), ROLE),
        "cancel" => (key(), "forbidden: not allowed to manage project 'demo'"),
        "claim" => (key(), RUN),
        "claim_batch" => (json!({"keys":[KEY]}), RUN),
        "claim_watchdog" => (json!({"shadow":true}), ROLE),
        "heartbeat" | "release" => (json!({"key":KEY,"epoch":epoch}), ITEM_RUN),
        "heartbeat_batch" => (json!({"claims":[{"key":KEY,"epoch":epoch}]}), ROLE),
        "close_merged" | "close_merged_auto" => (json!({"key":KEY,"repos_only":true}), ROLE),
        "close_on_decision" => (
            json!({"key":KEY,"epoch":epoch,"decision_ref":"D-1000"}),
            LEASE_ONLY,
        ),
        "complete" => (json!({"card":KEY,"merged_sha":"a".repeat(40)}), LEASE_ONLY),
        "create_items" | "import_items" => (
            json!({"items":[{"project":"demo","id":"NEW","title":"Fixture item","done_criteria":"Checked.","description":"Why: test.\nHow: check."}]}),
            "forbidden: not allowed to manage project 'demo'",
        ),
        "decision_import" => (
            json!({"blob_sha256":"a".repeat(64),"part":1,"parts":1,"content":""}),
            ROLE,
        ),
        "decision_rows" => (
            json!({"project":"demo","by":"fixture","text":"Fixture decision","why":"Fixture reason","kind":"decision"}),
            ROLE,
        ),
        "delegate" => (json!({"key":KEY,"worker":"fixture-worker"}), LEASE_ONLY),
        "edit_definition" => (
            json!({"key":KEY,"fields":{"depends_on":["demo:QUESTION"]}}),
            LEASE_ONLY,
        ),
        "fixture_future_write" => (json!({}), "not_found: no write verb 'fixture_future_write'"),
        "feeder_backoff" => (
            json!({"op":"reserve","attempt":"fixture-attempt","host":"fixture-host","members":[{"key":KEY,"epoch":epoch}]}),
            "forbidden: role \"spawner\" may not start items",
        ),
        "governor_override" => {
            return Some((
                json!({"start_kind":"planner","initiator":"operator","reason":"fixture override"}),
                Ok(json!([{"logged":true},false])),
            ))
        }
        "grant_apply" | "revoke_apply" => (json!({"principal":"lead","project":"demo"}), ROLE),
        "incident" => (json!({"key":KEY,"text":"fixture incident"}), ROLE),
        "ingest_host_sample" => (
            json!({"host_id":"fixture-host"}),
            "forbidden: host ingest token required",
        ),
        "jev_outcome" | "jev_shadow" => (json!({"card":KEY}), ROLE),
        "land" => (
            json!({"repo":"example/repo","action":"timeline","batch_key":KEY}),
            ROLE,
        ),
        "lift" => (json!({"answer":1,"keys":[KEY]}), ROLE),
        "lift-answer" => (
            json!({"message":{"key":"demo:QUESTION","from":"fixture-spawner","to":"desk",
            "body":{"lift_sha256":lift_hash}}}),
            ROLE,
        ),
        "lift-list" => (
            json!({"key":"demo:QUESTION","option":"yes","keys":[KEY]}),
            ROLE,
        ),
        "locks" => (
            json!({"owner":"fixture"}),
            "validation: ttl_s must be an integer in 1..86400",
        ),
        "migrate_descriptions" | "reap" => (json!({}), ROLE),
        "mint_host_token" | "revoke_host_token" => (
            json!({"host_id":if verb == "mint_host_token" { json!("fixture-host") } else { json!(1) }}),
            ROLE,
        ),
        "mint_run_token" => (json!({"key":KEY,"role":"writer","run_id":FIRST}), ROLE),
        "park" => (
            json!({"card":KEY,"epoch":epoch,"exit_class":"check_fail"}),
            LEASE_ONLY,
        ),
        "part_review_context" => (
            key(),
            "forbidden: dispatcher is outside the requested project",
        ),
        "part_review_receipts" => (
            json!({"project":"demo","since":START,"until":START+1}),
            "forbidden: part receipt coverage requires all-project access",
        ),
        "part_review_reconcile" => (
            dissent(epoch.as_u64().unwrap(), &"b".repeat(40)),
            "forbidden: dispatcher is outside the requested project",
        ),
        "phase_finish" => (
            json!({"key":KEY,"branch":"main","head":"a".repeat(40)}),
            ROLE,
        ),
        "phase_plan" => (key(), ROLE),
        "post_message" => (
            json!({"from":"fixture-spawner","to":"fixture-router","body":"fixture message"}),
            ROLE,
        ),
        "reconfirm" => (json!({"key":KEY,"decision":"D-1"}), ROLE),
        "record_run" => {
            return Some((
                json!({"key":KEY,"run":{"run_id":FIRST,"phase":"finished","rc":0}}),
                Ok(json!([{"key":KEY,"run_id":FIRST,"phase":"finished","duplicate":true}, false])),
            ))
        }
        "record_spawn_attempt" => (
            json!({"exit_class":"check_fail"}),
            "validation: attempt_id is required",
        ),
        "rehome" => (json!({"key":KEY,"new_project":"else"}), ROLE),
        "reopen" | "withdraw_review" | "waive_second_family" => {
            (json!({"key":KEY,"decision_id":"D-1"}), ROLE)
        }
        "replay" => (
            json!({"entries":[receipt(epoch)]}),
            "forbidden: only a run token may use write receipts",
        ),
        "requeue" => (json!({"key":KEY,"reason":"fixture requeue"}), ROLE),
        "resignal_question" => (
            json!({"question_id":1}),
            "forbidden: resignal_question is router or system only",
        ),
        "review_return" => (
            json!({"key":KEY,"epoch":epoch,"updated_at":"2027-01-15T08:00:00Z",
            "head":null,"reason":"fixture return"}),
            ROLE,
        ),
        "set_kind" => (json!({"key":KEY,"kind":"task"}), ROLE),
        "set_legacy_state" => (json!({"key":KEY,"state":"in_review"}), ROLE),
        "set_metrics" => (json!({"day":"2026-01-01","items":[]}), ROLE),
        "set_priority" => (json!({"key":KEY,"n":5}), ROLE),
        "spec_gate" => (json!({"claim_for_spec":KEY}), ROLE),
        "submit" => (json!({"key":KEY,"epoch":epoch}), LEASE_ONLY),
        "verdict" => (json!({"key":KEY,"ok":false}), ROLE),
        "worker_claim" => (json!({"card":KEY}), ROLE),
        "write_receipt" => (
            receipt(epoch),
            "forbidden: only a run token may use write receipts",
        ),
        _ => return None,
    };
    Some((body, Err(refusal.to_owned())))
}

/// Use the same well-formed heartbeat receipt for both receipt transports.
fn receipt(epoch: &Value) -> Value {
    json!({"id":"a".repeat(32),"verb":"heartbeat","body":{"key":KEY,"epoch":epoch}})
}
