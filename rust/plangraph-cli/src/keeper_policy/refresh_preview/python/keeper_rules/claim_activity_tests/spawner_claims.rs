use super::{clock, keeper_handler, Fixture, Object, KEY, START};
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, interpreter_with, start_daemon_with_rules_without_serving,
};
use crate::keeper_policy::refresh_preview::python::claim::tests::keeper_postgres;
use crate::keeper_policy::refresh_preview::python::spawner_claims::enabled;
use serde_json::{json, Value};

#[path = "spawner_claims_regressions.rs"]
mod regressions;

const FIRST: &str = "run-first";
const SECOND: &str = "run-second";

/// Explicitly enable spawner leases through daemon startup.
fn start_spawner_claims(py: &super::Python) {
    start_daemon_with_rules_without_serving(py, &json!({"spawner_claims_enabled":true}));
}

/// The startup setting requires an explicit boolean opt-in.
#[test]
fn spawner_login_claim_setting_requires_boolean_opt_in() {
    let Some(py) = interpreter_for(
        module_path!(),
        "spawner_login_claim_setting_requires_boolean_opt_in",
    ) else {
        return;
    };
    for (config, expected) in [
        (json!({}), false),
        (json!({"spawner_claims_enabled":false}), false),
        (json!({"spawner_claims_enabled":true}), true),
    ] {
        assert_eq!(enabled(&py, &py.json(&config).unwrap()), Ok(expected));
    }
    let bad_config = py.json(&json!({"spawner_claims_enabled":"true"})).unwrap();
    assert_eq!(
        enabled(&py, &bad_config).unwrap_err(),
        "spawner_claims_enabled must be a boolean"
    );
}

/// Exercise a spawner write using the actual dispatch and its Python request body.
fn send_body(fixture: &Fixture<'_>, verb: &str, body: &Object<'_>) -> Result<Value, String> {
    let py = fixture.py;
    dispatch(
        fixture,
        &spawner(fixture),
        "_request_write",
        &[&py.text(verb).unwrap(), body],
    )
    .map(|mut reply| reply[0].take())
}

/// Make a scoped login using Keeper authentication.
fn spawner<'py>(fixture: &Fixture<'py>) -> Object<'py> {
    spawner_named(fixture, "fixture-spawner")
}

/// Authenticate a spawner principal by fixture name.
fn spawner_named<'py>(fixture: &Fixture<'py>, name: &str) -> Object<'py> {
    let py = fixture.py;
    let auth = py.module("plangraph.keeper.auth").unwrap();
    let token = auth
        .method(
            "add_principal",
            &[
                &fixture.conn,
                &py.text(name).unwrap(),
                &py.text("spawner").unwrap(),
                &py.json(&["demo"]).unwrap(),
            ],
        )
        .unwrap();
    auth.method("authenticate", &[&fixture.conn, &token])
        .unwrap()
}

