//! A typed resume claims its run's keys on the Keeper before it starts.

use super::{assert_resumed, Fixture, RUN};
use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// The fixture Keeper reports requested claims and enforces the run and epoch on bound writes.
const KEEPER: &str = r#"#!/bin/sh
test -n "$FIXTURE_CALLS" || exit 0
cat >/dev/null
printf '%s\n' "$*" >> "$FIXTURE_CALLS"
for last do :; done
case "$last" in
  */v1/claim*)
    case "$FIXTURE_CLAIMED:$FIXTURE_SHOW" in
      demo:FIXTURE:*'"claim_run_id"'*)
        case "$*" in
          *"\"run_id\":\"$FIXTURE_RUN\""*)
            if test -f "$FIXTURE_CALLS.released"; then
              printf '{"key":"demo:FIXTURE","epoch":10,"run_id":"%s"}' "$FIXTURE_RUN"
            else
              printf '{"error":"conflict","msg":"demo:FIXTURE already claimed"}'
            fi ;;
          *) printf '{"error":"forbidden","msg":"spawner lease requests require a valid run_id"}' ;;
        esac
        exit 0 ;;
    esac
    case "$*" in
      *"$FIXTURE_CLAIMED"*) printf '{"error":"conflict","msg":"%s already claimed"}' "$FIXTURE_CLAIMED" ;;
      *) printf '{"epoch":4}' ;;
    esac ;;
  */v1/show)
    case "$*" in
      *demo:LATER*) if test -n "$FIXTURE_SHOW_LATER"; then printf '%s' "$FIXTURE_SHOW_LATER"; exit 0; fi ;;
    esac
    if test -n "$FIXTURE_SHOW"; then
      printf '%s' "$FIXTURE_SHOW"
    else
      printf '{"state":"claimed","epoch":9,"claimed_by":"%s","lease_until":"2030-01-01T00:00:00Z"}' "$FIXTURE_HOLDER"
    fi ;;
  */v1/release*)
    case "$FIXTURE_CLAIMED:$FIXTURE_SHOW" in
      demo:FIXTURE:*'"claim_run_id"'*)
        case "$*" in
          *"\"run_id\":\"$FIXTURE_RUN\""*) ;;
          *) printf '{"error":"forbidden","msg":"spawner lease requests require a valid run_id"}'; exit 0 ;;
        esac
        epoch=9
        test ! -f "$FIXTURE_CALLS.released" || epoch=10
        case "$*" in
          *"\"epoch\":$epoch,"*|*"\"epoch\":$epoch}"*) ;;
          *) printf '{"error":"epoch_conflict"}'; exit 0 ;;
        esac
        case "$*" in
          *'"key":"demo:FIXTURE"'*) ;;
          *) printf '{"error":"not_found"}'; exit 0 ;;
        esac ;;
    esac
    : > "$FIXTURE_CALLS.released"
    printf '{"key":"demo:FIXTURE"}' ;;
  *) printf '{}' ;;
esac
"#;

/// Resume with a synthetic Keeper Show override when testing a saved epoch.
fn resume_with_show(
    fixture: &Fixture,
    body: &Value,
    claimed: &str,
    holder: &str,
    show: Option<&Value>,
) -> Value {
    let command = keeper_command(fixture, claimed, holder, show);
    resume_command(fixture, body, command)
}

