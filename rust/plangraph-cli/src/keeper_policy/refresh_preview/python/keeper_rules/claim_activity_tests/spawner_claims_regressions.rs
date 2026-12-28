use super::{
    dispatch, ready_routes, spawner, spawner_named, with_postgres, Fixture, Object, FIRST, KEY,
};
use crate::keeper_outbox::part_credit::{digest, VERB};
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
        ("record_run", journal_body(), "run-bound"),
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

/// Exercise single-lease request validation on the embedded Keeper store.
#[test]
fn spawner_login_rejects_noninteger_lease_epochs() {
    let Some(py) = super::interpreter_for(
        module_path!(),
        "spawner_login_rejects_noninteger_lease_epochs",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    super::start_spawner_claims(&py);
    let login = spawner(&fixture);
    let epoch = claim(&fixture, &login);
    assert_eq!(epoch, 1);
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
            let before = snapshot(fixture);
            let send = |verb, body| write(fixture, &login, verb, body);
            let journal = send("record_run", journal_body()).unwrap_err();
            assert!(journal.contains("run-bound"), "{journal}");
            assert_eq!(snapshot(fixture), before, "record_run");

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
            let mut body = journal_body();
            body["key"] = json!("demo:ORPHAN");
            assert_eq!(send("record_run", body).unwrap()["key"], "demo:ORPHAN");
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

/// A separately authorized dispatcher can deliver protected review for a run-bound claim.
#[test]
fn postgres_spawner_login_configured_dispatcher_can_reconcile_run_bound_item() {
    with_postgres(
        module_path!(),
        "postgres_spawner_login_configured_dispatcher_can_reconcile_run_bound_item",
        |fixture| check_configured_dispatcher(fixture, true),
    );
}

/// Disabling new claims preserves delivery of protected review for existing claims.
#[test]
fn spawner_login_disabled_dispatcher_can_reconcile_run_bound_item() {
    with_postgres(
        module_path!(),
        "spawner_login_disabled_dispatcher_can_reconcile_run_bound_item",
        |fixture| check_configured_dispatcher(fixture, false),
    );
}

/// Even a configured dispatcher cannot deliver review on its own run-bound claim.
#[test]
fn postgres_spawner_login_cannot_reconcile_its_own_run_bound_item() {
    with_postgres(
        module_path!(),
        "postgres_spawner_login_cannot_reconcile_its_own_run_bound_item",
        |fixture| {
            let py = fixture.py;
            super::start_spawner_claims(py);
            super::ready_routes_with_dispatcher(py, fixture, "fixture-spawner");
            let claimant = spawner(fixture);
            let epoch = claim(fixture, &claimant);
            let request = protected_review(fixture, epoch);
            let before = snapshot(fixture);
            let error = write(fixture, &claimant, VERB, request).unwrap_err();
            assert!(
                error.contains("forbidden")
                    && error.contains(pg_worker_core::review_split::RUN_BOUND_REVIEW_HOLDER)
                    && error.contains("separate dispatcher login"),
                "{error}"
            );
            assert_eq!(snapshot(fixture), before);
            assert_eq!(review_receipts(fixture), "0");
            let context_error = write(
                fixture,
                &claimant,
                "part_review_context",
                json!({"key":KEY}),
            )
            .unwrap_err();
            assert_eq!(context_error, error);
            assert_eq!(snapshot(fixture), before);
        },
    );
}

/// Check dispatch authorization, transition, and durable replay for an independent dispatcher.
fn check_configured_dispatcher(fixture: &Fixture<'_>, enabled: bool) {
    let py = fixture.py;
    super::start_daemon_with_rules_without_serving(py, &json!({"spawner_claims_enabled":enabled}));
    ready_routes(py, fixture);
    let claimant = spawner(fixture);
    let dispatcher = spawner_named(fixture, "fixture-dispatcher");
    if enabled {
        claim(fixture, &claimant);
    } else {
        restore_claim(fixture, &claimant, Some(FIRST));
    }
    let epoch = fixture.show(KEY)["epoch"].as_u64().unwrap();
    let request = protected_review(fixture, epoch);
    assert_eq!(
        write(
            fixture,
            &dispatcher,
            "part_review_context",
            json!({"key":KEY})
        )
        .unwrap(),
        json!({ "key":KEY,"epoch":epoch,"round":1,"head":request["head"] })
    );
    let before = snapshot(fixture);
    let error = write(fixture, &claimant, VERB, request.clone()).unwrap_err();
    assert!(error.contains("forbidden"), "{error}");
    assert_eq!(snapshot(fixture), before);
    assert_eq!(review_receipts(fixture), "0");

    let receipt = write(fixture, &dispatcher, VERB, request.clone()).unwrap();
    assert_eq!(receipt["families"][0]["disposition"], "changes_requested");
    let item = fixture.show(KEY);
    assert_eq!(item["state"], "claimed");
    assert_eq!(item["claimed_by"], "fixture-spawner");
    assert_eq!(item["epoch"], epoch);
    assert_eq!(write(fixture, &dispatcher, VERB, request).unwrap(), receipt);
    assert_eq!(review_receipts(fixture), "1");
}

/// Stage protected proof backed by a commit whose writer the Keeper can resolve.
fn protected_review(fixture: &Fixture<'_>, epoch: u64) -> Value {
    let py = fixture.py;
    let repo = fixture.root.path();
    super::super::git(repo, &["init", "-qb", "main"], super::START);
    super::super::git(
        repo,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Fixture review\n\nPlan-Item: demo:LAMPS\nWriter: gpt-5",
        ],
        super::START,
    );
    let git = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .method("GitAdapter", &[&py.json(&json!({"demo":repo})).unwrap()])
        .unwrap();
    fixture.store.attr("ctx").unwrap().set("git", &git).unwrap();
    let head = git
        .method(
            "ref_commit",
            &[&py.json(&repo).unwrap(), &py.text("main").unwrap()],
        )
        .unwrap();
    let head = py.decode(&head).unwrap();
    fixture.sql("UPDATE items SET state='in_review',round=1 WHERE key='demo:LAMPS'");
    fixture.sql(&format!(
        r#"INSERT INTO evidence (key,epoch,kind,ref,verified,at)
        VALUES ('{KEY}',{epoch},'commit+ci','{{"commit":"{head}"}}',1,'2027-01-01T00:00:00Z')"#
    ));
    let request = dissent(epoch, &head);
    let proof = fixture.root.path().join("proof");
    let proof = proof.join(format!("{}-{}.json", "f".repeat(64), "a".repeat(64)));
    pg_worker_core::run::record_io::atomic_write_private(
        &proof,
        json!([request]).to_string().as_bytes(),
    )
    .unwrap();
    request
}

/// Count the persisted reconciliation deliveries.
fn review_receipts(fixture: &Fixture<'_>) -> String {
    fixture.text_of(
        "SELECT CAST(COUNT(*) AS TEXT) FROM op_receipts WHERE verb='part_review_reconcile'",
    )
}

/// Journal fixture accepted by the legacy completion endpoint.
fn journal_body() -> Value {
    json!({"key":KEY,"run":{"run_id":"run-finished","phase":"finished","rc":0}})
}

/// The bound-item refusal uses the completion protocol's final status and retains its reason.
#[test]
fn postgres_spawner_login_completion_is_audited_as_a_final_conflict() {
    with_postgres(
        module_path!(),
        "postgres_spawner_login_completion_is_audited_as_a_final_conflict",
        |fixture| {
            let py = fixture.py;
            super::start_spawner_claims(py);
            let login = spawner(fixture);
            let epoch = claim(fixture, &login);
            let before = snapshot(fixture);
            let error = write(fixture, &login, "record_run", journal_body()).unwrap_err();
            let (code, _) = error.split_once(':').unwrap();
            let status: u16 = py
                .module("plangraph.keeper.api_routes")
                .unwrap()
                .attr("STATUS")
                .unwrap()
                .method("__getitem__", &[&py.text(code).unwrap()])
                .unwrap()
                .decode_json()
                .unwrap();
            assert_eq!(
                completion_delivery(fixture, status),
                (1, Some("refused: HTTP 409\n".into()))
            );
            assert_eq!(completion_delivery(fixture, 403), (2, None));
            assert_eq!(status, 409, "{error}");
            assert_eq!(snapshot(fixture), before);
            assert_eq!(
                fixture.text_of(
                    "SELECT COUNT(*)::text FROM audit_log
            WHERE action='record_run' AND ok=0 AND code='conflict' AND msg LIKE '%run-bound%'"
                ),
                "1"
            );
            let dispatcher = spawner_named(fixture, "fixture-dispatcher");
            let receipt = write(fixture, &dispatcher, "record_run", journal_body()).unwrap();
            assert_eq!(receipt["run_id"], "run-finished");
            assert_eq!(receipt["phase"], "finished");
            assert_eq!(
                fixture.text_of("SELECT run_ids FROM items WHERE key='demo:LAMPS'"),
                r#"["run-finished"]"#
            );
            let item = fixture.show(KEY);
            assert_eq!(item["claimed_by"], "fixture-spawner");
            assert_eq!(item["epoch"], epoch);
            assert_eq!(item["state"], "claimed");
        },
    );
}

/// Replay the real completion handler twice with Keeper's HTTP status at the transport boundary.
fn completion_delivery(fixture: &Fixture<'_>, status: u16) -> (u64, Option<String>) {
    use pg_worker_core::run::record_io::atomic_write_private;
    let py = fixture.py;
    let state = tempfile::tempdir().unwrap();
    let directory = state.path().join("runs/run-finished");
    std::fs::create_dir_all(&directory).unwrap();
    for name in [
        "parent.delivered",
        "session.delivered",
        "parent.hook.delivered",
        "keeper.hook.delivered",
    ] {
        atomic_write_private(&directory.join(name), b"delivered\n").unwrap();
    }
    let token = state.path().join("token");
    atomic_write_private(&token, b"fixture-token").unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let url = py.text("http://127.0.0.1").unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let error = py
        .module("urllib.error")
        .unwrap()
        .attr("HTTPError")
        .unwrap()
        .call(
            &[
                &url,
                &py.json(&status).unwrap(),
                &py.text("fixture refusal").unwrap(),
                &none,
                &none,
            ],
            &[],
        )
        .unwrap();
    let opener = mock.call(&[], &[]).unwrap();
    let open = mock.call(&[], &[("side_effect", &error)]).unwrap();
    opener.set("open", &open).unwrap();
    let network = py.module("urllib.request").unwrap();
    let original = network.attr("build_opener").unwrap();
    let factory = mock.call(&[], &[("return_value", &opener)]).unwrap();
    network.set("build_opener", &factory).unwrap();
    let sink = py
        .module("plangraph.spawner.notify")
        .unwrap()
        .attr("KeeperSink")
        .unwrap()
        .call(&[&url, &py.text(token.to_str().unwrap()).unwrap()], &[])
        .unwrap();
    let service = py
        .module("plangraph.spawner.runner")
        .unwrap()
        .attr("spawn_service")
        .unwrap()
        .call(
            &[],
            &[
                ("keeper_sink", &sink),
                ("state", &py.text(state.path().to_str().unwrap()).unwrap()),
            ],
        )
        .unwrap();
    let record = py.json(&json!({"run_id":"run-finished","status":"completed","ended":1,
        "role":"implement","completion":{"run_id":"run-finished","event":"DONE","item":KEY,"rc":0}})).unwrap();
    let save = service.attr("_save").unwrap();
    for _ in 0..2 {
        save.call(&[&record], &[("retry", &py.json(&true).unwrap())])
            .unwrap();
    }
    network.set("build_opener", &original).unwrap();
    (
        open.attr("call_count").unwrap().decode_json().unwrap(),
        std::fs::read_to_string(directory.join("keeper.delivered")).ok(),
    )
}