/// Pass arbitrary arguments to the actual Keeper handler and keep its refusal details.
fn dispatch(
    fixture: &Fixture<'_>,
    principal: &Object<'_>,
    method: &str,
    inputs: &[&Object<'_>],
) -> Result<Value, String> {
    dispatch_extra(fixture, principal, method, inputs, "")
}

fn dispatch_extra(
    fixture: &Fixture<'_>,
    principal: &Object<'_>,
    method: &str,
    inputs: &[&Object<'_>],
    extra: &str,
) -> Result<Value, String> {
    let py = fixture.py;
    let mut args = inputs.to_vec();
    args.push(principal);
    let extra = py.text(extra).unwrap();
    if method == "_request_write" {
        args.push(&extra);
    }
    keeper_handler(py, fixture)
        .attr(method)
        .unwrap()
        .call_preserving_error(&args, || Ok(()))
        .unwrap()
        .map(|reply| reply.decode_json().unwrap())
        .ok_or_else(|| py.exception_summary().unwrap())
}

/// Run the daemon's ready callback with the optional write routes enabled.
fn ready_routes(py: &super::Python, fixture: &Fixture<'_>) {
    let handler = keeper_handler(py, fixture);
    let server = handler.attr("server").unwrap();
    let types = py.module("types").unwrap();
    let config = types.method("SimpleNamespace", &[]).unwrap();
    config
        .set(
            "db",
            &py.json(&fixture.root.path().join("items.db")).unwrap(),
        )
        .unwrap();
    let proof = fixture.root.path().join("proof");
    pg_worker_core::run::record_io::create_private_dir(&proof).unwrap();
    config
        .set(
            "_data",
            &py.json(&json!({
                "lift":{"owner_login":"fixture-owner"},
                "part_review_reconciliation":{"dispatcher":"fixture-dispatcher","proof_root":proof},
            }))
            .unwrap(),
        )
        .unwrap();
    server.set("config", &config).unwrap();
    server
        .set("RequestHandlerClass", &handler.attr("__class__").unwrap())
        .unwrap();
    let routes = py.module("plangraph.keeper.api_routes").unwrap();
    let refresh = routes.method("MergeRefresh", &[&server]).unwrap();
    server.set("merge_refresh", &refresh).unwrap();
    let ready = py.daemon_ready(&py.dict().unwrap()).unwrap();
    if ready
        .call_preserving_error(&[&server], || Ok(()))
        .unwrap()
        .is_none()
    {
        let (kind, error, _) = py.take_exception().unwrap();
        let kind = py.decode(&kind.attr("__name__").unwrap()).unwrap();
        let message = py.module("builtins").unwrap().method("str", &[&error]);
        panic!(
            "Keeper ready callback: {kind}: {}",
            py.decode(&message.unwrap()).unwrap()
        );
    }
}

/// An ignored member may contain a JSON number outside Rust's finite float range.
#[test]
fn spawner_login_ignores_out_of_range_numbers_outside_run_id() {
    with_postgres(
        module_path!(),
        "spawner_login_ignores_out_of_range_numbers_outside_run_id",
        |fixture| {
            let py = fixture.py;
            start_spawner_claims(py);
            let body = py
                .module("json")
                .unwrap()
                .method(
                    "loads",
                    &[&py
                        .text(&format!(
                            r#"{{"key":"{KEY}","run_id":"{FIRST}","ignored":1e999}}"#
                        ))
                        .unwrap()],
                )
                .unwrap();
            assert!(send_body(fixture, "claim", &body).unwrap()["epoch"].is_u64());
        },
    );
}

/// A malformed item key is audited as validation rather than bound into SQL.
#[test]
fn spawner_login_audits_malformed_claim_key() {
    with_postgres(
        module_path!(),
        "spawner_login_audits_malformed_claim_key",
        |fixture| {
            let py = fixture.py;
            start_spawner_claims(py);
            let body = py.json(&json!({"key":{}})).unwrap();
            let error = send_body(fixture, "claim", &body).unwrap_err();
            assert!(error.contains("validation"), "{error}");
            assert_eq!(
                fixture.text_of(
                    "SELECT CAST(COUNT(*) AS TEXT) FROM audit_log \
        WHERE action='claim' AND code='validation' AND key IS NULL"
                ),
                "1"
            );
        },
    );
}
/// The native CLI sends the launch binding as a JSON member of the original write.
#[test]
fn spawner_login_native_client_serializes_the_run_id() {
    let Some(py) = interpreter_with(
        module_path!(),
        "spawner_login_native_client_serializes_the_run_id",
        |child| {
            child
                .env(crate::keeper_policy::refresh_preview::CLAIM_RUN_ENV, FIRST)
                .env("PG_EPOCH", "7")
                .env_remove("PG_TOKEN_FILE");
        },
    ) else {
        return;
    };
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let reply = py
        .json(&json!({"results":[{"key":KEY,"epoch":1}]}))
        .unwrap();
    let call = mock.call(&[], &[("return_value", &reply)]).unwrap();
    let cli = py.module("plangraph.keeper.cli_verbs").unwrap();
    cli.attr("Session").unwrap().set("call", &call).unwrap();
    for (arguments, body) in [
        (
            vec!["claim-batch", "--json", KEY],
            json!({"keys":[KEY],"run_id":FIRST}),
        ),
        (
            vec!["heartbeat-batch", "--json", "--claim", KEY, "7"],
            json!({"claims":[{"key":KEY,"epoch":7}],"run_id":FIRST}),
        ),
        (
            vec!["release", "--json", KEY],
            json!({"key":KEY,"epoch":7,"run_id":FIRST}),
        ),
    ] {
        assert_eq!(
            py.deployment_client(&arguments.into_iter().map(str::to_owned).collect::<Vec<_>>()),
            Ok(0)
        );
        let keywords: Value = call
            .attr("call_args")
            .unwrap()
            .attr("kwargs")
            .unwrap()
            .decode_json()
            .unwrap();
        assert_eq!(keywords["body"], body);
    }
}

/// Compare actual reads and enforce the spawner policy across every registered write.
#[test]
fn spawner_login_dispatch_checks_every_registered_write_and_real_reads() {
    with_postgres(
        module_path!(),
        "spawner_login_dispatch_checks_every_registered_write_and_real_reads",
        |fixture| {
            let py = fixture.py;
            clock(py, fixture);
            let principal = spawner(fixture);
            let read = |verb| {
                dispatch(
                    fixture,
                    &principal,
                    "_read",
                    &[
                        &py.text(verb).unwrap(),
                        &py.text("").unwrap(),
                        &py.json(&json!({"key":[KEY], "fmt":["json"]})).unwrap(),
                    ],
                )
                .unwrap()
            };
            let read_verbs = ["whoami", "show", "snapshot"];
            let before = read_verbs.map(read);
            assert_eq!(before[0][0]["role"], "spawner");
            assert_eq!(before[1][0]["key"], KEY);

            let send = |name: &str, epoch: &Value| {
                dispatch(
                    fixture,
                    &principal,
                    "_request_write",
                    &[
                        &py.text(name).unwrap(),
                        &py.json(
                            &json!({"key":KEY,"card":KEY,"epoch":epoch,"exit_class":"check_fail",
            "run":{"run_id":SECOND,"phase":"finished","rc":0}}),
                        )
                        .unwrap(),
                    ],
                )
            };
            let legacy = [
                "ack_message",
                "admit_seat_verdict",
                "governor_override",
                "post_message",
                "record_spawn_attempt",
            ];
            let legacy_before = legacy.map(|verb| send(verb, &json!(1)));
            start_spawner_claims(py);
            ready_routes(py, fixture);
            assert_eq!(read_verbs.map(read), before);
            let old = fixture.call("claim", "lead", &[json!(KEY)]).unwrap();
            dispatch(
                fixture,
                &principal,
                "_request_write",
                &[
                    &py.text("record_run").unwrap(),
                    &py.json(
                        &json!({"key":KEY,"run":{"run_id":"run-legacy","phase":"finished","rc":0}}),
                    )
                    .unwrap(),
                ],
            )
            .unwrap();
            fixture
                .call("release", "lead", &[json!(KEY), old["epoch"].clone()])
                .unwrap();
            let granted = dispatch(
                fixture,
                &principal,
                "_request_write",
                &[
                    &py.text("claim").unwrap(),
                    &py.json(&json!({"key":KEY, "run_id":FIRST})).unwrap(),
                ],
            )
            .unwrap();
            let epoch = granted[0]["epoch"].clone();
            assert!(epoch.as_u64().unwrap() > old["epoch"].as_u64().unwrap());

            let routes = py.module("plangraph.keeper.api_routes").unwrap();
            let writes = routes.attr("WRITE_VERBS").unwrap();
            writes
                .method("add", &[&py.text("fixture_future_write").unwrap()])
                .unwrap();
            let sorted = py.module("builtins").unwrap().attr("sorted").unwrap();
            let table: Vec<String> = sorted.call(&[&writes], &[]).unwrap().decode_json().unwrap();
            for verb in table {
                let after = if matches!(verb.as_str(), "heartbeat" | "release") {
                    send(&verb, &epoch)
                } else {
                    send(&verb, &json!(1))
                };
                if let Some(index) = legacy.iter().position(|name| *name == verb) {
                    assert_eq!(after, legacy_before[index], "{verb}");
                } else if verb == "record_run" {
                    assert!(
                        matches!(&after, Err(error) if error.contains("conflict") && error.contains("run-bound")),
                        "{verb}: {after:?}"
                    );
                } else if verb == "heartbeat_batch" {
                    assert!(
                        matches!(&after, Err(error) if error.contains("role 'spawner' may not")),
                        "{verb}: {after:?}"
                    );
                } else if matches!(
                    verb.as_str(),
                    "claim" | "claim_batch" | "heartbeat" | "release"
                ) {
                    assert!(
                        matches!(&after, Err(error) if error.contains("forbidden") && error.contains("require a valid run_id")),
                        "{verb}: {after:?}"
                    );
                } else {
                    assert!(
                        after.is_err(),
                        "{verb} succeeded with the incomplete fixture body: {after:?}"
                    );
                }
            }
        },
    );
}

/// Run the same production dispatch against the disposable PostgreSQL Keeper fixture.
#[test]
fn postgres_spawner_login_claims_and_fences_its_run() {
    with_postgres(
        module_path!(),
        "postgres_spawner_login_claims_and_fences_its_run",
        exercise,
    );
}

#[test]
fn sqlite_spawner_login_claims_and_fences_its_run() {
    let Some(py) = interpreter_for(
        module_path!(),
        "sqlite_spawner_login_claims_and_fences_its_run",
    ) else {
        return;
    };
    exercise(&Fixture::unbound(&py));
}

/// Apply the spec and predecessor checks using the production PostgreSQL schema.
#[test]
fn postgres_spawner_login_claim_keeps_spec_and_predecessor_gates() {
    with_postgres(
        module_path!(),
        "postgres_spawner_login_claim_keeps_spec_and_predecessor_gates",
        exercise_guards,
    );
}

/// Set up a fresh schema and run the requested Store scenario inside its interpreter.
fn with_postgres(module: &str, name: &str, scenario: impl FnOnce(&Fixture<'_>)) {
    const ENABLED: &str = "PG_SPAWNER_LEASE_POSTGRES_FIXTURE";
    let Some(py) = interpreter_with(module, name, |child| {
        child.env_remove(ENABLED);
        let postgres = keeper_postgres::runtime();
        if let Some(postgres) = &postgres {
            child.env(ENABLED, "1");
            for (key, value) in postgres.get_envs() {
                match value {
                    Some(value) => child.env(key, value),
                    None => child.env_remove(key),
                };
            }
        }
        postgres
    }) else {
        return;
    };
    if std::env::var_os(ENABLED).is_none() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let db = py
        .module("plangraph.keeper.db")
        .unwrap()
        .attr("open_db")
        .unwrap();
    let conn = db
        .call(
            &[&py
                .text(root.path().join("items.db").to_str().unwrap())
                .unwrap()],
            &[("create", &py.json(&true).unwrap())],
        )
        .unwrap();
    scenario(&Fixture::with_conn(&py, conn, root));
}

/// Check the same lease behavior against the fixture's active backend.
fn exercise(fixture: &Fixture<'_>) {
    let py = fixture.py;
    start_spawner_claims(py);
    let clock = clock(py, fixture);
    let handler = keeper_handler(py, fixture);
    let auth = py.module("plangraph.keeper.auth").unwrap();
    let login = |name, project| {
        auth.method(
            "add_principal",
            &[
                &fixture.conn,
                &py.text(name).unwrap(),
                &py.text("spawner").unwrap(),
                &py.json(&json!([project])).unwrap(),
                &py.text("codex").unwrap(),
            ],
        )
        .unwrap()
    };
    let token = login("launch-spawner", "demo");
    let outside = login("outside-spawner", "other");
    let send = |token: &Object<'_>, verb: &str, body: Value| {
        let principal = auth
            .method("authenticate", &[&fixture.conn, token])
            .unwrap();
        dispatch(
            fixture,
            &principal,
            "_request_write",
            &[&py.text(verb).unwrap(), &py.json(&body).unwrap()],
        )
        .map(|mut reply| reply[0].take())
    };
    assert!(send(&outside, "claim", json!({"key":KEY,"run_id":FIRST}))
        .unwrap_err()
        .contains("forbidden"));
    for (verb, body) in [
        ("claim", json!({"key":KEY})),
        ("claim_batch", json!({"keys":[KEY]})),
        ("heartbeat_batch", json!({"claims":[{"key":KEY,"epoch":1}]})),
    ] {
        assert!(send(&token, verb, body).unwrap_err().contains("forbidden"));
    }
    let old = fixture.call("claim", "lead", &[json!(KEY)]).unwrap();
    let old_epoch = &old["epoch"];
    assert_foreign_claim_refused(|verb, body| send(&token, verb, body), old_epoch);
    fixture
        .call("release", "lead", &[json!(KEY), old["epoch"].clone()])
        .unwrap();
    let replay = || {
        let auth_header = format!("Bearer {}", py.decode(&token).unwrap());
        handler
            .set(
                "headers",
                &py.json(&json!({
                    "Idempotency-Key":"fixture-first","Authorization":auth_header,
                }))
                .unwrap(),
            )
            .unwrap();
        let principal = auth
            .method("authenticate", &[&fixture.conn, &token])
            .unwrap();
        handler
            .method(
                "_request_write",
                &[
                    &py.text("claim").unwrap(),
                    &py.json(&json!({"key":KEY,"run_id":FIRST})).unwrap(),
                    &principal,
                    &py.text("").unwrap(),
                ],
            )
            .unwrap()
            .decode_json::<Value>()
            .unwrap()
    };
    let first = replay();
    assert_eq!(first[1], false);
    let claim = &first[0];
    let epoch = claim["epoch"].as_u64().unwrap();
    assert!(send(&token, "claim", json!({"key":KEY,"run_id":SECOND}))
        .unwrap_err()
        .contains("conflict"));
    let park = send(
        &token,
        "park",
        json!({"card":KEY,"epoch":epoch,"exit_class":"check_fail"}),
    );
    assert!(
        matches!(&park, Err(error) if error.contains("forbidden")),
        "{park:?}"
    );
    assert_eq!(fixture.show(KEY)["epoch"], epoch);
    assert_eq!(
        fixture.text_of(
            "SELECT CAST(COUNT(*) AS TEXT) FROM audit_log \
        WHERE action='worker_park' AND code='forbidden' AND key IS NOT NULL"
        ),
        "1"
    );
    fixture.sql(
        r#"INSERT INTO principals(name,role,projects,active)
           VALUES('some-worker','worker','["demo"]',1)"#,
    );
    for (verb, mut body) in [
        ("delegate", json!({"worker":"some-worker"})),
        (
            "add_evidence",
            json!({"kind":"decision","ref":{"id":"D-1"}}),
        ),
        ("submit", json!({})),
        ("close_on_decision", json!({"decision_ref":"D-1000"})),
    ] {
        body["key"] = json!(KEY);
        body["epoch"] = json!(epoch);
        body["run_id"] = json!(FIRST);
        assert!(
            send(&token, verb, body).unwrap_err().contains("forbidden"),
            "{verb}"
        );
    }
    assert_eq!(
        fixture.text_of(
            "SELECT CAST(COUNT(*) AS TEXT) FROM audit_log \
        WHERE action='submit' AND code='forbidden' AND key='demo:LAMPS'"
        ),
        "1"
    );
    for (run, requested_epoch, code) in [
        (SECOND, epoch, "forbidden"),
        (FIRST, epoch - 1, "epoch_stale"),
    ] {
        let body = || json!({"key":KEY,"epoch":requested_epoch,"run_id":run});
        assert!(send(&token, "heartbeat", body())
            .unwrap_err()
            .contains(code));
        assert!(send(&token, "release", body()).unwrap_err().contains(code));
        let reply = send(
            &token,
            "heartbeat_batch",
            json!({"claims":[{"key":KEY,"epoch":requested_epoch}],"run_id":run}),
        )
        .unwrap();
        assert_eq!(reply["results"][0]["error"], code);
    }
    for (verb, body) in [
        ("heartbeat", json!({"key":KEY,"epoch":epoch})),
        (
            "heartbeat_batch",
            json!({"claims":[{"key":KEY,"epoch":epoch}]}),
        ),
        ("release", json!({"key":KEY,"epoch":epoch})),
    ] {
        assert!(send(&token, verb, body).unwrap_err().contains("forbidden"));
    }
    clock
        .set("return_value", &py.json(&(START + 180)).unwrap())
        .unwrap();
    let renewed = send(
        &token,
        "heartbeat",
        json!({"key":KEY,"epoch":epoch,"run_id":FIRST}),
    )
    .unwrap();
    assert!(renewed["lease_until"].as_str() > claim["lease_until"].as_str());
    let reply = send(
        &token,
        "heartbeat_batch",
        json!({"claims":[{"key":KEY,"epoch":epoch}],"run_id":FIRST}),
    )
    .unwrap();
    assert_eq!(reply["results"][0]["epoch"], epoch);
    assert_eq!(
        send(
            &token,
            "release",
            json!({"key":KEY,"epoch":epoch,"run_id":FIRST})
        )
        .unwrap()["key"],
        KEY
    );
    assert_eq!(replay(), json!([claim, true]));
    assert_eq!(fixture.show(KEY)["state"], "open");
    let resumed = send(&token, "claim_batch", json!({"keys":[KEY],"run_id":FIRST})).unwrap();
    assert_eq!(resumed["results"][0]["epoch"], epoch + 1);
    assert_eq!(replay(), json!([claim, true]));
    for verb in ["heartbeat", "release"] {
        let late = send(
            &token,
            verb,
            json!({"key":KEY,"epoch":epoch,"run_id":FIRST}),
        );
        assert!(late.unwrap_err().contains("epoch_stale"));
    }
    send(
        &token,
        "release",
        json!({"key":KEY,"epoch":epoch+1,"run_id":FIRST}),
    )
    .unwrap();
    let batch = send(&token, "claim_batch", json!({"keys":[KEY],"run_id":SECOND})).unwrap();
    assert_eq!(batch["results"][0]["epoch"], epoch + 2);
    let events = py.module("plangraph.keeper.events").unwrap();
    let read: Value = events
        .method("read_events", &[&fixture.conn])
        .unwrap()
        .decode_json()
        .unwrap();
    let claimed: Vec<_> = read
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["type"] == "claimed")
        .collect();
    assert_eq!(claimed.len(), 4);
    assert!(claimed[0]["payload"].get("run_id").is_none());
    assert_eq!(claimed[1]["payload"]["run_id"], FIRST);
    assert_eq!(claimed[1]["role"], "spawner");
    assert_eq!(claimed[1]["payload"]["epoch"], epoch);
    assert_eq!(claimed[2]["payload"]["run_id"], FIRST);
    assert_eq!(claimed[3]["payload"]["run_id"], SECOND);
    let problems: Value = events
        .method("verify_integrity", &[&fixture.conn])
        .unwrap()
        .decode_json()
        .unwrap();
    assert_eq!(problems, json!([]));
    let hash_problems: Value = events
        .method("verify_chain", &[&fixture.conn])
        .unwrap()
        .decode_json()
        .unwrap();
    assert_eq!(hash_problems, json!([]));
    review_returns(
        fixture,
        &clock,
        |verb, body| send(&token, verb, body),
        epoch + 2,
    );
}

/// Prove that an existing claim cannot be renewed or returned by the spawner login.
fn assert_foreign_claim_refused(
    send: impl Fn(&str, Value) -> Result<Value, String>,
    epoch: &Value,
) {
    for verb in ["heartbeat", "release"] {
        let error = send(verb, json!({"key":KEY,"epoch":epoch,"run_id":FIRST})).unwrap_err();
        assert!(error.contains("forbidden"), "{verb}: {error}");
    }
    let batch = send(
        "heartbeat_batch",
        json!({"claims":[{"key":KEY,"epoch":epoch}],"run_id":FIRST}),
    )
    .unwrap();
    assert_eq!(batch["results"][0]["error"], "forbidden");
}

/// Exercise the real review return and reaper transactions after a fixture submission.
fn review_returns(
    fixture: &Fixture<'_>,
    clock: &Object<'_>,
    send: impl Fn(&str, Value) -> Result<Value, String>,
    epoch: u64,
) {
    let py = fixture.py;
    let auth = py.module("plangraph.keeper.auth").unwrap();
    let reviewer = auth
        .method(
            "add_principal",
            &[
                &fixture.conn,
                &py.text("fixture-reviewer").unwrap(),
                &py.text("reviewer").unwrap(),
                &py.json(&json!(["demo"])).unwrap(),
                &py.text("claude").unwrap(),
            ],
        )
        .unwrap();
    let reviewer = auth
        .method("authenticate", &[&fixture.conn, &reviewer])
        .unwrap();
    std::fs::write(
        fixture.root.path().join("DECISIONS.md"),
        "| ID | Note | Scope |\n|---|---|---|\n| D-1 | decision | Closes: demo:LAMPS |\n",
    )
    .unwrap();
    let submit = |round| {
        fixture
            .store
            .method(
                "_append",
                &[
                    &fixture.principal("router"),
                    &py.text(KEY).unwrap(),
                    &py.text("submitted").unwrap(),
                    &py.json(&json!({"epoch":epoch,"round":round})).unwrap(),
                    &fixture.store.method("now", &[]).unwrap(),
                ],
            )
            .unwrap();
        fixture.sql(&format!("UPDATE items SET state='in_review',round={round},lease_until=NULL,evidence_kinds='[\"decision\"]' WHERE key='demo:LAMPS'"));
    };
    let renew = |epoch| {
        send(
            "heartbeat",
            json!({"key":KEY,"epoch":epoch,"run_id":SECOND}),
        )
    };
    submit(1);
    let changes: Value = fixture
        .store
        .method(
            "verdict",
            &[
                &reviewer,
                &py.text(KEY).unwrap(),
                &py.json(&false).unwrap(),
                &py.text("fixture changes").unwrap(),
            ],
        )
        .unwrap()
        .decode_json()
        .unwrap();
    assert_eq!(changes["state"], "claimed");
    assert_eq!(renew(epoch).unwrap()["epoch"], epoch);
    submit(2);
    let withdrawn = fixture
        .call("withdraw_review", "router", &[json!(KEY), json!("D-1")])
        .unwrap();
    assert_eq!(withdrawn["epoch"], epoch);
    assert_eq!(renew(epoch).unwrap()["epoch"], epoch);
    submit(3);
    let reopened = fixture
        .call(
            "reopen",
            "router",
            &[json!(KEY), json!("fixture reopen"), json!("D-1")],
        )
        .unwrap();
    assert_eq!(reopened["epoch"], epoch + 1);
    assert!(renew(epoch).unwrap_err().contains("epoch_stale"));
    assert!(renew(epoch + 1).unwrap_err().contains("forbidden"));
    let batch = send(
        "heartbeat_batch",
        json!({
            "claims":[{"key":KEY,"epoch":epoch+1}],"run_id":SECOND,
        }),
    )
    .unwrap();
    assert_eq!(batch["results"][0]["error"], "forbidden");
    assert!(send(
        "release",
        json!({"key":KEY,"epoch":epoch+1,"run_id":SECOND})
    )
    .unwrap_err()
    .contains("forbidden"));
    clock
        .set("return_value", &py.json(&(START + 86_401)).unwrap())
        .unwrap();
    let system = auth
        .method(
            "Principal",
            &[&py.text("system").unwrap(), &py.text("system").unwrap()],
        )
        .unwrap();
    let reaped: Value = fixture
        .store
        .method("reap", &[&system])
        .unwrap()
        .decode_json()
        .unwrap();
    assert_eq!(reaped["expired"], json!([KEY]));
    assert!(renew(epoch + 1).unwrap_err().contains("bad_state"));
    assert!(send(
        "release",
        json!({"key":KEY,"epoch":epoch+1,"run_id":SECOND})
    )
    .unwrap_err()
    .contains("bad_state"));
    let resumed = send("claim", json!({"key":KEY,"run_id":SECOND})).unwrap();
    assert_eq!(resumed["epoch"], epoch + 2);
    assert!(renew(epoch + 1).unwrap_err().contains("epoch_stale"));
    send(
        "release",
        json!({"key":KEY,"epoch":epoch+2,"run_id":SECOND}),
    )
    .unwrap();
    let lease = fixture
        .store
        .method("_iso", &[&py.json(&(START + 173_000)).unwrap()])
        .unwrap();
    let legacy = py
        .json(&json!({
            "epoch":epoch+3,"claimed_by":"launch-spawner","state":"claimed","round":1,
        }))
        .unwrap();
    fixture
        .store
        .method(
            "_append",
            &[
                &fixture.principal("router"),
                &py.text(KEY).unwrap(),
                &py.text("legacy_state_set").unwrap(),
                &legacy,
                &fixture.store.method("now", &[]).unwrap(),
            ],
        )
        .unwrap();
    fixture.sql(&format!(
        "UPDATE items SET state='claimed',epoch={},claimed_by='launch-spawner',lease_until='{}' WHERE key='demo:LAMPS'",
        epoch + 3,
        py.decode(&lease).unwrap(),
    ));
    assert_eq!(renew(epoch + 3).unwrap()["epoch"], epoch + 3);
}

/// Compare claim preflight answers for the two logins on the active fixture backend.
fn exercise_guards(fixture: &Fixture<'_>) {
    let py = fixture.py;
    let repo = fixture.root.path();
    super::git(repo, &["init", "-q", "-b", "main"], START);
    super::git(
        repo,
        &["commit", "-q", "--allow-empty", "-m", "Fixture"],
        START,
    );
    let git = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .method("GitAdapter", &[&py.json(&json!({"demo":repo})).unwrap()])
        .unwrap();
    fixture.store.attr("ctx").unwrap().set("git", &git).unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let indexes = py.json(&json!({"demo":null})).unwrap();
    let index_read = mock.call(&[], &[("return_value", &indexes)]).unwrap();
    fixture.store.set("_work_indexes", &index_read).unwrap();
    start_daemon_with_rules_without_serving(
        py,
        &json!({"spawner_claims_enabled":true,"repos":{"demo":{"spec_gate":"refuse"}}}),
    );
    let auth = py.module("plangraph.keeper.auth").unwrap();
    let send = |role, key, case| {
        let token = auth
            .method(
                "add_principal",
                &[
                    &fixture.conn,
                    &py.text(&format!("{role}-{key}-{case}")).unwrap(),
                    &py.text(role).unwrap(),
                    &py.json(&json!(["demo"])).unwrap(),
                ],
            )
            .unwrap();
        let principal = auth
            .method("authenticate", &[&fixture.conn, &token])
            .unwrap();
        dispatch(
            fixture,
            &principal,
            "_request_write",
            &[
                &py.text("claim").unwrap(),
                &py.json(&json!({"key":key,"run_id":FIRST})).unwrap(),
            ],
        )
        .unwrap_err()
    };
    for role in ["spawner", "worker"] {
        assert!(send(role, KEY, "spec").contains("needs_spec"), "{role}");
        assert!(
            send(role, "demo:GOAL", "dependency").contains("unfinished dependencies"),
            "{role}"
        );
    }
    let stale_index = py
        .json(&json!({"demo":{
            "stale":true,"reason":"fixture index expired","commits":{},"prs":{},"branches":[]
        }}))
        .unwrap();
    index_read.set("return_value", &stale_index).unwrap();
    let refused = send("spawner", KEY, "index");
    assert!(
        refused.contains("work index unverified: fixture index expired"),
        "{refused}"
    );
    assert_eq!(refused, send("worker", KEY, "index"));
}