/// Run the native resume route with an isolated fixture Keeper.
fn resume_command(fixture: &Fixture, body: &Value, mut command: Command) -> Value {
    let mut child = command
        .args(["resume-local", RUN, "--state"])
        .arg(fixture.root.path().join("state"))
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

/// Give a real native command the fixture Keeper, with no ambient login.
fn keeper_command(fixture: &Fixture, claimed: &str, holder: &str, show: Option<&Value>) -> Command {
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
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", root.join("token"))
        .env("PG_SPAWND_ADAPTER", root.join("bin/scope-adapter"))
        .env("FIXTURE_CALLS", root.join("calls"))
        .env("FIXTURE_CLAIMED", claimed)
        .env("FIXTURE_HOLDER", holder)
        .env("FIXTURE_RUN", RUN)
        .env(
            "FIXTURE_SHOW",
            show.map(Value::to_string).unwrap_or_default(),
        );
    command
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
        wait_for_receipt_removal(&fixture);
        let requests = calls(&fixture);
        let requests: Vec<_> = requests.lines().collect();
        assert_eq!(requests.len(), 2, "{requests:?}");
        assert!(requests[0].ends_with("/v1/show"), "{requests:?}");
        assert!(
            requests[1].ends_with("/v1/release?fmt=json"),
            "{requests:?}"
        );
        assert!(requests[1].contains(r#""epoch":9"#), "{requests:?}");
        assert_eq!(requests[1].contains(&format!(r#""run_id":"{RUN}""#)), bound);
    }
}

#[test]
fn a_resume_returns_and_reacquires_its_lapsed_bound_claim() {
    let fixture = Fixture::new();
    let prior = fixture.record();
    let mut show = saved_claim(&fixture);
    show["claim_run_id"] = json!(RUN);
    show["lease_until"] = json!("2000-01-01T00:00:00Z");
    let ack = resume_with_show(
        &fixture,
        &fixture.request(),
        "demo:FIXTURE",
        "",
        Some(&show),
    );
    assert_eq!(ack["ok"], true, "{ack:#}");
    assert_resumed(&fixture, &prior);
    wait_for_receipt_removal(&fixture);
    let requests = calls(&fixture);
    let requests: Vec<_> = requests.lines().collect();
    assert_eq!(requests.len(), 4, "{requests:?}");
    assert!(requests[0].ends_with("/v1/show"), "{requests:?}");
    for (request, route) in requests[1..].iter().zip(["release", "claim", "release"]) {
        assert!(
            request.ends_with(&format!("/v1/{route}?fmt=json")),
            "{request}"
        );
        assert!(
            request.contains(&format!(r#""run_id":"{RUN}""#)),
            "{request}"
        );
    }
    assert!(requests[1].contains(r#""epoch":9"#), "{requests:?}");
    assert!(requests[3].contains(r#""epoch":10"#), "{requests:?}");
}

/// Wait for the supervisor to acknowledge release and retire its saved epoch.
fn wait_for_receipt_removal(fixture: &Fixture) {
    let claim_file = fixture.directory.join("lane-claim.json");
    let deadline = Instant::now() + Duration::from_secs(10);
    while claim_file.exists() {
        assert!(Instant::now() < deadline, "{}", calls(fixture));
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_foreign_later_key_does_not_release_an_earlier_saved_claim() {
    let fixture = Fixture::new();
    let mut prior = fixture.record();
    prior["item_keys"] = json!(["demo:FIXTURE", "demo:LATER"]);
    fs::write(fixture.directory.join("record.json"), prior.to_string()).unwrap();
    let earlier = saved_claim(&fixture);
    let later = json!({"key":"demo:LATER", "state":"claimed", "epoch":3,
        "claimed_by":"fixture-spawner", "claim_run_id":"run-other",
        "lease_until":"2099-01-01T00:00:00Z"});
    let claim_file = fixture.directory.join("lane-claim.json");
    let epochs = json!({"demo:FIXTURE":9, "demo:LATER":3}).to_string();
    fs::write(&claim_file, &epochs).unwrap();
    let mut command = keeper_command(&fixture, "demo:LATER", "", Some(&earlier));
    command.env("FIXTURE_SHOW_LATER", later.to_string());
    let refused = resume_command(&fixture, &fixture.request(), command);
    assert_eq!(refused["ok"], false, "{refused:#}");
    assert!(refused["error"]
        .as_str()
        .unwrap()
        .contains("demo:LATER: claim run binding"));
    let requests = calls(&fixture);
    let requests: Vec<_> = requests.lines().collect();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert!(requests[0].contains("demo:FIXTURE") && requests[0].ends_with("/v1/show"));
    assert!(requests[1].contains("demo:LATER") && requests[1].ends_with("/v1/show"));
    assert!(!fixture.root.path().join("calls.released").exists());
    assert_eq!(fs::read_to_string(&claim_file).unwrap(), epochs);
    assert_eq!(fixture.record(), prior);
}

#[test]
fn writer_resume_refuses_a_foreign_saved_claim_with_the_landing_stop_intact() {
    let fixture = Fixture::new();
    let prior = fixture.record();
    let marker = fixture.directory.join("landing-stop.json");
    let receipt =
        json!({"status":"stopped", "run_id":RUN, "session_id":prior["session_id"]}).to_string();
    fs::write(&marker, &receipt).unwrap();
    let mut show = saved_claim(&fixture);
    show["claim_run_id"] = json!("run-other");
    let output = keeper_command(&fixture, "demo:FIXTURE", "", Some(&show))
        .arg("writer-resume")
        .arg(fixture.directory.join("record.json"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("claim run binding"), "{stderr}");
    assert_eq!(fs::read_to_string(&marker).unwrap(), receipt);
    assert_eq!(fixture.record(), prior);
    let requests = calls(&fixture);
    assert_eq!(requests.lines().count(), 1, "{requests}");
    assert!(requests.trim_end().ends_with("/v1/show"), "{requests}");
}

#[test]
fn a_resume_uses_the_parents_new_bound_epoch_after_its_saved_epoch_ends() {
    let fixture = Fixture::new();
    let mut prior = fixture.record();
    prior["keeper_parent_principal"] = json!("fixture-parent");
    fs::write(fixture.directory.join("record.json"), prior.to_string()).unwrap();
    fs::write(
        fixture.directory.join("lane-claim.json"),
        r#"{"demo:ADDED":9}"#,
    )
    .unwrap();
    let mut body = fixture.request();
    body["add_items"] = json!(["demo:ADDED"]);
    body["decision"] = json!("D-1");
    let show = json!({"key":"demo:ADDED", "state":"claimed", "epoch":10,
        "claimed_by":"fixture-parent", "claim_run_id":"run-parent",
        "lease_until":"2099-01-01T00:00:00Z"});
    let ack = resume_with_show(&fixture, &body, "demo:ADDED", "fixture-parent", Some(&show));
    assert_eq!(ack["ok"], true, "{ack:#}");
    assert_resumed(&fixture, &prior);
    assert_eq!(
        fixture.record()["item_keys"],
        json!(["demo:FIXTURE", "demo:ADDED"])
    );
    wait_for_receipt_removal(&fixture);
    let requests = calls(&fixture);
    assert!(requests
        .lines()
        .any(|line| line.contains("demo:ADDED") && line.ends_with("/v1/show")));
    assert!(
        requests
            .lines()
            .filter(|line| line.contains("demo:ADDED"))
            .all(|line| line.ends_with("/v1/show")),
        "{requests}"
    );
}

#[test]
fn a_resume_whose_key_is_claimed_is_refused_and_leaves_the_run_as_it_was() {
    let fixture = Fixture::new();
    let prior = fixture.record();
    let refused = resume_with_show(
        &fixture,
        &fixture.request(),
        "demo:FIXTURE",
        "fixture-other",
        None,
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
    let ack = resume_with_show(&fixture, &body, "demo:ADDED", "fixture-parent", None);
    assert_eq!(ack["ok"], true, "{ack:#}");
    assert_eq!(
        fixture.record()["item_keys"],
        json!(["demo:FIXTURE", "demo:ADDED"])
    );
    // The run gives back its own claim when it ends; the parent's claim stays.
    wait_for_receipt_removal(&fixture);
    let requests = calls(&fixture);
    let released: Vec<_> = requests
        .lines()
        .filter(|call| call.contains("/v1/release"))
        .collect();
    assert!(
        released.len() == 1 && released[0].contains("demo:FIXTURE"),
        "{released:?}"
    );
}
