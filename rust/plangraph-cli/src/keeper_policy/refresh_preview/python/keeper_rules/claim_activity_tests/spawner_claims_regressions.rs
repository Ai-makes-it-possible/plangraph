use super::{dispatch, spawner, spawner_named, with_postgres, Fixture, Object, FIRST, KEY, SECOND};
use crate::keeper_outbox::part_credit::digest;
use pg_worker_core::review_split::part_delivery_id;
use serde_json::{json, Value};

/// A new Keeper configuration leaves spawner claims disabled.
#[test]
fn postgres_spawner_claims_are_off_by_default() {
    with_postgres(
        module_path!(),
        "postgres_spawner_claims_are_off_by_default",
        |fixture| {
            check_disabled(fixture, json!({}));
        },
    );
}

/// An explicit false setting also leaves the legacy lease authorization in place.
#[test]
fn postgres_spawner_claims_can_be_explicitly_disabled() {
    with_postgres(
        module_path!(),
        "postgres_spawner_claims_can_be_explicitly_disabled",
        |fixture| {
            check_disabled(fixture, json!({"spawner_claims_enabled":false}));
        },
    );
}

/// Check that the new right stays closed while legacy claims are accepted.
fn check_disabled(fixture: &Fixture<'_>, config: Value) {
    super::start_daemon_with_rules_without_serving(fixture.py, &config);
    let login = spawner(fixture);
    for (verb, body) in [
        ("claim", json!({"key":KEY,"run_id":FIRST})),
        ("claim_batch", json!({"keys":[KEY],"run_id":FIRST})),
    ] {
        let error = write(fixture, &login, verb, body).unwrap_err();
        assert!(
            error.contains("role 'spawner' may not do this"),
            "{verb}: {error}"
        );
    }
    assert_eq!(fixture.show(KEY)["state"], "open");
    assert!(fixture.call("claim", "lead", &[json!(KEY)]).unwrap()["epoch"].is_u64());
}

/// Exercise the fence with the database state an enabled daemon would leave behind.
#[test]
fn postgres_spawner_login_disabled_keeps_stored_claim_fenced() {
    with_postgres(
        module_path!(),
        "postgres_spawner_login_disabled_keeps_stored_claim_fenced",
        disabled_fences,
    );
}

/// Restore a spawner-held lease with or without a run recorded in its acquisition.
fn restore_claim(fixture: &Fixture<'_>, login: &Object<'_>, run: Option<&str>) {
    let py = fixture.py;
    let mut payload = json!({
        "epoch":1,"claimed_by":"fixture-spawner","lease_until":"2030-01-01T00:00:00Z",
    });
    if let Some(run) = run {
        payload["run_id"] = json!(run);
    }
    fixture
        .store
        .method(
            "_append",
            &[
                login,
                &py.text(KEY).unwrap(),
                &py.text("claimed").unwrap(),
                &py.json(&payload).unwrap(),
                &fixture.store.method("now", &[]).unwrap(),
            ],
        )
        .unwrap();
    fixture.sql(
        "UPDATE items SET state='claimed', epoch=1, claimed_by='fixture-spawner',
         lease_until='2030-01-01T00:00:00Z' WHERE key='demo:LAMPS'",
    );
}

fn scoped_worker(fixture: &Fixture<'_>) {
    fixture.sql(
        r#"INSERT INTO principals(name,role,projects,active)
           VALUES('fixture-worker','worker','["demo"]',1)"#,
    );
}

