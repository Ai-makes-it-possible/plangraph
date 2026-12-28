#![cfg(target_os = "linux")]

#[path = "common/admission_cutoff.rs"]
mod admission_cutoff;
mod batch_steps_cli_fixture;
#[path = "batch_steps_cli_fixture/checkpoints.rs"]
mod checkpoints;
#[path = "batch_steps_cli_fixture/landing_restart.rs"]
mod landing_restart;
#[path = "common/spawnd_env.rs"]
mod spawnd_env;
#[path = "../../test_support/spawnd_socket.rs"]
mod spawnd_socket;
#[path = "../../test_support/python.rs"]
mod test_python;
#[path = "batch_steps_cli_fixture/work_root.rs"]
mod work_root;

use admission_cutoff::local_cutoff;
use batch_steps_cli_fixture::{Fixture, BASE, ITEMS};
use checkpoints::standalone_resume;
use serde_json::json;
use std::{fs, os::unix::fs::symlink, path::Path, process::Command};

#[test]
#[ignore = "invoked by the launcher fixture"]
fn offline_batch_steps_stub() {
    batch_steps_cli_fixture::stub();
}

#[test]
/// Exercise feeder holds through the test runner's daemon binary.
fn native_batch_steps_registers_and_honors_the_feeder_hold() {
    let fixture = Fixture::new();
    let home = fixture.root().join("home");
    let marker = home.join(".config/plangraph/feeder.off");
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    let command = |args: &[String]| {
        Command::new(spawnd_env::spawnd_binary())
            .env_clear()
            .env("HOME", &home)
            .args(args)
            .output()
            .unwrap()
    };
    let help = command(&["--help".into()]);
    assert_eq!(help.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&help.stdout).contains("|batch-steps|"));
    let help = command(&["batch-steps".into(), "--help".into()]);
    assert_eq!(help.status.code(), Some(0), "{help:?}");
    assert!(String::from_utf8_lossy(&help.stdout).contains("batch-steps --repo DIR"));

    let mut args = vec!["batch-steps".into()];
    args.extend(fixture.single_item_args());
    let refused = |reason: &str| {
        let output = command(&args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{output:?}"
        );
    };
    fs::write(&marker, "").unwrap();
    refused("feeder.off holds batch launch");
    fs::remove_file(&marker).unwrap();
    symlink(home.join("missing"), &marker).unwrap();
    let request = fs::read(fixture.request()).unwrap();
    fs::remove_file(fixture.request()).unwrap();
    refused("feeder.off holds batch launch");
    fs::write(fixture.request(), request).unwrap();
    fs::remove_file(marker).unwrap();
    refused("request is outside the configured native run directory");
    assert!(fixture.calls().is_empty());
    assert!(!fixture.steps().exists());
    assert!(!fixture
        .steps()
        .with_file_name("batch-steps-inputs.json")
        .exists());
}

