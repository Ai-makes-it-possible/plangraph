use super::{
    dispatch, ready_routes, spawner, spawner_named, with_postgres, Fixture, Object, FIRST, KEY,
};
use crate::keeper_outbox::part_credit::{digest, VERB};
use pg_worker_core::review_split::part_delivery_id;
use serde_json::{json, Value};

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

/// Snapshot the exact stored row and the complete event stream for rollback assertions.
fn snapshot(fixture: &Fixture<'_>) -> (String, String) {
    (
        fixture.text_of("SELECT json_agg(items ORDER BY key)::text FROM items"),
        fixture.text_of("SELECT json_agg(events ORDER BY seq)::text FROM events"),
    )
}

/// The re-opened claim retains its acquisition binding while the previous lease epoch expires.
#[test]
fn postgres_spawner_login_reopen_keeps_run_bound_writes_fenced() {
    with_postgres(
        module_path!(),
        "postgres_spawner_login_reopen_keeps_run_bound_writes_fenced",
        |fixture| {
            super::start_daemon_without_serving(fixture.py);
            let login = spawner(fixture);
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

            for verb in [
                "park",
                "complete",
                "delegate",
                "add_evidence",
                "submit",
                "edit_definition",
                "close_on_decision",
                "heartbeat",
                "release",
            ] {
                let error = send(
                    verb,
                    json!({"key":KEY,"card":KEY,"epoch":epoch,"run_id":FIRST,
                "worker":"fixture-worker","kind":"decision","ref":{"id":"D-1"},
                "fields":{"depends_on":[]},"decision_ref":"D-1","exit_class":"check_fail"}),
                )
                .unwrap_err();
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
                    &[json!([{"project":"demo","id":"ORPHAN",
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
            let before = snapshot(fixture);
            let missing_binding = send("record_run", body).unwrap_err();
            assert!(
                missing_binding.contains("spawner-held"),
                "{missing_binding}"
            );
            assert_eq!(snapshot(fixture), before);
        },
    );
}

/// Build a valid dissent with independently identified source runs for the two families.
fn dissent(epoch: u64, head: &str) -> Value {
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

/// A scoped dispatcher with valid membership and review evidence reaches the item fence.
#[test]
fn postgres_spawner_login_configured_dispatcher_cannot_reconcile_run_bound_item() {
    with_postgres(
        module_path!(),
        "postgres_spawner_login_configured_dispatcher_cannot_reconcile_run_bound_item",
        |fixture| {
            let py = fixture.py;
            super::start_daemon_without_serving(py);
            ready_routes(py, fixture);
            let claimant = spawner(fixture);
            let dispatcher = spawner_named(fixture, "fixture-dispatcher");
            claim(fixture, &claimant);
            fixture.sql("UPDATE items SET state='in_review',round=1 WHERE key='demo:LAMPS'");
            let reopened = fixture
                .call(
                    "reopen",
                    "router",
                    &[json!(KEY), json!("fixture reopen"), json!("D-1")],
                )
                .unwrap();
            let epoch = reopened["epoch"].as_u64().unwrap();
            let head = "b".repeat(40);
            fixture.sql("UPDATE items SET state='in_review',round=1 WHERE key='demo:LAMPS'");
            fixture.sql(&format!("INSERT INTO evidence (key,epoch,kind,ref,verified,at)
            VALUES ('{KEY}',{epoch},'commit+ci','{{\"commit\":\"{head}\"}}',1,'2027-01-01T00:00:00Z')"));
            let request = dissent(epoch, &head);
            let proof = fixture.root.path().join("proof");
            pg_worker_core::run::record_io::create_private_dir(&proof).unwrap();
            let proof = proof.join(format!("{}-{}.json", "f".repeat(64), "a".repeat(64)));
            pg_worker_core::run::record_io::atomic_write_private(
                &proof,
                json!([request]).to_string().as_bytes(),
            )
            .unwrap();
            assert_eq!(
                write(
                    fixture,
                    &dispatcher,
                    "part_review_context",
                    json!({"key":KEY})
                )
                .unwrap(),
                json!({"key":KEY,"epoch":epoch,"round":1,"head":head})
            );
            let before = snapshot(fixture);
            let error = write(fixture, &dispatcher, VERB, request).unwrap_err();
            assert!(
                error.contains("forbidden") && error.contains("spawner leases authorize"),
                "{error}"
            );
            assert_eq!(snapshot(fixture), before);
            assert_eq!(
                fixture.text_of(
                    "SELECT COUNT(*)::text FROM op_receipts WHERE verb='part_review_reconcile'"
                ),
                "0"
            );
        },
    );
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
            super::start_daemon_without_serving(py);
            let login = spawner(fixture);
            claim(fixture, &login);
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
