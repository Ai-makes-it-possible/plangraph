//! A typed resume claims its run's keys on the Keeper before it starts.

use super::{Fixture, RUN};
use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// A Keeper that refuses every claim of a key in `claimed`, and shows that key as claimed by
/// `holder`. Every request it gets is one line of `calls`.
const KEEPER: &str = r#"#!/bin/sh
test -n "$FIXTURE_CALLS" || exit 0
cat >/dev/null
printf '%s\n' "$*" >> "$FIXTURE_CALLS"
for last do :; done
case "$last" in
  */v1/claim*)
    case "$*" in
      *"$FIXTURE_CLAIMED"*) printf '{"error":"conflict","msg":"%s already claimed"}' "$FIXTURE_CLAIMED" ;;
      *) printf '{"epoch":4}' ;;
    esac ;;
  */v1/show) printf '%s' "$FIXTURE_GRANT" ;;
  *) printf '{}' ;;
esac
"#;

/// Resume with `body` under a configured Keeper login, and return the acknowledgement.
fn resume(fixture: &Fixture, body: &Value, claimed: &str, grant: &Value) -> Value {
    let mut command = keeper_command(fixture, "resume-local", claimed, grant);
    send(&mut command, body)
}

/// Set up a typed entry point with the same synthetic Keeper on both paths.
fn keeper_command(fixture: &Fixture, verb: &str, claimed: &str, grant: &Value) -> Command {
    let root = fixture.root.path();
    write_ready_script(&root.join("bin"), "curl", KEEPER);
    write_ready_script(
        &root.join("bin"),
        "scope-adapter",
        "#!/bin/sh\ncat >/dev/null\nprintf '{\"ok\":true}'\n",
    );
    fs::write(root.join("token"), "fixture-token").unwrap();
    let mut command = fixture.command();
    command
        .args([verb, RUN, "--state"])
        .arg(root.join("state"))
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", root.join("token"))
        .env("PG_SPAWND_ADAPTER", root.join("bin/scope-adapter"))
        .env("FIXTURE_CALLS", root.join("calls"))
        .env("FIXTURE_CLAIMED", claimed)
        .env("FIXTURE_GRANT", grant.to_string());
    command
}

/// Send a typed request to the owning host and read its acknowledgment.
fn send(command: &mut Command, body: &Value) -> Value {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{body}").unwrap();
    let output = child.wait_with_output().unwrap();
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&output.stderr)))
}

/// A foreign same-login grant cannot enter the durable steer queue.
#[test]
fn typed_steer_saves_only_the_launch_parents_current_epoch() {
    let fixture = Fixture::new();
    let mut record = fixture.record();
    record["status"] = json!("running");
    record["keeper_parent_principal"] = json!("fixture-parent");
    record["keeper_parent_run_id"] = json!("run-parent");
    fs::write(fixture.directory.join("record.json"), record.to_string()).unwrap();
    let body = json!({"message":"add scope","add_items":["demo:ADDED"],"decision":"D-1"});
    let steer = |run| {
        let grant = scope_grant("fixture-parent", Some(run));
        send(
            keeper_command(&fixture, "steer-local", "", &grant).arg("--scope-json"),
            &body,
        )
    };
    let denied = steer("run-other");
    assert_eq!(denied["ok"], false, "{denied}");
    assert!(!fixture.directory.join("steer.json").exists());
    let accepted = steer("run-parent");
    assert_eq!(accepted["ok"], true, "{accepted}");
    assert_eq!(accepted["scope_admission"]["grants"][0]["epoch"], 9);
}

/// The Keeper requests so far.
fn calls(fixture: &Fixture) -> String {
    fs::read_to_string(fixture.root.path().join("calls")).unwrap_or_default()
}

#[test]
fn a_resume_whose_key_is_claimed_is_refused_and_leaves_the_run_as_it_was() {
    let fixture = Fixture::new();
    let prior = fixture.record();
    let refused = resume(
        &fixture,
        &fixture.request(),
        "demo:FIXTURE",
        &scope_grant("fixture-other", None),
    );
    assert_eq!(refused["ok"], false, "{refused:#}");
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.starts_with("lane_collision: demo:FIXTURE is held by claim of fixture-other"),
        "{error}"
    );
    assert_eq!(fixture.record(), prior);
}

/// A current claim whose principal and optional run are visible to Keeper.
fn scope_grant(holder: &str, run: Option<&str>) -> Value {
    let mut grant = json!({"key":"demo:ADDED","epoch":9,"claimed_by":holder,"state":"claimed",
        "lease_until":"2099-01-01T00:00:00Z"});
    if let Some(run) = run {
        grant["claim_run_id"] = json!(run);
    }
    grant
}

#[test]
fn a_resume_that_adds_items_starts_on_the_claim_of_its_launch_parent() {
    let fixture = Fixture::new();
    let mut prior = fixture.record();
    prior["keeper_parent_principal"] = json!("fixture-parent");
    prior["keeper_parent_run_id"] = json!("run-parent");
    fs::write(fixture.directory.join("record.json"), prior.to_string()).unwrap();
    let mut body = fixture.request();
    body["add_items"] = json!(["demo:ADDED"]);
    body["decision"] = json!("D-1");
    let mut expired = scope_grant("fixture-parent", Some("run-parent"));
    expired["lease_until"] = json!("2000-01-01T00:00:00Z");
    for grant in [
        scope_grant("fixture-parent", Some("run-different")),
        expired,
    ] {
        let denied = resume(&fixture, &body, "demo:ADDED", &grant);
        assert_eq!(denied["ok"], false, "{denied:#}");
        assert_eq!(fixture.record(), prior);
        assert!(!calls(&fixture).contains("/v1/claim"));
    }
    let ack = resume(
        &fixture,
        &body,
        "demo:ADDED",
        &scope_grant("fixture-parent", Some("run-parent")),
    );
    assert_eq!(ack["ok"], true, "{ack:#}");
    assert_eq!(
        fixture.record()["item_keys"],
        json!(["demo:FIXTURE", "demo:ADDED"])
    );
    // The run gives back its own claim when it ends; the parent's claim stays.
    let released = |calls: &str| -> Vec<String> {
        calls
            .lines()
            .filter(|call| call.contains("/v1/release"))
            .map(str::to_owned)
            .collect()
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while released(&calls(&fixture)).is_empty() {
        assert!(Instant::now() < deadline, "{}", calls(&fixture));
        std::thread::sleep(Duration::from_millis(50));
    }
    let released = released(&calls(&fixture));
    assert!(
        released.len() == 1 && released[0].contains("demo:FIXTURE"),
        "{released:?}"
    );
}