/// Prepare the real daemon command and the isolated Git and Keeper fixtures it uses.
fn real_batch_steps_command(fixture: &Fixture) -> Command {
    use pg_worker_core::{
        cargo_build_target::Placement, executable_test_support::write_private_executable,
        git_test_support,
    };
    let root = fixture.root();
    let repo = root.join("repo");
    let git = |argv: &[&str]| {
        let output = git_test_support::command(&repo)
            .args(argv)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    git(&["commit", "--allow-empty", "-qm", "fixture"]);
    let base = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/main", &base]);
    let origin = "https://example.invalid/demo/repo.git";
    git(&["remote", "add", "origin", origin]);

    let tools = root.join("bin");
    fs::create_dir(&tools).unwrap();
    let path = format!("{}:/usr/bin:/bin", tools.display());
    write_private_executable(
        tools.join("pg"),
        r#"#!/bin/sh
cd "$B27_FIXTURE_REPO" || exit 94
if [ "$1" = whoami ]; then printf '%s\n' '{"name":"fixture-claimant"}'; exit 0; fi
if [ "$1" = release ]; then
    test "$PG_EPOCH" = 7 && test "$3" = demo:ONE || exit 97
    test -e fixture-keeper-held || exit 96
    rm fixture-keeper-held
    touch fixture-keeper-released
    printf '{}'
    exit 0
fi
test "$1" = claim-batch || exit 99
first=
test -e "$(pwd)/fixture-keeper-calls" || first=1
printf '%s\n' "$PG_IDEMPOTENCY_KEY" >> "$(pwd)/fixture-keeper-calls"
if [ "$first" = 1 ]; then
    test "$(readlink -f "/proc/$PPID/exe")" = "$B27_FIXTURE_DAEMON" || exit 98
    touch fixture-keeper-held
    kill -KILL "$PPID"
    exit 99
fi
if [ -e fixture-keeper-held ]; then
    test "$PG_IDEMPOTENCY_KEY" = "$(head -1 fixture-keeper-calls)" || exit 95
    printf '%s\n' '{"results":[{"key":"demo:ONE","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}'
    exit 0
fi
printf '%s\n' '{"results":[{"key":"demo:ONE","error":"fixture_refused"}]}'
exit 2
"#,
    );
    write_private_executable(
        tools.join("plangraph"),
        "#!/bin/sh\ncat >/dev/null\nexit 0\n",
    );
    let provider = tools.join("provider");
    write_private_executable(&provider, "#!/bin/sh\ntouch provider-called\nexit 99\n");
    let record_path = fixture.request().with_file_name("record.json");
    let record = json!({"run_id":"run-fixture", "run_kind":"native-codex", "host":"fixture",
        "status":"running", "repo":repo, "role":"implement", "started":1, "tool_path":path, "base_ref":"refs/heads/main"});
    let placement = root.join("cargo");
    fs::create_dir(&placement).unwrap();
    fs::write(&record_path, record.to_string()).unwrap();
    fs::write(
        fixture.request(),
        json!({"record_path":record_path, "record":record,
        "prompt":"fixture prompt\n", "cargo_build":Placement::legacy(placement),
        "card":{"base_ref":"refs/heads/main", "lane_admitted":true,"item_keys":[ITEMS[0]],
            "push_ref":"refs/heads/lane/fixture", "batch_steps":{"batch_key":"batch-1",
                "repo":"demo/repo", "origin":origin, "base":base}}})
        .to_string(),
    )
    .unwrap();

    let mut args = fixture.single_item_args();
    let pos = args.iter().position(|arg| arg == "--base").unwrap();
    args[pos + 1] = base;
    let daemon = spawnd_env::spawnd_binary().canonicalize().unwrap();
    let mut command = Command::new(&daemon);
    command
        .env_clear()
        .env("HOME", root)
        .env("PLANGRAPH_SPAWN_STATE", root)
        .env("PLANGRAPH_HOST_NAME", "fixture")
        .env("B27_FIXTURE_DAEMON", &daemon)
        .env("PATH", &path)
        .arg("batch-steps")
        .args(&args);
    command
}

/// Bind the real command fixture to the receipt that the launcher normally publishes.
fn bind_fixture_admission(fixture: &Fixture) -> serde_json::Value {
    use pg_worker_core::run::chain_record::{self, Admission, Receipt};

    let mut request: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.request()).unwrap()).unwrap();
    request["card"]["admission_run_id"] = json!("run-fixture");
    request["state_root"] = json!(fixture.root());
    let admission: Receipt<Admission> = serde_json::from_value(json!({
        "schema":1, "batch_id":"run-fixture", "writer_run_id":"run-fixture", "repository":"demo/repo",
        "time":chrono::Utc::now(), "attempt":1, "state":"admitted", "epochs":{"demo:ONE":7},
        "items":[{"key":"demo:ONE","revision":"r1"}], "launch_claimed":["demo:ONE"],
        "claimant":"fixture-claimant", "computer":"fixture", "branch":request["card"]["push_ref"],
        "base_commit":request["card"]["batch_steps"]["base"],
    })).unwrap();
    chain_record::write(fixture.root(), &admission).unwrap();
    fs::write(fixture.request(), request.to_string()).unwrap();
    request
}

