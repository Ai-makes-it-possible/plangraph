use super::{fixture::Fixture, Object, Python};
mod spawner_claims;
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, start_daemon_without_serving,
};
use serde_json::{json, Value};

const START: i64 = 1_800_000_000;
const KEY: &str = "demo:LAMPS";

mod boundaries;
mod episodes;
mod origin;
use origin::{git, watchdog_fixture};

/// Set the fixture's clock without altering timers or elapsed time on the host.
fn clock<'py>(py: &'py Python, fixture: &Fixture<'py>) -> Object<'py> {
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let clock = mock
        .call(&[], &[("return_value", &py.json(&START).unwrap())])
        .unwrap();
    fixture.store.set("clock", &clock).unwrap();
    clock
}

/// A live renewal reports elapsed idle hours and preserves per-key refusals.
#[test]
fn claim_activity_heartbeat_batch_reports_renewed_idle_claims_through_normal_verb() {
    let Some(py) = interpreter_for(
        module_path!(),
        "claim_activity_heartbeat_batch_reports_renewed_idle_claims_through_normal_verb",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    start_daemon_without_serving(&py);
    let clock = clock(&py, &fixture);
    let claim = fixture
        .call("claim", "lead", &[json!(KEY), json!(25_200)])
        .unwrap();
    let epoch = &claim["epoch"];
    clock
        .set("return_value", &py.json(&(START + 10_800)).unwrap())
        .unwrap();
    let renewed = fixture
        .call(
            "heartbeat_batch",
            "lead",
            &[json!([
                {"key": KEY, "epoch": epoch}, {"key":"demo:UNKNOWN", "epoch":epoch}
            ])],
        )
        .unwrap();
    assert_eq!(renewed["results"][0]["idle_hours"], 3.0);
    assert_eq!(renewed["results"][0]["epoch"], *epoch);
    assert_eq!(renewed["results"][1]["error"], "not_found");
    assert!(renewed["results"][1].get("idle_hours").is_none());
    super::super::claim_activity::install_text(&py).unwrap();
    let rendered = py
        .module("plangraph.keeper.fmt")
        .unwrap()
        .method(
            "result_text",
            &[
                &py.text("heartbeat_batch").unwrap(),
                &py.json(&renewed).unwrap(),
            ],
        )
        .unwrap();
    let rendered = py.decode(&rendered).unwrap();
    let (idle, refused) = rendered.split_once('\n').unwrap();
    assert!(idle.ends_with(" idle 3.00h"), "{rendered}");
    assert!(
        refused.starts_with("demo:UNKNOWN refused not_found:") && !refused.contains(" idle "),
        "{rendered}"
    );

    fixture
        .call(
            "incident",
            "lead",
            &[json!(KEY), json!("Worked on the lamp")],
        )
        .unwrap();
    let active = fixture
        .call(
            "heartbeat_batch",
            "lead",
            &[json!([{"key": KEY, "epoch": epoch}])],
        )
        .unwrap();
    assert_eq!(
        active,
        json!({"results":[{"key": KEY,"epoch":epoch,"lease_until":renewed["results"][0]["lease_until"]}]})
    );
    assert_eq!(fixture.show(KEY)["state"], Value::String("claimed".into()));
}

/// Enter the actual authenticated route handler with an isolated Store and clock.
fn watchdog<'py>(
    py: &'py Python,
    fixture: &Fixture<'py>,
    role: &str,
    shadow: bool,
) -> Result<Value, String> {
    watchdog_request(py, fixture, role, &json!({"shadow":shadow}))
}

/// Dispatch any watchdog request body through the installed route.
fn watchdog_request<'py>(
    py: &'py Python,
    fixture: &Fixture<'py>,
    role: &str,
    body: &Value,
) -> Result<Value, String> {
    let handler = keeper_handler(py, fixture);
    let verb = py.text("claim_watchdog").unwrap();
    let body = py.json(body).unwrap();
    let principal = fixture.principal(role);
    let result = handler
        .attr("_write")
        .unwrap()
        .call_preserving_error(&[&verb, &body, &principal], || Ok(()))
        .unwrap();
    result
        .map(|reply| reply.decode_json().unwrap())
        .ok_or_else(|| py.exception_summary().unwrap())
}

