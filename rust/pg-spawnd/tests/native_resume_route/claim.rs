//! A typed resume claims its run's keys on the Keeper before it starts.

use super::{assert_resumed, Fixture, RUN};
use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    process::Stdio,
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
    if test -n "$FIXTURE_SHOW"; then
      printf '%s' "$FIXTURE_SHOW"
    else
      printf '{"state":"claimed","epoch":9,"claimed_by":"%s","lease_until":"2030-01-01T00:00:00Z"}' "$FIXTURE_HOLDER"
    fi ;;
  *) printf '{}' ;;
esac
"#;

/// Resume with `body` under a configured Keeper login, and return the acknowledgement.
fn resume(fixture: &Fixture, body: &Value, claimed: &str, holder: &str) -> Value {
    resume_with_show(fixture, body, claimed, holder, None)
}

/// Resume with a synthetic Keeper Show override when testing a saved epoch.
fn resume_with_show(
    fixture: &Fixture,
    body: &Value,
    claimed: &str,
    holder: &str,
    show: Option<&Value>,
) -> Value {
    let root = fixture.root.path();
    write_ready_script(&root.join("bin"), "curl", KEEPER);
    write_ready_script(
        &root.join("bin"),
        "scope-adapter",
        "#!/bin/sh\ncat >/dev/null\nprintf '{\"ok\":true}'\n",
    );
    fs::write(root.join("token"), "fixture-token").unwrap();
    let mut child = fixture
        .command()
        .args(["resume-local", RUN, "--state"])
        .arg(root.join("state"))
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", root.join("token"))
        .env("PG_SPAWND_ADAPTER", root.join("bin/scope-adapter"))
        .env("FIXTURE_CALLS", root.join("calls"))
        .env("FIXTURE_CLAIMED", claimed)
        .env("FIXTURE_HOLDER", holder)
        .env(
            "FIXTURE_SHOW",
            show.map(Value::to_string).unwrap_or_default(),
        )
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

/// The Keeper requests so far.
fn calls(fixture: &Fixture) -> String {
    fs::read_to_string(fixture.root.path().join("calls")).unwrap_or_default()
}

/// Persist the owned epoch as a stopped writer would and build its matching Keeper row.
fn saved_claim(fixture: &Fixture) -> Value {
    fs::write(
        fixture.directory.join("lane-claim.json"),
        r#"{"demo:FIXTURE":9}"#,
    )
    .unwrap();
    json!({"key":"demo:FIXTURE","state":"claimed","epoch":9,
        "claimed_by":"fixture-spawner","lease_until":"2099-01-01T00:00:00Z"})
}

#[test]
fn a_resume_refuses_a_foreign_or_unresolved_saved_claim_before_start_or_release() {
    let fixture = Fixture::new();
    let prior = fixture.record();
    let request = fixture.request();
    let mut show = saved_claim(&fixture);
    let claim_file = fixture.directory.join("lane-claim.json");
    let saved = fs::read(&claim_file).unwrap();
    for (binding, lease) in [
        (json!("run-other"), "2099-01-01T00:00:00Z"),
        (Value::Null, "2099-01-01T00:00:00Z"),
        (json!("run-other"), "2000-01-01T00:00:00Z"),
        (json!("bad-run-id"), "2000-01-01T00:00:00Z"),
    ] {
        // Each invocation starts a new supervisor and rereads the same saved epoch.
        show["claim_run_id"] = binding;
        show["lease_until"] = json!(lease);
        let before = calls(&fixture).len();
        let refused = resume_with_show(&fixture, &request, "demo:FIXTURE", "", Some(&show));
        assert_eq!(refused["ok"], false, "{show:#}: {refused:#}");
        assert!(
            refused["error"]
                .as_str()
                .unwrap()
                .contains("claim run binding is unreadable or names another run"),
            "{refused:#}"
        );
        let requests = calls(&fixture);
        let new_calls: Vec<_> = requests[before..].lines().collect();
        assert_eq!(new_calls.len(), 1, "{new_calls:?}");
        assert!(new_calls[0].ends_with("/v1/show"), "{new_calls:?}");
        assert_eq!(fixture.record(), prior);
        assert_eq!(fs::read(&claim_file).unwrap(), saved);
        assert!(!fixture
            .root
            .path()
            .join("state/last-codex-writer-start")
            .exists());
    }
}

#[test]
fn a_resume_reuses_its_bound_claim_or_a_legacy_unbound_claim() {
    for bound in [true, false] {
        let fixture = Fixture::new();
        let prior = fixture.record();
        let mut show = saved_claim(&fixture);
        if bound {
            show["claim_run_id"] = json!(RUN);
        }
        let ack = resume_with_show(
            &fixture,
            &fixture.request(),
            "demo:FIXTURE",
            "",
            Some(&show),
        );
        assert_eq!(ack["ok"], true, "{show:#}: {ack:#}");
        assert_resumed(&fixture, &prior);
        let claim_file = fixture.directory.join("lane-claim.json");
        let deadline = Instant::now() + Duration::from_secs(30);
        while claim_file.exists() {
            assert!(Instant::now() < deadline, "{}", calls(&fixture));
            std::thread::sleep(Duration::from_millis(50));
        }
        let requests = calls(&fixture);
        let requests: Vec<_> = requests.lines().collect();
        assert_eq!(requests.len(), 2, "{requests:?}");
        assert!(requests[0].ends_with("/v1/show"), "{requests:?}");
        assert!(
            requests[1].ends_with("/v1/release?fmt=json"),
            "{requests:?}"
        );
        assert!(requests[1].contains(r#""epoch":9"#), "{requests:?}");
    }
}

#[test]
fn a_resume_whose_key_is_claimed_is_refused_and_leaves_the_run_as_it_was() {
    let fixture = Fixture::new();
    let prior = fixture.record();
    let refused = resume(
        &fixture,
        &fixture.request(),
        "demo:FIXTURE",
        "fixture-other",
    );
    assert_eq!(refused["ok"], false, "{refused:#}");
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.starts_with("lane_collision: demo:FIXTURE is held by claim of fixture-other"),
        "{error}"
    );
    assert_eq!(fixture.record(), prior);
}

#[test]
fn a_resume_that_adds_items_starts_on_the_claim_of_its_launch_parent() {
    let fixture = Fixture::new();
    let mut prior = fixture.record();
    prior["keeper_parent_principal"] = json!("fixture-parent");
    fs::write(fixture.directory.join("record.json"), prior.to_string()).unwrap();
    let mut body = fixture.request();
    body["add_items"] = json!(["demo:ADDED"]);
    body["decision"] = json!("D-1");
    let ack = resume(&fixture, &body, "demo:ADDED", "fixture-parent");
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