/// Build the supervisor command with the same host and tool environment as the direct command.
fn registered_batch_steps_command(direct: &Command, fixture: &Fixture) -> Command {
    let mut registered = Command::new(direct.get_program());
    registered
        .env_clear()
        .envs(
            direct
                .get_envs()
                .filter_map(|(key, value)| Some((key, value?))),
        )
        .arg("native-writer")
        .arg(fixture.request());
    registered
}

#[test]
/// A fresh direct invocation ends under its own run ID before taking a step.
fn fresh_direct_batch_is_refused_and_ended() {
    for bind_admission in [false, true] {
        let fixture = Fixture::new();
        let mut command = real_batch_steps_command(&fixture);
        if bind_admission {
            bind_fixture_admission(&fixture);
        }
        let mount = fixture.root().join("build-mount");
        fs::create_dir(&mount).unwrap();
        let output = command
            .env("PLANGRAPH_BUILD_MOUNTS", &mount)
            .env("PG_TEST_BUILD_MOUNT", &mount)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("launcher admission missing"));
        let record = fixture.request().with_file_name("record.json");
        let row = pg_spawnd::record_file::read_json(&record).unwrap();
        assert_eq!(row["run_id"], "run-fixture", "{row}");
        assert_eq!(row["status"], "refused", "{row}");
        assert_eq!(row["exit_code"], 5, "{row}");
        assert_eq!(row["reason"], "launcher admission missing", "{row}");
        assert!(row["ended"].is_number(), "{row}");
        assert!(!fixture.steps().exists());
        assert!(!fixture.root().join("repo/fixture-keeper-calls").exists());
        assert!(!fixture.request().with_file_name("worktree").exists());
    }
}

/// A missing build drive is a terminal refusal and does not retain a drive reservation.
#[test]
fn native_batch_steps_refuses_legacy_target_without_configured_build_drive() {
    use pg_worker_core::run::record::counts_against_writer_cap;

    let fixture = Fixture::new();
    let mut command = real_batch_steps_command(&fixture);
    let path = fixture.request().with_file_name("record.json");
    let before = pg_spawnd::record_file::read_json(&path).unwrap();
    assert!(counts_against_writer_cap(&before), "{before}");
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains(
        "disk_low: host fixture: missing build drives in host profile or PLANGRAPH_BUILD_MOUNTS"
    ));
    let row = pg_spawnd::record_file::read_json(&path).unwrap();
    assert_eq!(row["status"], "refused", "{row}");
    assert_eq!(row["exit_code"], 8, "{row}");
    assert!(row["ended"].is_number(), "{row}");
    assert!(!counts_against_writer_cap(&row), "{row}");
    assert!(row["cargo_build"].is_null(), "{row}");
    assert!(!fixture.steps().exists());
    assert!(!fixture.root().join("repo/fixture-keeper-calls").exists());
    assert!(!fixture.request().with_file_name("worktree").exists());
}

#[test]
/// An interrupted claim repeats its request key at the launcher boundary.
fn native_batch_steps_resumes_interrupted_claim_through_real_entry() {
    use std::io::Write as _;
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;

    let fixture = Fixture::new();
    let root = fixture.root();
    let repo = root.join("repo");
    let steps = real_batch_steps_command(&fixture);
    let daemon = steps.get_program();
    let mut request: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.request()).unwrap()).unwrap();
    request["card"]["repo"] = json!(repo);
    request["card"]["batch_id"] = json!("pick-fixture");
    request["record"]["run_id"] = json!("run-launch");
    request["launch"] = json!({"record":request["record"], "places":1});
    request["card"]["item_keys"] = json!(["demo:ONE"]);
    request["prompt"] = json!("Fixture work\n\nPlan-Item: demo:ONE");
    let launch = || {
        let mut request = request.clone();
        request["launch"]["admission_until"] = json!(local_cutoff(180.0));
        let mut child = Command::new(daemon)
            .env_clear()
            .env("HOME", root)
            .env("B27_FIXTURE_DAEMON", daemon)
            .env("B27_FIXTURE_REPO", &repo)
            .env("PLANGRAPH_HOST_NAME", "fixture")
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", root.join("bin").display()),
            )
            .args(["lane-admit", "--state"])
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(request.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };

    let interrupted = launch();
    assert_eq!(
        interrupted.status.signal(),
        Some(libc::SIGKILL),
        "{interrupted:?}"
    );
    assert!(!fixture.steps().exists());
    assert!(fixture.rows().is_empty());
    assert!(repo.join("fixture-keeper-held").exists());
    let result = launch();
    assert!(!repo.join("fixture-keeper-held").exists());
    assert!(repo.join("fixture-keeper-released").exists());
    assert!(!result.status.success(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("fixture_refused"),
        "{result:?}"
    );
    let after_refusal = launch();
    assert!(!after_refusal.status.success(), "{after_refusal:?}");
    assert!(String::from_utf8_lossy(&after_refusal.stderr).contains("fixture_refused"));
    let calls = fs::read_to_string(repo.join("fixture-keeper-calls")).unwrap();
    let keys: Vec<_> = calls.lines().collect();
    assert_eq!(keys.len(), 4);
    assert_eq!(keys[0].len(), 64);
    assert_eq!(keys[0], keys[1]);
    assert_ne!(keys[1], keys[2]);
    assert_ne!(keys[2], keys[3]);
    assert!(fixture.rows().is_empty());
    assert!(!repo.join("provider-called").exists());
    assert!(!fixture.request().with_file_name("worktree").exists());
}

