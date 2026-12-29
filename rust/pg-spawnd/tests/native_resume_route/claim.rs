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
  */v1/show)
      case "$*" in
          *key=demo:SECOND*) printf '%s' "$FIXTURE_SECOND_GRANT"; exit 0 ;;
      esac
      if [ -n "$FIXTURE_REUSE_GRANT" ] && [ "$(grep -c /v1/show "$FIXTURE_CALLS")" -gt 1 ]; then
          printf '%s' "$FIXTURE_REUSE_GRANT"
      else
          printf '%s' "$FIXTURE_GRANT"
      fi ;;
  */v1/snapshot) printf '%s' "$FIXTURE_SNAPSHOT" ;;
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
        "#!/bin/sh\ncat >/dev/null\nprintf '{\"ok\":%s}' \"${FIXTURE_ADAPTER_OK:-true}\"\n",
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

fn bind(fixture: &Fixture) {
    let scope = fixture.root.path().join("state/run-lifecycle/scope");
    fs::create_dir_all(&scope).unwrap();
    fs::write(
        scope.join(RUN),
        r#"{"principal":"fixture-parent","parent":"run-parent"}"#,
    )
    .unwrap();
}

/// A foreign same-login grant cannot enter the durable steer queue.
#[test]
fn typed_steer_saves_only_the_launch_parents_current_epoch() {
    let fixture = Fixture::new();
    let mut record = fixture.record();
    record["status"] = json!("running");
    record["keeper_parent_principal"] = json!("fixture-parent");
    record["keeper_parent_run_id"] = json!("run-other");
    bind(&fixture);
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
    let denied = send(
        keeper_command(
            &fixture,
            "steer-local",
            "",
            &scope_grant("fixture-parent", Some("run-parent")),
        )
        .arg("--scope-json")
        .env("FIXTURE_ADAPTER_OK", "false"),
        &body,
    );
    assert_eq!(denied["ok"], false, "{denied}");
    assert!(denied["error"]
        .as_str()
        .unwrap()
        .contains("scope verification"));
    assert!(!fixture.directory.join("steer.json").exists());
    let accepted = steer("run-parent");
    assert_eq!(accepted["ok"], true, "{accepted}");
    assert_eq!(accepted["scope_admission"]["grants"][0]["epoch"], 9);

    let first = scope_grant("fixture-parent", Some("run-parent"));
    let mut second = first.clone();
    second["key"] = json!("demo:SECOND");
    second["epoch"] = json!(12);
    let mut snapshot = [first.clone(), second.clone()];
    for row in &mut snapshot {
        row.as_object_mut().unwrap().remove("claim_run_id");
        row["updated_at"] = json!("revision");
    }
    let accepted = send(
        keeper_command(&fixture, "steer-local", "", &first)
            .arg("--scope-json")
            .env("FIXTURE_SECOND_GRANT", second.to_string())
            .env("FIXTURE_SNAPSHOT", json!({"items":snapshot}).to_string()),
        &json!({"message":"add roster","add_items":["demo:ADDED","demo:SECOND"],"decision":"D-2"}),
    );
    assert_eq!(accepted["ok"], true, "{accepted}");
    assert_eq!(accepted["scope_admission"]["grants"][1]["epoch"], 12);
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
    prior["keeper_parent_run_id"] = json!("run-other");
    bind(&fixture);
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
    fs::write(fixture.root.path().join("calls"), "").unwrap();
    let denied = send(
        keeper_command(
            &fixture,
            "resume-local",
            "demo:ADDED",
            &scope_grant("fixture-parent", Some("run-parent")),
        )
        .env(
            "FIXTURE_REUSE_GRANT",
            scope_grant("fixture-parent", Some("run-other")).to_string(),
        ),
        &body,
    );
    assert_eq!(denied["ok"], false, "{denied}");
    assert!(
        denied["error"].as_str().unwrap().contains("run differs"),
        "{denied}"
    );
    assert_eq!(calls(&fixture).matches("/v1/show").count(), 2);
    assert_eq!(fixture.record(), prior);
    fs::write(fixture.root.path().join("calls"), "").unwrap();
    fs::write(
        fixture.directory.join("steer.json"),
        json!([{
            "id":1,"message":"prior approval","queued_at":"2026-12-29T00:00:00Z",
            "admission":{"decision":"D-1","add_items":["demo:ADDED"],"grants":[
                {"key":"demo:ADDED","claimant":"fixture-parent","run_id":"run-parent","epoch":8}
            ]}
        }])
        .to_string(),
    )
    .unwrap();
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

#[test]
fn pre_upgrade_scope_resumes_on_the_eligible_unbound_parent() {
    let fixture = Fixture::new();
    fs::remove_file(
        fixture
            .root
            .path()
            .join("state/run-lifecycle/scope")
            .join(RUN),
    )
    .unwrap();
    let mut record = fixture.record();
    record["keeper_parent_principal"] = json!("fixture-parent");
    record["item_keys"] = json!(["demo:FIXTURE", "demo:ADDED"]);
    record["scope_admissions"] = json!([{"decision":"D-1","add_items":["demo:ADDED"]}]);
    fs::write(fixture.directory.join("record.json"), record.to_string()).unwrap();
    let reply = resume(
        &fixture,
        &fixture.request(),
        "demo:ADDED",
        &scope_grant("fixture-parent", None),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(!calls(&fixture)
        .lines()
        .any(|line| line.contains("/v1/claim") && line.contains("demo:ADDED")));
}

#[test]
fn managed_scope_fence_executable_rechecks_the_live_lease() {
    let fixture = Fixture::new();
    let grant = scope_grant("fixture-parent", Some("run-parent"));
    let check =
        |current: &Value| {
            keeper_command(&fixture, "native-scope-fence", "", current)
            .env(pg_worker_core::writer_publish::SCOPE_FENCE, json!([{
                "key":"demo:ADDED","epoch":9,"claimant":"fixture-parent","run_id":"run-parent"
            }]).to_string())
            .output().unwrap()
        };
    let ok = check(&grant);
    assert!(ok.status.success(), "{ok:?}");
    let mut expired = grant;
    expired["lease_until"] = json!("2000-01-01T00:00:00Z");
    let lost = check(&expired);
    assert!(!lost.status.success(), "{lost:?}");
    assert!(
        String::from_utf8_lossy(&lost.stderr).contains("lease is missing or expired"),
        "{lost:?}"
    );
}