/// Use Keeper's real read and write dispatch with the fixture Store.
fn keeper_handler<'py>(py: &'py Python, fixture: &Fixture<'py>) -> Object<'py> {
    let module = py.module("plangraph.keeper.api").unwrap();
    let class = module.attr("KeeperHandler").unwrap();
    let handler = class.attr("__new__").unwrap().call(&[&class], &[]).unwrap();
    let server = py
        .module("types")
        .unwrap()
        .method("SimpleNamespace", &[])
        .unwrap();
    server.set("store", &fixture.store).unwrap();
    handler.set("server", &server).unwrap();
    handler
}

/// Keep batch authority with l1 and worker and require the current claimant and epoch.
#[test]
fn batch_lease_verbs_preserve_roles_and_epoch_checks() {
    let Some(py) = interpreter_for(
        module_path!(),
        "batch_lease_verbs_preserve_roles_and_epoch_checks",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    start_daemon_without_serving(&py);
    let clock = clock(&py, &fixture);
    let handler = keeper_handler(&py, &fixture);
    let auth = py.module("plangraph.keeper.auth").unwrap();
    let login = |name, role, project| {
        auth.method(
            "add_principal",
            &[
                &fixture.conn,
                &py.text(name).unwrap(),
                &py.text(role).unwrap(),
                &py.json(&[project]).unwrap(),
            ],
        )
        .unwrap()
    };
    let first_login = login("launch-one", "l1", "demo");
    let second_login = login("launch-two", "worker", "demo");
    let outside_login = login("launch-outside", "worker", "else");
    let spawner = login("launch-spawner", "spawner", "demo");
    let send = |token: &Object<'_>, verb: &str, value: Value| {
        let principal = auth
            .method("authenticate", &[&fixture.conn, token])
            .unwrap();
        handler
            .attr("_write")
            .unwrap()
            .call_preserving_error(
                &[
                    &py.text(verb).unwrap(),
                    &py.json(&value).unwrap(),
                    &principal,
                ],
                || Ok(()),
            )
            .unwrap()
            .map(|reply| reply.decode_json::<Value>().unwrap())
            .ok_or_else(|| py.exception_summary().unwrap())
    };
    let claim =
        |login| send(login, "claim_batch", json!({"keys":[KEY]})).unwrap()["results"][0].clone();
    let heartbeat = |login, epoch| {
        send(
            login,
            "heartbeat_batch",
            json!({"claims":[{"key":KEY,"epoch":epoch}]}),
        )
        .unwrap()["results"][0]
            .clone()
    };
    let release = |login, epoch| send(login, "release", json!({"key":KEY,"epoch":epoch}));

    assert_eq!(claim(&outside_login)["error"], "forbidden");
    for (verb, body) in [
        ("claim", json!({"key":KEY})),
        ("claim_batch", json!({"keys":[KEY]})),
    ] {
        assert!(send(&spawner, verb, body)
            .unwrap_err()
            .contains("forbidden"));
    }
    let first = claim(&first_login);
    let first_epoch = first["epoch"].as_u64().unwrap();
    clock
        .set("return_value", &py.json(&(START + 180)).unwrap())
        .unwrap();
    let renewed = heartbeat(&first_login, first_epoch);
    assert_eq!(renewed["epoch"], first_epoch);
    assert!(renewed["lease_until"].as_str() > first["lease_until"].as_str());

    assert_eq!(heartbeat(&second_login, first_epoch)["error"], "forbidden");
    fixture.sql("UPDATE items SET delegate='launch-spawner' WHERE key='demo:LAMPS'");
    assert!(send(
        &spawner,
        "heartbeat_batch",
        json!({"claims":[{"key":KEY,"epoch":first_epoch}]}),
    )
    .unwrap_err()
    .contains("forbidden"));
    assert!(release(&spawner, first_epoch)
        .unwrap_err()
        .contains("forbidden"));
    fixture.sql("UPDATE items SET delegate='launch-two' WHERE key='demo:LAMPS'");
    assert_eq!(heartbeat(&second_login, first_epoch)["epoch"], first_epoch);
    assert!(release(&second_login, first_epoch)
        .unwrap_err()
        .contains("forbidden"));
    assert_eq!(release(&first_login, first_epoch).unwrap()["key"], KEY);
    let second = claim(&first_login);
    let second_epoch = second["epoch"].as_u64().unwrap();
    assert!(second_epoch > first_epoch);
    assert_eq!(heartbeat(&first_login, first_epoch)["error"], "epoch_stale");
    assert!(release(&first_login, first_epoch)
        .unwrap_err()
        .contains("epoch_stale"));
    assert_eq!(heartbeat(&first_login, second_epoch)["epoch"], second_epoch);
    assert_eq!(release(&first_login, second_epoch).unwrap()["key"], KEY);

    fixture
        .call(
            "create_items",
            "router",
            &[json!([
                {"project":"demo","id":"INDEX","kind":"goal","title":"Verify the index","depends_on":["STALE"]},
                {"project":"demo","id":"STALE","title":"Stale work index","done_criteria":"The index is verified.",
                 "description":"Why: stale.\nHow: verify."}
            ])],
        )
        .unwrap();
    let index = py
        .json(&json!({"demo":{
            "stale":true,"reason":"fixture index expired","commits":{},"prs":{},"branches":[]
        }}))
        .unwrap();
    let stale_index = py
        .module("unittest.mock")
        .unwrap()
        .attr("Mock")
        .unwrap()
        .call(&[], &[("return_value", &index)])
        .unwrap();
    fixture.store.set("_work_indexes", &stale_index).unwrap();
    let refused = send(&first_login, "claim_batch", json!({"keys":["demo:STALE"]})).unwrap();
    assert_eq!(refused["results"][0]["error"], "bad_state");
    assert!(refused["results"][0]["msg"]
        .as_str()
        .unwrap()
        .contains("work index unverified: fixture index expired"));
    let forced = send(
        &first_login,
        "claim_batch",
        json!({
            "keys":["demo:STALE"],"force_stale":"fixture override"
        }),
    )
    .unwrap();
    assert!(forced["results"][0]["epoch"].as_u64().is_some(), "{forced}");
}

