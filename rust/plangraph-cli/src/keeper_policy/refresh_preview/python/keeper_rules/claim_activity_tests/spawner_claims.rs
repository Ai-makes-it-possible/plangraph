use super::{clock, keeper_handler, Fixture, Object, KEY, START};
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, interpreter_with, start_daemon_with_rules_without_serving,
    start_daemon_without_serving,
};
use crate::keeper_policy::refresh_preview::python::claim::tests::keeper_postgres;
use crate::keeper_policy::refresh_preview::python::{
    batch::{invoke, method},
    MethodDef, Raw,
};
use serde_json::{json, Value};

const FIRST: &str = "run-first";
const SECOND: &str = "run-second";
static PASSTHROUGH: MethodDef = method(c"fixture_original_lease_dispatch", passthrough);

/// Report calls that reach the original dispatcher.
unsafe extern "C" fn passthrough(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |_, payload, _| Ok(Some(payload)))
}

/// The native CLI sends the launch binding as a JSON member of the original write.
#[test]
fn spawner_login_native_client_serializes_the_run_id() {
    let Some(py) = interpreter_with(
        module_path!(),
        "spawner_login_native_client_serializes_the_run_id",
        |child| {
            child
                .env("PG_CLAIM_RUN_ID", FIRST)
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
    assert_eq!(
        py.deployment_client(&["claim-batch".into(), "--json".into(), KEY.into()]),
        Ok(0)
    );
    let keywords: Value = call
        .attr("call_args")
        .unwrap()
        .attr("kwargs")
        .unwrap()
        .decode_json()
        .unwrap();
    assert_eq!(keywords["body"], json!({"keys":[KEY],"run_id":FIRST}));
}

/// Compare every registered read and write with the original spawner dispatch.
#[test]
fn spawner_login_dispatch_changes_only_the_five_lease_verbs() {
    let Some(py) = interpreter_for(
        module_path!(),
        "spawner_login_dispatch_changes_only_the_five_lease_verbs",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    start_daemon_without_serving(&py);
    let class = py
        .module("plangraph.keeper.api")
        .unwrap()
        .attr("KeeperHandler")
        .unwrap();
    let sentinel = py.text("legacy dispatcher").unwrap();
    for method in ["_read", "_write"] {
        class
            .set(
                method,
                &py.scoped_callable(&PASSTHROUGH, &sentinel).unwrap(),
            )
            .unwrap();
    }
    let handler = keeper_handler(&py, &fixture);
    let principal = py
        .module("plangraph.keeper.auth")
        .unwrap()
        .method(
            "Principal",
            &[
                &py.text("launch-spawner").unwrap(),
                &py.text("spawner").unwrap(),
            ],
        )
        .unwrap();
    let send = |method, name: &str| {
        handler
            .attr(method)
            .unwrap()
            .call_preserving_error(
                &[&py.text(name).unwrap(), &py.dict().unwrap(), &principal],
                || Ok(()),
            )
            .unwrap()
            .map(|reply| py.decode(&reply).unwrap())
            .ok_or_else(|| py.exception_summary().unwrap())
    };
    let routes = py.module("plangraph.keeper.api_routes").unwrap();
    let sorted = py.module("builtins").unwrap().attr("sorted").unwrap();
    let table = [("READ_VERBS", "_read"), ("WRITE_VERBS", "_write")].map(|(list, method)| {
        let names: Vec<String> = sorted
            .call(&[&routes.attr(list).unwrap()], &[])
            .unwrap()
            .decode_json()
            .unwrap();
        names
            .into_iter()
            .map(|name| {
                let before = send(method, &name).unwrap();
                (method, name, before)
            })
            .collect::<Vec<_>>()
    });
    crate::keeper_policy::refresh_preview::python::spawner_claims::install_route(&py).unwrap();
    for (method, verb, before) in table.into_iter().flatten() {
        let after = send(method, &verb);
        if method == "_write"
            && matches!(
                verb.as_str(),
                "claim" | "claim_batch" | "heartbeat" | "heartbeat_batch" | "release"
            )
        {
            assert!(
                after.unwrap_err().contains("require a valid run_id"),
                "{verb}"
            );
        } else {
            assert_eq!(after.unwrap(), before, "{verb}");
        }
    }
}

/// Exercise the daemon's authenticated dispatch and the real Store transactions.
#[test]
fn spawner_login_claims_and_fences_its_run() {
    let Some(py) = interpreter_for(module_path!(), "spawner_login_claims_and_fences_its_run")
    else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    exercise(&fixture);
}

/// Run the same production dispatch against the disposable PostgreSQL Keeper fixture.
#[test]
fn postgres_spawner_login_claims_and_fences_its_run() {
    with_postgres("postgres_spawner_login_claims_and_fences_its_run", exercise);
}

/// Apply the spec and predecessor checks using the production PostgreSQL schema.
#[test]
fn postgres_spawner_login_claim_keeps_spec_and_predecessor_gates() {
    with_postgres(
        "postgres_spawner_login_claim_keeps_spec_and_predecessor_gates",
        exercise_guards,
    );
}

/// Set up a fresh schema and run the requested Store scenario inside its interpreter.
fn with_postgres(name: &str, scenario: impl FnOnce(&Fixture<'_>)) {
    const ENABLED: &str = "PG_SPAWNER_LEASE_POSTGRES_FIXTURE";
    let Some(py) = interpreter_with(module_path!(), name, |child| {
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
    start_daemon_without_serving(py);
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
        handler
            .attr("_write")
            .unwrap()
            .call_preserving_error(
                &[
                    &py.text(verb).unwrap(),
                    &py.json(&body).unwrap(),
                    &principal,
                ],
                || Ok(()),
            )
            .unwrap()
            .map(|reply| reply.decode_json::<Value>().unwrap())
            .ok_or_else(|| py.exception_summary().unwrap())
    };
    assert!(send(&outside, "claim", json!({"key":KEY,"run_id":FIRST}))
        .unwrap_err()
        .contains("forbidden"));
    for (verb, body) in [
        ("claim", json!({"key":KEY})),
        ("claim_batch", json!({"keys":[KEY]})),
        ("heartbeat", json!({"key":KEY,"epoch":1})),
        ("heartbeat_batch", json!({"claims":[{"key":KEY,"epoch":1}]})),
        ("release", json!({"key":KEY,"epoch":1})),
    ] {
        assert!(send(&token, verb, body).unwrap_err().contains("forbidden"));
    }
    let old = fixture.call("claim", "lead", &[json!(KEY)]).unwrap();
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
    for (verb, mut body) in [
        ("delegate", json!({"worker":"some-worker"})),
        (
            "add_evidence",
            json!({"kind":"decision","ref":{"id":"D-1"}}),
        ),
        ("submit", json!({})),
        ("edit_definition", json!({"fields":{"depends_on":[]}})),
        ("close_on_decision", json!({"decision_ref":"D-1"})),
    ] {
        body["key"] = json!(KEY);
        body["epoch"] = json!(epoch);
        body["run_id"] = json!(FIRST);
        assert!(
            send(&token, verb, body).unwrap_err().contains("forbidden"),
            "{verb}"
        );
    }
    for (run, requested_epoch, code) in [
        (SECOND, epoch, "forbidden"),
        (FIRST, epoch + 1, "epoch_stale"),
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
    assert!(send(&token, "claim", json!({"key":KEY,"run_id":FIRST}))
        .unwrap_err()
        .contains("conflict"));
    let batch = send(&token, "claim_batch", json!({"keys":[KEY],"run_id":SECOND})).unwrap();
    assert_eq!(batch["results"][0]["epoch"], epoch + 1);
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
    assert_eq!(claimed.len(), 3);
    assert!(claimed[0]["payload"].get("run_id").is_none());
    assert_eq!(claimed[1]["payload"]["run_id"], FIRST);
    assert_eq!(claimed[1]["role"], "spawner");
    assert_eq!(claimed[1]["payload"]["epoch"], epoch);
    assert_eq!(claimed[2]["payload"]["run_id"], SECOND);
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
        epoch + 1,
    );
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
    let lease = fixture
        .store
        .method("_iso", &[&py.json(&(START + 173_000)).unwrap()])
        .unwrap();
    let legacy = py
        .json(&json!({
            "epoch":epoch+2,"claimed_by":"launch-spawner","lease_until":py.decode(&lease).unwrap(),
        }))
        .unwrap();
    fixture
        .store
        .method(
            "_append",
            &[
                &fixture.principal("router"),
                &py.text(KEY).unwrap(),
                &py.text("claimed").unwrap(),
                &legacy,
                &fixture.store.method("now", &[]).unwrap(),
            ],
        )
        .unwrap();
    fixture.sql(&format!(
        "UPDATE items SET state='claimed',epoch={},claimed_by='launch-spawner',lease_until='{}' WHERE key='demo:LAMPS'",
        epoch + 2,
        py.decode(&lease).unwrap(),
    ));
    assert!(renew(epoch + 2).unwrap_err().contains("forbidden"));
}

/// The ordinary preflight refuses the same missing packet and predecessor for spawner and worker.
#[test]
fn spawner_login_claim_keeps_spec_and_predecessor_gates() {
    let Some(py) = interpreter_for(
        module_path!(),
        "spawner_login_claim_keeps_spec_and_predecessor_gates",
    ) else {
        return;
    };
    exercise_guards(&Fixture::unbound(&py));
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
    start_daemon_with_rules_without_serving(py, &json!({"repos":{"demo":{"spec_gate":"refuse"}}}));
    let handler = keeper_handler(py, fixture);
    let auth = py.module("plangraph.keeper.auth").unwrap();
    let send = |role, key| {
        let token = auth
            .method(
                "add_principal",
                &[
                    &fixture.conn,
                    &py.text(&format!("{role}-{key}")).unwrap(),
                    &py.text(role).unwrap(),
                    &py.json(&json!(["demo"])).unwrap(),
                ],
            )
            .unwrap();
        let principal = auth
            .method("authenticate", &[&fixture.conn, &token])
            .unwrap();
        assert!(handler
            .attr("_write")
            .unwrap()
            .call_preserving_error(
                &[
                    &py.text("claim").unwrap(),
                    &py.json(&json!({"key":key,"run_id":FIRST})).unwrap(),
                    &principal,
                ],
                || Ok(())
            )
            .unwrap()
            .is_none());
        py.exception_summary().unwrap()
    };
    for role in ["spawner", "worker"] {
        assert!(send(role, KEY).contains("needs_spec"), "{role}");
        assert!(
            send(role, "demo:GOAL").contains("unfinished dependencies"),
            "{role}"
        );
    }
}