#[test]
fn native_batch_steps_requires_a_launcher_admission_before_writing() {
    let fixture = Fixture::new();
    let mount = fixture.root().join("build-mount");
    fs::create_dir(&mount).unwrap();
    let output = real_batch_steps_command(&fixture)
        .env("PLANGRAPH_BUILD_MOUNTS", &mount)
        .env("PG_TEST_BUILD_MOUNT", &mount)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("launcher admission missing"));
    assert!(!fixture.root().join("repo/fixture-keeper-calls").exists());
    assert!(fixture.rows().is_empty());
}

/// The direct command cannot run steps while the registration belongs to its starter.
#[test]
fn direct_batch_steps_refuses_pending_supervisor_handoff() {
    let fixture = Fixture::new();
    let mut command = real_batch_steps_command(&fixture);
    let path = fixture.request().with_file_name("record.json");
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record["registration_starter_pid"] = json!(1);
    record["supervisor_pid"] = json!(1);
    fs::write(&path, record.to_string()).unwrap();

    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("writer awaits its supervisor"));
    assert!(fixture.rows().is_empty());
    assert!(!fixture.steps().exists());
    assert_eq!(pg_spawnd::record_file::read_json(&path).unwrap(), record);
}

#[test]
fn batch_steps_checks_the_cli_before_starting_actions() {
    let fixture = Fixture::new();
    let help = fixture.run_args("accept", &["--help".into()]);
    assert_eq!(help.code, Some(0));
    assert!(
        help.stdout.contains("pg-spawnd batch-steps --repo DIR"),
        "{}",
        help.stdout
    );
    let mut args = fixture.args();
    args.extend(["--base".into(), BASE.into()]);
    fixture
        .run_args("accept", &args)
        .refusal("--base given twice");
    let mut args = fixture.args();
    args.extend(["--item".into(), ITEMS[0].into()]);
    fixture.run_args("accept", &args).refusal("duplicate item");
    let mut args = fixture.args();
    args.truncate(args.len() - 2);
    fixture
        .run_args("accept", &args)
        .refusal("--request is required");
    let mut args = fixture.args();
    *args.last_mut().unwrap() = "relative".into();
    fixture.run_args("accept", &args).refusal("absolute");
    for obsolete in ["--ci-class-command", "--train-join-command"] {
        let mut args = fixture.args();
        args.extend([obsolete.into(), "/fixture/program".into()]);
        fixture.run_args("accept", &args).refusal("unknown option");
    }
    assert!(fixture.calls().is_empty());
    assert!(!fixture.steps().exists());
}

#[test]
fn no_outside_program_is_asked_for() {
    let fixture = Fixture::new();
    let finished = fixture.run("accept");
    assert_eq!(finished.code, Some(0), "{finished:?}");
    assert_eq!(finished.json()["outcome"], "queued");
}