/// Verify the alert threshold, cross-lane work, a dated hold, and the atomic idle release.
#[test]
fn claim_activity_watchdog_uses_current_epoch_and_commits_one_release_incident() {
    let Some(py) = interpreter_for(
        module_path!(),
        "claim_activity_watchdog_uses_current_epoch_and_commits_one_release_incident",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    let clock = clock(&py, &fixture);
    let claim = fixture
        .call("claim", "lead", &[json!(KEY), json!(36_000)])
        .unwrap();
    let epoch = &claim["epoch"];
    let decisions = watchdog_fixture(&py, &fixture, true);
    fixture.sql("UPDATE items SET track='fixture' WHERE key='demo:LAMPS'");
    fixture
        .call("set_priority", "router", &[json!(KEY), json!(10)])
        .unwrap();
    let advance = |hours: i64| {
        clock
            .set("return_value", &py.json(&(START + hours * 3600)).unwrap())
            .unwrap()
    };
    advance(3);
    assert_eq!(
        watchdog(&py, &fixture, "router", true).unwrap()["idle_claims"],
        json!([])
    );
    fixture
        .call("heartbeat", "lead", &[json!(KEY), epoch.clone()])
        .unwrap();
    let digest = watchdog(&py, &fixture, "router", false).unwrap();
    assert_eq!(digest["idle_claims"][0]["idle_hours"], 3.0);
    assert_eq!(digest["idle_claims"][0]["alert"], true);
    assert!(watchdog(&py, &fixture, "lead", false)
        .unwrap_err()
        .starts_with("forbidden:"));

    let repo = fixture.root.path().join("track");
    let unrelated = fixture.root.path().join("message");
    std::fs::write(&unrelated, "x".repeat(1_100_000)).unwrap();
    git(
        &repo,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-F",
            unrelated.to_str().unwrap(),
        ],
        START + 10_800,
    );
    git(
        &repo,
        &["switch", "-q", "-c", "another-lane"],
        START + 10_800,
    );
    git(
        &repo,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Work\n\nPlan-Item: demo:LAMPS",
        ],
        START + 10_900,
    );
    git(&repo, &["switch", "-q", "main"], START + 10_800);
    assert_eq!(
        watchdog(&py, &fixture, "router", false).unwrap()["idle_claims"],
        json!([])
    );

    advance(9);
    let expiry = chrono::DateTime::from_timestamp(START + 36000, 0)
        .unwrap()
        .to_rfc3339();
    let hold =
        format!("| D-1 | demo | `HOLD idle-claim {KEY} {epoch} {expiry}` | routing | review |");
    decisions
        .set("return_value", &py.json(&json!({"D-1":[hold]})).unwrap())
        .unwrap();
    let held = watchdog(&py, &fixture, "router", false).unwrap();
    assert_eq!(held["idle_claims"][0]["action"], "held");
    assert_eq!(fixture.show(KEY)["state"], "claimed");
    let malformed =
        format!("| D-1 | demo | HOLD idle-claim {KEY} old {expiry} | routing | review |");
    decisions
        .set(
            "return_value",
            &py.json(&json!({"D-1":[malformed]})).unwrap(),
        )
        .unwrap();
    assert_eq!(
        watchdog(&py, &fixture, "router", false).unwrap()["idle_claims"][0]["action"],
        "hold_unreadable"
    );
    let expired = chrono::DateTime::from_timestamp(START + 8 * 3600, 0)
        .unwrap()
        .to_rfc3339();
    let expired =
        format!("| D-1 | demo | HOLD idle-claim {KEY} {epoch} {expired} | routing | review |");
    let other_epoch =
        format!("| D-2 | demo | HOLD idle-claim {KEY} 0 {expiry} | routing | review |");
    decisions
        .set(
            "return_value",
            &py.json(&json!({"D-1":[expired],"D-2":[other_epoch]}))
                .unwrap(),
        )
        .unwrap();
    let shadow = watchdog(&py, &fixture, "router", true).unwrap();
    assert_eq!(shadow["idle_claims"][0]["action"], "would_release");
    assert_eq!(shadow["idle_claims"][0]["alert"], false);
    assert_eq!(fixture.show(KEY)["state"], "claimed");

    fixture
        .call("set_priority", "router", &[json!(KEY), json!(8)])
        .unwrap();
    let lower = watchdog(&py, &fixture, "router", false).unwrap();
    assert_eq!(lower["idle_claims"][0]["action"], "idle");
    fixture
        .call("set_priority", "router", &[json!(KEY), json!(10)])
        .unwrap();

    let original = fixture.store.attr("_record_claim_train").unwrap();
    let failure = py
        .module("builtins")
        .unwrap()
        .method(
            "RuntimeError",
            &[&py.text("fixture failure after release").unwrap()],
        )
        .unwrap();
    let failing = py
        .module("unittest.mock")
        .unwrap()
        .attr("Mock")
        .unwrap()
        .call(&[], &[("side_effect", &failure)])
        .unwrap();
    fixture.store.set("_record_claim_train", &failing).unwrap();
    let failed = watchdog(&py, &fixture, "router", false).unwrap();
    assert_eq!(failed["idle_claims"][0]["action"], "check_failed");
    assert_eq!(fixture.show(KEY)["state"], "claimed");
    assert_eq!(fixture.text_of("SELECT CAST(COUNT(*) AS TEXT) FROM events WHERE key='demo:LAMPS' AND type='incident_appended'"), "0");
    let pending = watchdog_request(
        &py,
        &fixture,
        "router",
        &json!({"delivery":{"pending_after":0}}),
    )
    .unwrap();
    assert_eq!(pending["pending"], json!([]));
    fixture.store.set("_record_claim_train", &original).unwrap();

    let released = watchdog(&py, &fixture, "router", false).unwrap();
    assert_eq!(released["idle_claims"][0]["action"], "released");
    assert_eq!(fixture.show(KEY)["state"], "open");
    let payload: Value = serde_json::from_str(
        &fixture.text_of("SELECT payload FROM events WHERE key='demo:LAMPS' AND type='released'"),
    )
    .unwrap();
    let track_base = std::process::Command::new("git")
        .current_dir(&repo)
        .args(["rev-parse", "main"])
        .output()
        .unwrap();
    assert!(track_base.status.success());
    assert_eq!(
        payload["bases"]["demo/fixture"],
        String::from_utf8(track_base.stdout).unwrap().trim()
    );
    assert_eq!(payload["base"], payload["bases"]["demo"]);
    assert_ne!(payload["base"], payload["bases"]["demo/fixture"]);
    assert_eq!(fixture.text_of("SELECT CAST(COUNT(*) AS TEXT) FROM events WHERE key='demo:LAMPS' AND type='incident_appended'"), "1");
    assert_eq!(
        watchdog(&py, &fixture, "router", false).unwrap()["idle_claims"],
        json!([])
    );
}