fn disabled_fences(fixture: &Fixture<'_>) {
    let py = fixture.py;
    super::start_daemon_with_rules_without_serving(py, &json!({}));
    super::clock(py, fixture);
    let login = spawner(fixture);
    scoped_worker(fixture);
    restore_claim(fixture, &login, Some(FIRST));
    let before = snapshot(fixture);
    let send = |verb, body| write(fixture, &login, verb, body);
    for (verb, body, reason) in [
        (
            "delegate",
            json!({"key":KEY,"worker":"fixture-worker"}),
            "spawner leases authorize",
        ),
        (
            "add_evidence",
            json!({"key":KEY,"epoch":1,"kind":"decision","ref":{"id":"D-1"}}),
            "spawner leases authorize",
        ),
        (
            "heartbeat",
            json!({"key":KEY,"epoch":1}),
            "require a valid run_id",
        ),
        (
            "release",
            json!({"key":KEY,"epoch":1}),
            "require a valid run_id",
        ),
        (
            "heartbeat",
            json!({"key":KEY,"epoch":1,"run_id":super::SECOND}),
            "run_id does not own",
        ),
        (
            "release",
            json!({"key":KEY,"epoch":1,"run_id":super::SECOND}),
            "run_id does not own",
        ),
    ] {
        let error = send(verb, body).unwrap_err();
        assert!(error.contains(reason), "{verb}: {error}");
        assert_eq!(snapshot(fixture), before, "{verb}");
    }
    assert_eq!(
        send("record_run", journal_body(FIRST)).unwrap()["phase"],
        "finished"
    );
    let renewed = send("heartbeat", json!({"key":KEY,"epoch":1,"run_id":FIRST})).unwrap();
    assert_eq!(renewed["epoch"], 1);
    assert_eq!(renewed["run_id"], FIRST);
    let batch = send(
        "heartbeat_batch",
        json!({"claims":[{"key":KEY,"epoch":1}],"run_id":FIRST}),
    )
    .unwrap();
    assert_eq!(batch["results"][0]["epoch"], 1);
    assert_eq!(batch["results"][0]["run_id"], FIRST);
    assert_eq!(
        send("release", json!({"key":KEY,"epoch":1,"run_id":FIRST})).unwrap()["key"],
        KEY
    );
    assert_eq!(fixture.show(KEY)["state"], "open");
    assert!(send("claim", json!({"key":KEY,"run_id":FIRST}))
        .unwrap_err()
        .contains("role 'spawner' may not"));
}

/// Preserve ordinary merge locks and landing authorization on PostgreSQL.
#[test]
fn spawner_merge_locks_and_landing_stages_use_main_authorization() {
    with_postgres(
        module_path!(),
        "spawner_merge_locks_and_landing_stages_use_main_authorization",
        exercise_merge_locks_and_landing_stages,
    );
}

/// Exercise lock fencing and landing stages before and after a run-bound claim.
fn exercise_merge_locks_and_landing_stages(fixture: &Fixture<'_>) {
    let py = fixture.py;
    super::start_spawner_claims(py);
    let login = spawner(fixture);
    let lock = |extra, body: Value| {
        super::dispatch_extra(
            fixture,
            &login,
            "_request_write",
            &[&py.text("locks").unwrap(), &py.json(&body).unwrap()],
            extra,
        )
    };
    for attempt in 1..=2 {
        let acquired = lock(
            "example%2Frepo/acquire",
            json!({"owner":"fixture","ttl_s":60}),
        )
        .unwrap();
        assert_eq!(acquired[0]["token"], attempt);
        assert!(lock(
            "example%2Frepo/release",
            json!({"owner":acquired[0]["owner"],"token":0})
        )
        .unwrap_err()
        .contains("conflict"));
        assert!(lock("example%2Frepo/release", acquired[0].clone()).unwrap()[0].is_null());

        let mut stage = json!({"action":"stage","key":KEY,"repo":"example/repo","batch_key":KEY,
            "stage":"review","attempt":attempt,"head":"a".repeat(40),"started_at_ms":1,"ended_at_ms":2});
        assert_eq!(
            write(fixture, &login, "land", stage.clone()).unwrap()["attempt"],
            attempt
        );
        stage["action"] = json!("timeline");
        assert!(write(fixture, &login, "land", stage)
            .unwrap_err()
            .contains("forbidden"));
        if attempt == 1 {
            claim(fixture, &login);
        }
    }
}