/// A terminal replay stays readable without the former CI and train executables.
#[test]
fn terminal_replay_tolerates_a_decommissioned_provider() {
    let fixture = Fixture::new();
    let first = fixture.run("accept");
    assert_eq!(first.code, Some(0), "{first:?}");
    let calls = fixture.calls();
    fixture.run("accept").receipt(0, first.json());
    assert_eq!(fixture.calls(), calls);
}

#[test]
fn batch_steps_restores_round_cap_and_terminal_outcome() {
    let fixture = Fixture::new();
    fixture.interrupt("after-review");
    let expected = json!({"batch_key":"batch-1", "steps":fixture.steps(),
        "outcome":"fix_rounds_exhausted", "rounds":7});
    fixture.run("reject").receipt(5, expected.clone());
    let calls = fixture.calls();
    assert_eq!(calls.iter().filter(|step| *step == "review").count(), 8);
    assert_eq!(calls.iter().filter(|step| *step == "fix").count(), 7);
    fixture.run("accept").receipt(5, expected);
    assert_eq!(fixture.calls(), calls);
}

#[test]
fn batch_steps_reports_typed_failure_and_refuses_an_unsaved_attempt() {
    let fixture = Fixture::new();
    fixture.run("failed").receipt(
        4,
        json!({"batch_key":"batch-1", "steps":fixture.steps(),
        "outcome":"failed", "step":"write", "step_index":2, "reason":"fixture write failed"}),
    );
    let fixture = Fixture::new();
    let failure = fixture.run("fail-intent");
    assert_eq!(failure.code, Some(6), "{failure:?}");
    let receipt = failure.json();
    assert_eq!(receipt["outcome"], "not_saved");
    assert_eq!(receipt["step_index"], 1);
    assert!(receipt["reason"].as_str().unwrap().contains("intent"));
    assert_eq!(fixture.calls(), ["claim"]);
    assert_eq!(fixture.rows().len(), 1);
}

#[test]
fn batch_steps_refuses_a_corrupt_or_missing_bound_prefix_and_active_owner() {
    let fixture = Fixture::new();
    let guard = fixture.lock();
    fixture.run("accept").refusal("supervisor");
    assert!(fixture.calls().is_empty());
    drop(guard);
    fixture.interrupt("after-review");
    let calls = fixture.calls();
    fs::write(fixture.steps(), b"{").unwrap();
    fixture.run("accept").refusal("steps file");
    fs::remove_file(fixture.steps()).unwrap();
    fixture.run("accept").refusal("bound steps file is missing");
    assert_eq!(fixture.calls(), calls);
}

#[test]
fn batch_steps_refuses_an_edited_valid_checkpoint() {
    let fixture = Fixture::new();
    fixture.interrupt("after-review");
    let calls = fixture.calls();
    let saved = fs::read(fixture.steps()).unwrap();
    let mut edited: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    edited["rows"][0]["stage"]["started_at_ms"] = json!(0);
    let edited = serde_json::to_vec_pretty(&edited).unwrap();
    assert_ne!(saved, edited);
    let steps: pg_worker_core::batch_steps::BatchSteps = serde_json::from_slice(&edited).unwrap();
    steps.validate().unwrap();
    fs::write(fixture.steps(), &edited).unwrap();

    fixture.run("accept").refusal("steps file digest");
    assert_eq!(fixture.calls(), calls);
    assert_eq!(fs::read(fixture.steps()).unwrap(), edited);
    fs::write(fixture.steps(), saved).unwrap();
    assert_eq!(fixture.run("accept").json()["outcome"], "queued");
}

#[test]
fn a_restart_during_checkpoint_publication_recovers_the_saved_step() {
    let fixture = Fixture::new();
    fixture.interrupt("after-review");
    let calls = fixture.calls();
    let steps = fixture.steps();
    let staged = steps.with_file_name("batch-steps-next.json");
    fs::rename(steps, &staged).unwrap();
    fixture.intent(json!({"step":"review","step_index":4,"attempt":1}));

    assert_eq!(fixture.run("accept").code, Some(0));
    assert_eq!(&fixture.calls()[..calls.len()], calls);
    assert_eq!(
        fixture
            .calls()
            .iter()
            .filter(|call| *call == "write")
            .count(),
        1
    );
    assert!(!staged.exists());
}

