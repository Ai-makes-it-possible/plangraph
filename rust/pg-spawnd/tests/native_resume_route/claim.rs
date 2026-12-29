//! A typed resume claims its run's keys on the Keeper before it starts.

use super::{Fixture, RUN};
use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::{
    fs,
    io::{Seek, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[path = "../common/scope_keeper.rs"]
mod scope_keeper;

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
  */v1/show) printf '{"state":"claimed","epoch":9,"claimed_by":"%s","lease_until":"2030-01-01T00:00:00Z"}' "$FIXTURE_HOLDER" ;;
  *) printf '{}' ;;
esac
"#;

/// Resume with `body` under a configured Keeper login, and return the acknowledgement.
fn resume(fixture: &Fixture, body: &Value, claimed: &str, holder: &str) -> Value {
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

fn typed_command(fixture: &Fixture, verb: &str, mut command: Command) -> Command {
    command
        .args([verb, RUN, "--state"])
        .arg(fixture.root.path().join("state"));
    command
}

fn with_parent(fixture: &Fixture, running: bool) {
    let mut record = fixture.record();
    record["keeper_parent_principal"] = json!("fixture-parent");
    if running {
        record["status"] = json!("running");
    }
    fs::write(fixture.directory.join("record.json"), record.to_string()).unwrap();
}

fn typed_reply(mut command: Command, body: Value, cap: Duration) -> Value {
    let mut input = tempfile::tempfile().unwrap();
    writeln!(input, "{body}").unwrap();
    input.rewind().unwrap();
    command.stdin(input);
    let output =
        pg_worker_core::host_command::capture_with_stdin(&mut command, Instant::now() + cap)
            .unwrap();
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| panic!("{error}: {output:?}"))
}

#[test]
fn checkout_first_rollout_preserves_old_binary_steer_and_resume() {
    for verb in ["steer-local", "resume-local"] {
        let fixture = Fixture::new();
        let root = fixture.root.path();
        let bin = root.join("bin");
        let steering = verb == "steer-local";
        with_parent(&fixture, steering);
        write_ready_script(&bin, "curl", KEEPER);
        let keeper = scope_keeper::Keeper::serve(vec![(
            "200 OK".into(),
            json!({"state":"claimed","claimed_by":"fixture-parent"}),
        )]);
        let mut command = if let Some(old) = std::env::var_os("SCOPE_FIXTURE_OLD_SPAWND") {
            fs::remove_file(bin.join("pg-spawnd")).unwrap();
            std::os::unix::fs::symlink(&old, bin.join("pg-spawnd")).unwrap();
            fixture.command_using(old)
        } else {
            // CI without a built baseline still exercises the old adapter argv and checkout.
            fs::remove_file(bin.join("pg-spawnd")).unwrap();
            write_ready_script(&bin, "pg-spawnd", &format!("#!/bin/sh\ncase \"$1\" in verify-writer-scope) exit 72;; esac\nexec '{}' \"$@\"\n", super::binary::spawnd()));
            write_ready_script(
                &bin,
                "old-scope-adapter",
                "#!/bin/sh\nexec \"$PG_SPAWND_PYTHON\" -m plangraph.spawner.cli \"$@\"\n",
            );
            let mut command = fixture.command();
            command.env("PG_SPAWND_ADAPTER", bin.join("old-scope-adapter"));
            command
        };
        keeper.configure(&mut command, root);
        command
            .env(
                "PG_SPAWND_PYTHON",
                super::test_python::command().get_program(),
            )
            .env("FIXTURE_CALLS", root.join("calls"))
            .env("FIXTURE_CLAIMED", "demo:ADDED")
            .env("FIXTURE_HOLDER", "fixture-parent");
        let mut command = typed_command(&fixture, verb, command);
        let mut body = if steering {
            command.arg("--scope-json");
            json!({"message":"add scope"})
        } else {
            fixture.request()
        };
        body["add_items"] = json!(["demo:ADDED"]);
        body["decision"] = json!("D-1");
        let reply = typed_reply(command, body, Duration::from_secs(35));
        assert_eq!(reply["ok"], true, "{verb}: {reply}");
        let requests = keeper.server.join().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].to_ascii_lowercase().contains("demo%3aadded"));
        if steering {
            assert_eq!(reply["scope_admission"]["add_items"], json!(["demo:ADDED"]));
        } else {
            assert_eq!(
                fixture.record()["item_keys"],
                json!(["demo:FIXTURE", "demo:ADDED"])
            );
            let deadline = Instant::now() + Duration::from_secs(30);
            while !calls(&fixture).contains("/v1/release") {
                assert!(Instant::now() < deadline, "{}", calls(&fixture));
                std::thread::sleep(Duration::from_millis(50));
            }
            assert!(!calls(&fixture)
                .lines()
                .any(|row| row.contains("/v1/release") && row.contains("demo:ADDED")));
        }
    }
}

#[test]
fn native_resume_times_out_before_curl_without_projecting_the_key() {
    let fixture = Fixture::new();
    with_parent(&fixture, false);
    let prior = fixture.record();
    let root = fixture.root.path();
    let credential = root.join("stall");
    assert!(Command::new("mkfifo")
        .arg(&credential)
        .status()
        .unwrap()
        .success());
    let target = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut command = typed_command(&fixture, "resume-local", fixture.command());
    command
        .env("PG_URL", format!("http://{}", target.local_addr().unwrap()))
        .env("PG_TOKEN_FILE", credential);
    let mut body = fixture.request();
    body["add_items"] = json!(["demo:ADDED"]);
    body["decision"] = json!("D-1");
    let reply = typed_reply(command, body, Duration::from_secs(35));
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().unwrap().contains("timed out"));
    assert_eq!(fixture.record(), prior);
    target.set_nonblocking(true).unwrap();
    assert_eq!(
        target.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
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