/// Refuse each malformed run binding through the Store's audited request path.
#[test]
fn postgres_spawner_login_audits_invalid_run_ids() {
    with_postgres(
        module_path!(),
        "postgres_spawner_login_audits_invalid_run_ids",
        |fixture| {
            super::start_spawner_claims(fixture.py);
            let login = spawner(fixture);
            let epoch = claim(fixture, &login);
            for (verb, body) in [
                ("claim", json!({"key":KEY})),
                ("claim_batch", json!({"keys":[KEY]})),
                ("heartbeat", json!({"key":KEY,"epoch":epoch})),
                (
                    "heartbeat_batch",
                    json!({"claims":[{"key":KEY,"epoch":epoch}]}),
                ),
                ("release", json!({"key":KEY,"epoch":epoch})),
            ] {
                let mut mistyped = body.clone();
                mistyped["run_id"] = json!(17);
                let mut invalid = body.clone();
                invalid["run_id"] = json!("bad/run");
                for request in [body, mistyped, invalid] {
                    let error = write(fixture, &login, verb, request).unwrap_err();
                    let reason = if verb == "heartbeat_batch" {
                        "role 'spawner' may not do this"
                    } else {
                        "require a valid run_id"
                    };
                    assert!(error.contains(reason), "{verb}: {error}");
                }
                assert_eq!(
                    fixture.text_of(&format!(
                        "SELECT COUNT(*)::text FROM audit_log
                         WHERE actor='fixture-spawner' AND action='{verb}'
                           AND code='forbidden'"
                    )),
                    "3",
                    "{verb}"
                );
            }
        },
    );
}

/// Refuse renewal and release of other logins' claims on PostgreSQL.
#[test]
fn postgres_spawner_login_cannot_manage_a_workers_claim() {
    with_postgres(
        module_path!(),
        "postgres_spawner_login_cannot_manage_a_workers_claim",
        foreign_claims,
    );
}

/// A live spawner run has no lease rights over an item held by another login.
fn foreign_claims(fixture: &Fixture<'_>) {
    let py = fixture.py;
    super::start_spawner_claims(py);
    let clock = super::clock(py, fixture);
    let spawner = spawner(fixture);
    fixture
        .call(
            "create_items",
            "router",
            &[json!([{
                "project":"demo","id":"SPAWNER-RUN","title":"Spawner run",
                "done_criteria":"The spawner owns this claim.",
                "description":"Why: test claim ownership.\nHow: claim separately."
            }, {
                "project":"demo","id":"SPAWNER-RUN-GOAL","kind":"goal",
                "title":"Verify spawner claim ownership","depends_on":["SPAWNER-RUN"]
            }])],
        )
        .unwrap();
    let own = write(
        fixture,
        &spawner,
        "claim",
        json!({"key":"demo:SPAWNER-RUN","run_id":FIRST}),
    )
    .unwrap();
    assert_eq!(own["run_id"], FIRST);
    let second_spawner = spawner_named(fixture, "fixture-second-spawner");
    let before = snapshot(fixture);
    for verb in ["heartbeat", "release"] {
        let error = write(
            fixture,
            &second_spawner,
            verb,
            json!({"key":"demo:SPAWNER-RUN","epoch":own["epoch"],"run_id":FIRST}),
        )
        .unwrap_err();
        assert!(error.starts_with("forbidden:"), "{verb}: {error}");
    }
    let reply = write(
        fixture,
        &second_spawner,
        "heartbeat_batch",
        json!({"claims":[{"key":"demo:SPAWNER-RUN","epoch":own["epoch"]}],"run_id":FIRST}),
    )
    .unwrap();
    assert_eq!(reply["results"][0]["error"], "forbidden");
    assert_eq!(snapshot(fixture), before);

    for ((name, role), elapsed) in [
        ("fixture-worker", "worker"),
        ("fixture-lead", "l1"),
        ("fixture-attended", "l1"),
        ("fixture-second-worker", "worker"),
    ]
    .into_iter()
    .zip(1..)
    {
        let owner = super::authenticated_login(fixture, name, role, Some("codex"));
        let grant = write(fixture, &owner, "claim", json!({"key":KEY})).unwrap();
        let epoch = &grant["epoch"];
        assert!(epoch.as_u64().unwrap() > 0, "{name}");
        assert_eq!(fixture.show(KEY)["claimed_by"], name);
        clock
            .set("return_value", &py.json(&(super::START + elapsed)).unwrap())
            .unwrap();
        super::assert_foreign_claim_refused(
            fixture,
            |verb, body| write(fixture, &spawner, verb, body),
            epoch,
        );
        write(fixture, &owner, "release", json!({"key":KEY,"epoch":epoch})).unwrap();
    }
}