#[test]
fn batch_steps_refuses_oversized_saved_records() {
    let padding = vec![b' '; pg_spawnd::record_file::MAX_RECORD_BYTES as usize];
    for name in [
        "steps.json",
        "batch-steps-inputs.json",
        "batch-steps-intent.json",
    ] {
        let fixture = Fixture::new();
        fixture.interrupt("after-review");
        fixture.intent(json!({"step":"review","step_index":4,"attempt":1}));
        let calls = fixture.calls();
        let path = fixture.steps().with_file_name(name);
        let mut bytes = fs::read(&path).unwrap();
        bytes.extend_from_slice(&padding);
        fs::write(path, bytes).unwrap();

        fixture.run("accept").refusal("record size limit");
        assert_eq!(fixture.calls(), calls, "{name}");
    }
}

#[test]
fn native_writer_with_an_explicit_state_reaches_the_first_batch_step() {
    explicit_state_writer_reaches_claim(None, false);
}

#[test]
fn closing_round_empty_epochs_reach_the_batch_claim_step() {
    for epochs in [serde_json::Value::Null, json!({})] {
        explicit_state_writer_reaches_claim(Some(epochs), false);
    }
}

#[test]
fn closing_round_late_child_preserves_the_registration_retirement() {
    explicit_state_writer_reaches_claim(None, true);
}

fn explicit_state_writer_reaches_claim(epochs: Option<serde_json::Value>, retire: bool) {
    use pg_worker_core::executable_test_support::write_private_executable;
    use serde_json::Value;
    use std::{io::Write, process::Stdio};

    let fixture = Fixture::new();
    let root = fixture.root();
    let state = root.join("explicit-state");
    let daemon_setup = real_batch_steps_command(&fixture);
    let repo = root.join("repo");
    let mount = root.join("build-mount");
    fs::create_dir(&mount).unwrap();
    let token = root.join("token");
    fs::write(&token, "fixture-token").unwrap();
    write_private_executable(
        root.join("bin/curl"),
        r#"#!/bin/sh
for arg do
    case "$arg" in
        key=*) key=${arg#key=};;
    esac
done
case "$arg" in
    */v1/snapshot) printf '%s' "$FIXTURE_SNAPSHOT";;
    */v1/show)
        if [ "${PLANGRAPH_SPAWN_STATE:-}" = "$FIXTURE_STATE" ]; then
            printf '%s\n' "$key" >> "$FIXTURE_REPO/first-step"
            exit 93
        fi
        printf '%s' '{"work_exists":{"lanes":[]}}';;
    *) exit 92;;
esac
"#,
    );
    write_private_executable(
        root.join("bin/pg"),
        r#"#!/bin/sh
case "$1" in
    whoami) printf '%s' '{"name":"fixture-claimant"}';;
    claim-batch) printf '%s' '{"results":[{"key":"demo:ONE","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}';;
    release) test "$PG_EPOCH" = 7 && test "$3" = demo:ONE || exit 94; printf '{}';;
    *) exit 92;;
