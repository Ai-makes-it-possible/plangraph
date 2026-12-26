use super::{fixture::Fixture, Object, Python};
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, start_daemon_without_serving,
};
use serde_json::{json, Value};

const START: i64 = 1_800_000_000;
const KEY: &str = "demo:LAMPS";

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
    let verb = py.text("claim_watchdog").unwrap();
    let body = py.json(&json!({"shadow":shadow})).unwrap();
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

/// Supply deterministic local refs and a protected decision read for the daemon bindings.
fn watchdog_fixture<'py>(py: &'py Python, fixture: &Fixture<'py>) -> Object<'py> {
    let config = py
        .module("types")
        .unwrap()
        .method("SimpleNamespace", &[])
        .unwrap();
    config
        .set(
            "_data",
            &py.json(&json!({
                "claim_watchdog":{"alerts":true,"release":true,"routing_principal":"router"}
            }))
            .unwrap(),
        )
        .unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let daemon = py.module("plangraph.keeper.daemon").unwrap();
    let stub = mock
        .call(&[], &[("return_value", &py.int(0).unwrap())])
        .unwrap();
    daemon.set("run", &stub).unwrap();
    assert_eq!(py.run_daemon(&config, &py.dict().unwrap()), Ok(0));

    let repo = fixture.root.path();
    git(repo, &["init", "-q", "-b", "main"], START - 1);
    git(
        repo,
        &["commit", "-q", "--allow-empty", "-m", "Base"],
        START - 1,
    );
    let context = fixture.store.attr("ctx").unwrap();
    let adapter = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .attr("GitAdapter")
        .unwrap();
    context
        .set(
            "git",
            &adapter
                .call(&[&py.json(&json!({"demo":repo})).unwrap()], &[])
                .unwrap(),
        )
        .unwrap();
    let decisions = mock
        .call(&[], &[("return_value", &py.dict().unwrap())])
        .unwrap();
    let adapter = context.attr("decisions").unwrap();
    adapter.set("_rows_strict", &decisions).unwrap();
    adapter
        .set(
            "_from_origin",
            &py.module("builtins").unwrap().attr("True").unwrap(),
        )
        .unwrap();
    decisions
}

/// Git commits at a controlled time with an identity confined to the child command.
fn git(path: &std::path::Path, args: &[&str], at: i64) {
    let date = format!("@{at} +0000");
    let output = std::process::Command::new("git")
        .current_dir(path)
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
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
    let decisions = watchdog_fixture(&py, &fixture);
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

    let repo = fixture.root.path();
    git(
        repo,
        &["switch", "-q", "-c", "another-lane"],
        START + 10_800,
    );
    git(
        repo,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Work\n\nPlan-Item: demo:LAMPS",
        ],
        START + 10_800,
    );
    git(repo, &["switch", "-q", "main"], START + 10_800);
    assert_eq!(
        watchdog(&py, &fixture, "router", false).unwrap()["idle_claims"],
        json!([])
    );

    advance(9);
    let expiry = chrono::DateTime::from_timestamp(START + 36000, 0)
        .unwrap()
        .to_rfc3339();
    let hold =
        format!("| D-1 | demo | HOLD idle-claim {KEY} {epoch} {expiry} | routing | review |");
    decisions
        .set("return_value", &py.json(&json!({"D-1":[hold]})).unwrap())
        .unwrap();
    let held = watchdog(&py, &fixture, "router", false).unwrap();
    assert_eq!(held["idle_claims"][0]["action"], "held");
    assert_eq!(fixture.show(KEY)["state"], "claimed");
    decisions.set("return_value", &py.dict().unwrap()).unwrap();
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
    assert!(watchdog(&py, &fixture, "router", false).is_err());
    assert_eq!(fixture.show(KEY)["state"], "claimed");
    assert_eq!(fixture.text_of("SELECT CAST(COUNT(*) AS TEXT) FROM events WHERE key='demo:LAMPS' AND type='incident_appended'"), "0");
    fixture.store.set("_record_claim_train", &original).unwrap();

    let released = watchdog(&py, &fixture, "router", false).unwrap();
    assert_eq!(released["idle_claims"][0]["action"], "released");
    assert_eq!(fixture.show(KEY)["state"], "open");
    assert_eq!(fixture.text_of("SELECT CAST(COUNT(*) AS TEXT) FROM events WHERE key='demo:LAMPS' AND type='incident_appended'"), "1");
    assert_eq!(
        watchdog(&py, &fixture, "router", false).unwrap()["idle_claims"],
        json!([])
    );
}