/// Send an authenticated write through Keeper's ordinary request dispatcher.
fn write(
    fixture: &Fixture<'_>,
    login: &Object<'_>,
    verb: &str,
    body: Value,
) -> Result<Value, String> {
    let py = fixture.py;
    dispatch(
        fixture,
        login,
        "_request_write",
        &[&py.text(verb).unwrap(), &py.json(&body).unwrap()],
    )
    .map(|mut reply| reply[0].take())
}

/// Claim through the same production dispatch that receives the run ID.
fn claim(fixture: &Fixture<'_>, login: &Object<'_>) -> u64 {
    write(fixture, login, "claim", json!({"key":KEY,"run_id":FIRST})).unwrap()["epoch"]
        .as_u64()
        .unwrap()
}

/// The live item read exposes the acquiring run for the current epoch only.
#[test]
fn spawner_login_show_identifies_the_current_claim_run() {
    let Some(py) = super::interpreter_for(
        module_path!(),
        "spawner_login_show_identifies_the_current_claim_run",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    super::start_spawner_claims(&py);
    let login = spawner(&fixture);
    let show = || {
        dispatch(
            &fixture,
            &login,
            "_read",
            &[
                &py.text("show").unwrap(),
                &py.text("").unwrap(),
                &py.json(&json!({"key":[KEY],"fmt":["json"]})).unwrap(),
            ],
        )
        .unwrap()
    };
    assert!(show()[0].get("claim_run_id").is_none());
    let epoch = claim(&fixture, &login);
    assert_eq!(show()[0]["claim_run_id"], FIRST);
    fixture.sql("UPDATE items SET state='in_review', lease_until=NULL WHERE key='demo:LAMPS'");
    let reply = show();
    assert_eq!(reply[0]["state"], "in_review");
    assert_eq!(reply[0]["epoch"], epoch);
    assert_eq!(reply[0]["claim_run_id"], FIRST);
    fixture.sql("UPDATE items SET epoch=epoch+1 WHERE key='demo:LAMPS'");
    assert_eq!(show()[0].get("claim_run_id"), Some(&Value::Null));
}

/// Legacy spawner leases renew without returning a run that Keeper never bound.
#[test]
fn spawner_legacy_heartbeat_omits_unbound_run_id() {
    let Some(py) = super::interpreter_for(
        module_path!(),
        "spawner_legacy_heartbeat_omits_unbound_run_id",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    super::start_spawner_claims(&py);
    super::clock(&py, &fixture);
    let login = spawner(&fixture);
    restore_claim(&fixture, &login, None);

    for body in [
        json!({"key":KEY,"epoch":1}),
        json!({"key":KEY,"epoch":1,"run_id":FIRST}),
    ] {
        let renewed = write(&fixture, &login, "heartbeat", body).unwrap();
        assert_eq!(renewed["epoch"], 1);
        assert!(renewed.get("run_id").is_none(), "{renewed}");
    }
    let batch = write(
        &fixture,
        &login,
        "heartbeat_batch",
        json!({"claims":[{"key":KEY,"epoch":1}],"run_id":FIRST}),
    )
    .unwrap();
    assert_eq!(batch["results"][0]["error"], "forbidden");
    assert!(batch["results"][0].get("run_id").is_none());
    let released = write(
        &fixture,
        &login,
        "release",
        json!({"key":KEY,"epoch":1,"run_id":FIRST}),
    )
    .unwrap();
    assert_eq!(released, json!({"key":KEY}));
}

/// Preserve legacy epoch coercion while requiring exact integers for bound leases.
#[test]
fn spawner_login_requires_integer_epochs_only_for_bound_leases() {
    let Some(py) = super::interpreter_for(
        module_path!(),
        "spawner_login_requires_integer_epochs_only_for_bound_leases",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    super::start_spawner_claims(&py);
    let login = spawner(&fixture);
    restore_claim(&fixture, &login, None);
    for run_id in [Value::Null, json!(FIRST)] {
        let renewed = write(
            &fixture,
            &login,
            "heartbeat",
            json!({"key":KEY,"epoch":"1","run_id":run_id}),
        )
        .unwrap();
        assert!(renewed.get("run_id").is_none(), "{renewed}");
    }
    write(&fixture, &login, "release", json!({"key":KEY,"epoch":"1"})).unwrap();
    assert_eq!(fixture.show(KEY)["state"], "open");
    let epoch = claim(&fixture, &login);
    assert_invalid_lease_epochs(&fixture, epoch, |verb, body| {
        write(&fixture, &login, verb, body)
    });
}

/// Reject malformed single epochs before any item or event changes.
pub(super) fn assert_invalid_lease_epochs(
    fixture: &Fixture<'_>,
    epoch: u64,
    send: impl Fn(&str, Value) -> Result<Value, String>,
) {
    let before = snapshot(fixture);
    for verb in ["heartbeat", "release"] {
        for invalid in [
            Some(json!(epoch as f64 + 0.5)),
            Some(json!(true)),
            Some(json!(epoch.to_string())),
            None,
        ] {
            let mut body = json!({"key":KEY,"run_id":FIRST});
            if let Some(value) = invalid {
                body["epoch"] = value;
            }
            let result = send(verb, body.clone());
            assert!(
                matches!(&result, Err(reason) if reason.contains("validation") && reason.contains("epoch")),
                "{verb} {body}: {result:?}"
            );
            assert_eq!(snapshot(fixture), before, "{verb} {body}");
        }
    }
}

/// Snapshot the exact stored row and the complete event stream for rollback assertions.
pub(super) fn snapshot(fixture: &Fixture<'_>) -> (Value, Value) {
    let py = fixture.py;
    let builtins = py.module("builtins").unwrap();
    let dict = builtins.attr("dict").unwrap();
    let read = |statement| {
        let rows = fixture
            .conn
            .method("execute", &[&py.text(statement).unwrap()])
            .unwrap()
            .method("fetchall", &[])
            .unwrap();
        let mapped = builtins.method("map", &[&dict, &rows]).unwrap();
        builtins
            .method("list", &[&mapped])
            .unwrap()
            .decode_json()
            .unwrap()
    };
    (
        read("SELECT * FROM items ORDER BY key"),
        read("SELECT * FROM events ORDER BY seq"),
    )
}

/// The re-opened claim retains its acquisition binding while the previous lease epoch expires.
#[test]
fn postgres_spawner_login_reopen_keeps_run_bound_writes_fenced() {
    with_postgres(
        module_path!(),
        "postgres_spawner_login_reopen_keeps_run_bound_writes_fenced",
        |fixture| {
            super::start_spawner_claims(fixture.py);
            let login = spawner(fixture);
            scoped_worker(fixture);
            let original = claim(fixture, &login);
            fixture.sql("UPDATE items SET state='in_review',round=1 WHERE key='demo:LAMPS'");
            let reopened = fixture
                .call(
                    "reopen",
                    "router",
                    &[json!(KEY), json!("fixture reopen"), json!("D-1")],
                )
                .unwrap();
            let epoch = reopened["epoch"].as_u64().unwrap();
            assert_eq!(epoch, original + 1);
            assert_eq!(reopened["claimed_by"], "fixture-spawner");
            let send = |verb, body| write(fixture, &login, verb, body);
            assert!(send("record_run", journal_body(FIRST))
                .unwrap_err()
                .starts_with("conflict:"));
            let before = snapshot(fixture);

            for (verb, body) in [
                (
                    "park",
                    json!({"card":KEY,"epoch":epoch,"exit_class":"check_fail"}),
                ),
                ("complete", json!({"card":KEY,"merged_sha":"a".repeat(40)})),
                ("delegate", json!({"key":KEY,"worker":"fixture-worker"})),
                (
                    "add_evidence",
                    json!({"key":KEY,"epoch":epoch,"kind":"decision","ref":{"id":"D-1"}}),
                ),
                ("submit", json!({"key":KEY,"epoch":epoch})),
                (
                    "close_on_decision",
                    json!({"key":KEY,"epoch":epoch,"decision_ref":"D-1000"}),
                ),
                ("heartbeat", json!({"key":KEY,"epoch":epoch,"run_id":FIRST})),
                ("release", json!({"key":KEY,"epoch":epoch,"run_id":FIRST})),
            ] {
                let error = send(verb, body).unwrap_err();
                assert!(error.contains("forbidden"), "{verb}: {error}");
                assert_eq!(snapshot(fixture), before, "{verb}");
            }
            let batch = send(
                "heartbeat_batch",
                json!({"claims":[{"key":KEY,"epoch":epoch}],"run_id":FIRST}),
            )
            .unwrap();
            assert_eq!(batch["results"][0]["error"], "forbidden");
            assert_eq!(snapshot(fixture), before, "heartbeat_batch");
            assert!(send("claim", json!({"key":KEY,"run_id":super::SECOND}))
                .unwrap_err()
                .contains("conflict"));
            assert!(
                send("claim_batch", json!({"keys":[KEY],"run_id":super::SECOND})).unwrap()
                    ["results"][0]["error"]
                    .is_string()
            );
            assert_eq!(snapshot(fixture), before, "reacquisition");

            fixture
                .call(
                    "create_items",
                    "router",
                    &[json!([{"project":"demo","id":"ORPHAN","under":"GOAL",
            "title":"Orphaned claim","done_criteria":"The record is fenced.",
            "description":"Why: ownership.\nHow: require a binding."}])],
                )
                .unwrap();
            fixture.sql(
                "UPDATE items SET state='claimed',epoch=1,claimed_by='fixture-spawner'
            WHERE key='demo:ORPHAN'",
            );
            let mut body = journal_body(FIRST);
            body["key"] = json!("demo:ORPHAN");
            assert_eq!(send("record_run", body).unwrap()["run_id"], FIRST);
            assert_eq!(fixture.show("demo:ORPHAN")["run_ids"], json!([FIRST]));
        },
    );
}

/// Build a valid dissent with independently identified source runs for the two families.
pub(super) fn dissent(epoch: u64, head: &str) -> Value {
    let findings =
        br#"[{"severity":"HIGH","path":"fixture.rs","line":1,"description":"Fixture dissent"}]"#;
    let families: Vec<_> = [("anthropic", "run-reviewone"), ("muse", "run-reviewtwo")]
        .into_iter().enumerate().map(|(index, (family, run))| {
            let (verdict, evidence): (&str, &[u8]) = if index == 0 {
                ("REQUEST_CHANGES", findings)
            } else {
                ("PASS", b"[]")
            };
            json!({"family":family,"verdict":verdict,"findings":serde_json::from_slice::<Value>(evidence).unwrap(),
                "findings_digest":digest(evidence),"delivery_id":part_delivery_id(KEY,epoch,1,head,family),
                "source_run_ids":[run],"source_proofs":[{"run_id":run,"attempt_id":1,
                    "record_digest":"c".repeat(64),"delivery_digest":"d".repeat(64)}]})
        }).collect();
    json!({"version":1,"key":KEY,"epoch":epoch,"round":1,"head":head,"families":families,
        "manifest_digest":"e".repeat(64),"roster_digest":"f".repeat(64),"membership_digest":"a".repeat(64)})
}

/// Journal fixture accepted by the legacy completion endpoint.
fn journal_body(run: &str) -> Value {
    json!({"key":KEY,"run":{"run_id":run,"phase":"finished","rc":0}})
}

/// The holder of a legacy lease can journal with spawner claim issuance disabled.
#[test]
fn spawner_login_records_completion_of_a_legacy_claim() {
    legacy_completion("spawner_login_records_completion_of_a_legacy_claim", false);
}

/// A legacy lease in review still allows its holder to journal with issuance enabled.
#[test]
fn spawner_login_records_completion_of_a_legacy_claim_in_review() {
    legacy_completion(
        "spawner_login_records_completion_of_a_legacy_claim_in_review",
        true,
    );
}

/// Restore a claim from before run IDs were stored, then journal through the live route.
fn legacy_completion(test: &str, issuance: bool) {
    let Some(py) = super::interpreter_for(module_path!(), test) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    super::start_daemon_with_rules_without_serving(
        &py,
        &json!({"spawner_claims_enabled":issuance}),
    );
    let login = spawner(&fixture);
    restore_claim(&fixture, &login, None);
    if issuance {
        fixture.sql("UPDATE items SET state='in_review' WHERE key='demo:LAMPS'");
    }
    let send = |run| write(&fixture, &login, "record_run", journal_body(run));
    assert_eq!(send(FIRST).unwrap()["phase"], "finished");
    assert_eq!(fixture.show(KEY)["run_ids"], json!([FIRST]));

    restore_claim(&fixture, &login, Some("unreadable"));
    assert!(send(SECOND).unwrap_err().starts_with("conflict:"));
    assert_eq!(fixture.show(KEY)["run_ids"], json!([FIRST]));
}

/// The spawner holding a run-bound lease can record its completion through Keeper's route.
#[test]
fn spawner_login_records_completion_of_a_run_bound_claim() {
    let Some(py) = super::interpreter_for(
        module_path!(),
        "spawner_login_records_completion_of_a_run_bound_claim",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    super::start_spawner_claims(&py);
    let login = spawner(&fixture);
    let epoch = claim(&fixture, &login);
    let send = |principal, run| write(&fixture, principal, "record_run", journal_body(run));
    let before = snapshot(&fixture);
    assert!(send(&login, SECOND).unwrap_err().starts_with("conflict:"));
    assert_eq!(snapshot(&fixture), before);
    assert_eq!(
        fixture.text_of("SELECT CAST(COUNT(*) AS TEXT) FROM audit_log WHERE action='record_run' AND key='demo:LAMPS' AND actor='fixture-spawner' AND ok=0 AND code='conflict'"),
        "1"
    );
    let receipt = send(&login, FIRST).unwrap();
    assert_eq!(receipt["run_id"], FIRST);
    assert_eq!(receipt["phase"], "finished");
    assert_eq!(
        fixture.text_of("SELECT run_ids FROM items WHERE key='demo:LAMPS'"),
        format!(r#"["{FIRST}"]"#)
    );
    let item = fixture.show(KEY);
    assert_eq!(item["claimed_by"], "fixture-spawner");
    assert_eq!(item["epoch"], epoch);
    assert_eq!(item["state"], "claimed");
    let other = spawner_named(&fixture, "fixture-other-spawner");
    assert_eq!(send(&other, SECOND).unwrap()["run_id"], SECOND);
    assert!(send(&login, SECOND).unwrap_err().starts_with("conflict:"));
}