esac
"#,
    );
    let mut request: Value = serde_json::from_slice(&fs::read(fixture.request()).unwrap()).unwrap();
    request["card"]["repo"] = json!(repo);
    request["card"]["item_keys"] = json!(["demo:ONE"]);
    if let Some(epochs) = epochs {
        request["card"]["claim_epochs"] = epochs;
    }
    request["record"]["run_id"] = json!("run-explicit");
    request["launch"] = json!({
        "record": request["record"], "places": 1, "cargo_build": request["cargo_build"]
    });
    request["prompt"] = json!("Fixture work\n\nPlan item: demo:ONE");
    let snapshot = json!({"items":[json!({
        "key":"demo:ONE", "state":"claimed", "epoch":7, "claimed_by":"fixture-claimant",
        "lease_until":"2099-01-01T00:00:00Z", "updated_at":"2026-12-26T11:20:30Z"
    })]});
    let command = || {
        let mut command = Command::new(daemon_setup.get_program());
        command
            .env_clear()
            .env("HOME", root)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", root.join("bin").display()),
            )
            .env("PLANGRAPH_HOST_NAME", "fixture")
            .env("PLANGRAPH_BUILD_MOUNTS", &mount)
            .env("PG_TEST_BUILD_MOUNT", &mount)
            .env("PG_URL", "http://127.0.0.1")
            .env("PG_TOKEN_FILE", &token)
            .env("FIXTURE_SNAPSHOT", snapshot.to_string())
            .env("FIXTURE_REPO", &repo)
            .env("FIXTURE_STATE", &state);
        command
    };
    let register = |mut command: Command, cutoff| {
        let mut request = request.clone();
        request["launch"]["admission_until"] = json!(cutoff);
        let mut launch = command
            .args(["lane-admit", "--state"])
            .arg(&state)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        launch
            .stdin
            .take()
            .unwrap()
            .write_all(request.to_string().as_bytes())
            .unwrap();
        launch.wait_with_output().unwrap()
    };
    let output = register(command(), local_cutoff(-1.0));
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("writer admission timed out"));
    assert!(!state.join("runs/run-explicit").exists());

    let output = register(command(), local_cutoff(180.0));
    assert!(output.status.success(), "{output:?}");
    let registration: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(registration["registration"][1], true);

    let run = state.join("runs/run-explicit");
    let path = run.join("record.json");
    if retire {
        let mut row = registration["registration"][0].clone();
        row["registration_deadline"] = json!(0);
        pg_worker_core::run::lifecycle::publish(&state, &path, &row).unwrap();
        let retry = register(command(), local_cutoff(180.0));
        assert!(!retry.status.success(), "{retry:?}");
        assert!(
            String::from_utf8_lossy(&retry.stderr).contains("run id already exists"),
            "{retry:?}"
        );
    }
    let before = fs::read(&path).unwrap();
    let output = command()
        .arg("native-writer")
        .arg(run.join("native-request.json"))
        .output()
        .unwrap();
    if retire {
        let status = command()
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .args(["status", "run-explicit"])
            .output()
            .unwrap();
        assert_eq!(status.status.code(), Some(6), "{status:?}");
        let row: Value = serde_json::from_slice(&status.stdout).unwrap();
        assert_eq!(row["status"], "failed", "{row}");
        assert_eq!(row["run_id"], "run-explicit", "{row}");
        let reason = row["reason"].as_str().unwrap();
        assert!(reason.contains("expired or its starter exited"), "{row}");
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{output:?}"
        );
        assert_eq!(fs::read(path).unwrap(), before);
        assert!(!run.join("batch-steps.json").exists());
        assert!(!repo.join("first-step").exists());
        return;
    }
    let receipt: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    assert_eq!(receipt["step"], "claim");
    assert_eq!(receipt["step_index"], 0);
    let trace = fs::read_to_string(repo.join("first-step")).unwrap_or_default();
    assert_eq!(trace.lines().next(), Some("demo:ONE"), "{output:?}");
    assert!(
        !output.status.success(),
        "fixture should stop in its first claim check"
    );
}

#[test]
fn an_old_steps_file_is_refused_with_its_reason() {
    let fixture = Fixture::new();
    for rows in ["[]", r#"[{"step":{"type":"train_join"}}]"#] {
        fs::write(fixture.steps(), format!(r#"{{"version":1,"rows":{rows}}}"#)).unwrap();
        fixture.run("accept").refusal("unsupported batch steps version 1 (expected 2); the old train format cannot be resumed");
    }
    assert!(fixture.calls().is_empty());
}

#[test]
fn a_registered_batch_does_not_use_the_feeder_hold() {
    let fixture = Fixture::new();
    let command = real_batch_steps_command(&fixture);
    let root = fixture.root();
    let marker = root.join(".config/plangraph/feeder.off");
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    fs::write(marker, "").unwrap();
    let mut request: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.request()).unwrap()).unwrap();
    request["card"]["admission_run_id"] = json!("run-fixture");
    request["state_root"] = json!(root);
    fs::write(fixture.request(), serde_json::to_vec(&request).unwrap()).unwrap();

    let output = registered_batch_steps_command(&command, &fixture)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("launcher admission missing"), "{error}");
    assert!(!error.contains("feeder.off"));
}
