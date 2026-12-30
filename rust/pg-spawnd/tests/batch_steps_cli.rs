#![cfg(target_os = "linux")]
#[path = "../../test_support/cargo_manifest.rs"]
mod cargo_manifest;
#[path = "../../test_support/writer_proc.rs"]
mod writer_proc;

#[path = "common/admission_cutoff.rs"]
mod admission_cutoff;
mod batch_steps_cli_fixture;
#[path = "common/spawnd_env.rs"]
mod spawnd_env;
#[path = "batch_steps_cli_fixture/work_root.rs"]
mod work_root;

use batch_steps_cli_fixture::{Fixture, BASE, ITEMS};
use serde_json::{json, Value};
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
    args.extend(fixture.args());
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
if [ "$1" = whoami ]; then
    printf '%s\n' '{"name":"fixture-claimant","role":"spawner"}'
    exit 0
fi
if [ "$1" = release ]; then
    test -z "$B27_EXPECTED_CLAIM_RUN" || test "$PG_CLAIM_RUN_ID" = "$B27_EXPECTED_CLAIM_RUN" || exit 91
    test "$PG_EPOCH" = 7 && test "$3" = demo:ONE || exit 97
    test -e fixture-keeper-held || exit 96
    rm fixture-keeper-held
    touch fixture-keeper-released
    printf '{"key":"%s"}' "$3"
    exit 0
fi
test "$1" = claim-batch || exit 99
test -z "$B27_EXPECTED_CLAIM_RUN" || test "$PG_CLAIM_RUN_ID" = "$B27_EXPECTED_CLAIM_RUN" || exit 91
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
    printf '{"results":[{"key":"demo:ONE","epoch":7,"lease_until":"2099-01-01T00:00:00Z","run_id":"%s"}]}\n' "$PG_CLAIM_RUN_ID"
    exit 0
fi
printf '%s\n' '{"results":[{"key":"demo:ONE","error":"fixture_refused"}]}'
exit 2
"#,
    );
    write_private_executable(
        tools.join("plangraph"),
        "#!/bin/sh\nif [ \"$1 $2 $3\" = 'keeper-policy client --' ]; then shift 3; exec \"${0%/*}/pg\" \"$@\"; fi\ncat >/dev/null\nexit 0\n",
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
        "card":{"base_ref":"refs/heads/main", "lane_admitted":true,"item_keys":ITEMS,
            "push_ref":"refs/heads/lane/fixture", "batch_steps":{"batch_key":"batch-1",
                "repo":"demo/repo", "origin":origin, "base":base,
                "ci_class_command":provider,"train_join_command":provider}}})
        .to_string(),
    )
    .unwrap();

    let mut args = fixture.args();
    for (flag, value) in [
        ("--base", base),
        ("--ci-class-command", provider.display().to_string()),
        ("--train-join-command", provider.display().to_string()),
    ] {
        let pos = args.iter().position(|arg| arg == flag).unwrap();
        args[pos + 1] = value;
    }
    let daemon = spawnd_env::spawnd_binary().canonicalize().unwrap();
    let mut command = Command::new(&daemon);
    writer_proc::idle(command.env_clear())
        .env("HOME", root)
        .env("PLANGRAPH_SPAWN_STATE", root)
        .env("PLANGRAPH_HOST_NAME", "fixture")
        .env("B27_FIXTURE_DAEMON", &daemon)
        .env("PATH", &path)
        .arg("batch-steps")
        .args(&args);
    command
}

#[test]
fn native_batch_steps_refuses_legacy_target_without_configured_build_drive() {
    let fixture = Fixture::new();
    let output = real_batch_steps_command(&fixture).output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("disk_low: host fixture: missing build drives in host profile or PLANGRAPH_BUILD_MOUNTS"),
        "{output:?}"
    );
    assert!(!fixture.steps().exists());
    assert!(!fixture.root().join("repo/fixture-keeper-calls").exists());
    assert!(!fixture.request().with_file_name("worktree").exists());
    // The refused start is ended, so its record holds no room for a later one.
    let record = fixture.request().with_file_name("record.json");
    let row: serde_json::Value = serde_json::from_slice(&fs::read(record).unwrap()).unwrap();
    assert_eq!(row["status"], "refused", "{row}");
    assert_eq!(row["exit_code"], 8, "{row}");
    assert!(row["ended"].is_number(), "{row}");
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
    request["launch"] = json!({"record":request["record"], "places":1,
        "admission_until":admission_cutoff::local_cutoff(180.0)});
    request["card"]["item_keys"] = json!(["demo:ONE"]);
    request["prompt"] = json!("Fixture work\n\nPlan-Item: demo:ONE");
    let input = request.to_string();
    let launch = || {
        let mut command = Command::new(daemon);
        let mut child = writer_proc::idle(command.env_clear())
            .env("HOME", root)
            .env("B27_EXPECTED_CLAIM_RUN", "run-launch")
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
            .write_all(input.as_bytes())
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
    assert_eq!(keys[0].strip_prefix("v2-").map(str::len), Some(64));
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

/// A direct refusal ends the saved run as soon as its matching grants are returned.
#[test]
fn closing_round_refuses_old_supplied_batch_epochs_and_preserves_the_saved_grants() {
    use pg_worker_core::{executable_test_support::write_private_executable, run::chain_record};

    const REASON: &str = "batch-steps cannot resume with caller-supplied claim epochs";
    let fixture = Fixture::new();
    let root = fixture.root();
    let (mut command, mut request) = standalone_resume(&fixture);
    let epochs = json!({"demo:ONE":7,"demo:TWO":8});
    request["card"]["claim_epochs"] = epochs.clone();
    request["card"]["admission_run_id"] = json!("run-fixture");
    fs::write(fixture.request(), request.to_string()).unwrap();

    let receipt: chain_record::Receipt<chain_record::Admission> = serde_json::from_value(json!({
        "schema":1, "batch_id":"run-fixture", "writer_run_id":"run-fixture", "repository":"demo/repo",
        "time":chrono::Utc::now(), "attempt":1, "state":"admitted", "epochs":epochs,
        "items":[{"key":"demo:ONE","revision":"r1"},{"key":"demo:TWO","revision":"r2"}],
        "launch_claimed":[], "claimant":"fixture-claimant", "computer":"fixture",
        "branch":request["card"]["push_ref"], "base_commit":request["card"]["batch_steps"]["base"],
    })).unwrap();
    chain_record::write(root, &receipt).unwrap();
    write_private_executable(
        root.join("bin/pg"),
        "#!/bin/sh\ntest \"$1\" = release || exit 99\nprintf '%s %s\\n' \"$3\" \"$PG_EPOCH\" >> released\nprintf '{\"key\":\"%s\"}' \"$3\"",
    );
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(REASON),
        "{output:?}"
    );
    assert!(!root.join("repo/released").exists());
    let saved = chain_record::read::<chain_record::Admission>(root, "run-fixture")
        .unwrap()
        .unwrap();
    assert_eq!(saved, receipt);
    let record_path = fixture.request().with_file_name("record.json");
    let record = fs::read(&record_path).unwrap();
    let row: serde_json::Value = serde_json::from_slice(&record).unwrap();
    assert_eq!(row["status"], "failed", "{row}");
    assert_eq!(row["exit_code"], 2, "{row}");
    assert_eq!(row["reason"], REASON, "{row}");
    assert_eq!(row["error"], REASON, "{row}");
    assert!(row["ended"].is_number(), "{row}");
    assert!(!root.join("worktree").exists());
    assert!(!fixture.steps().exists());

    let replay = command.output().unwrap();
    assert_eq!(replay.status.code(), Some(2), "{replay:?}");
    assert!(String::from_utf8_lossy(&replay.stderr).contains(REASON));
    assert_eq!(fs::read(&record_path).unwrap(), record);
    assert!(!root.join("repo/released").exists());
}

#[test]
fn closing_round_standalone_resume_ignores_obsolete_batch_claims_input() {
    let obsolete_claims = json!([{"key":"demo:ONE","epoch":99}]);
    let (_, attempted) = standalone_claim_attempt("l1", Some(obsolete_claims));
    assert!(attempted);
}

/// A standalone resume cannot start a lease the batch watcher cannot track.
#[test]
fn standalone_resume_refuses_a_spawner_login_before_claiming() {
    let (receipt, attempted) = standalone_claim_attempt("spawner", None);
    assert!(!attempted);
    assert!(
        receipt
            .to_string()
            .contains("fresh start through the spawner"),
        "{receipt}"
    );
}

/// Observe whether a standalone resume reaches the Keeper claim endpoint for this login.
fn standalone_claim_attempt(role: &str, obsolete_claims: Option<Value>) -> (Value, bool) {
    use pg_worker_core::executable_test_support::write_private_executable;

    let fixture = Fixture::new();
    let (mut command, mut request) = standalone_resume(&fixture);
    if let Some(claims) = obsolete_claims {
        request["batch_claims"] = claims;
    }
    fs::write(fixture.request(), request.to_string()).unwrap();
    write_private_executable(
        fixture.root().join("bin/pg"),
        r#"#!/bin/sh
if [ "$1" = whoami ]; then printf '{"name":"fixture-claimant","role":"%s"}\n' "$FIXTURE_KEEPER_ROLE"; exit 0; fi
test "$1" = claim-batch || exit 99
touch claim-requested
printf '%s' '{"results":[{"key":"demo:ONE","error":"fixture_refused"},{"key":"demo:TWO","error":"fixture_refused"}]}'
exit 2
"#,
    );
    let output = command.env("FIXTURE_KEEPER_ROLE", role).output().unwrap();
    let receipt: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    assert_eq!(receipt["outcome"], "failed", "{receipt}");
    assert_eq!(receipt["step"], "claim", "{receipt}");
    let attempted = fixture.root().join("repo/claim-requested").exists();
    (receipt, attempted)
}

/// A pinned live starter owns admission. Its exit leaves the sampled admission resumable.
#[test]
fn admitted_batch_steps_resumes_before_the_first_saved_step() {
    batch_steps_under_pressure(true, true);
}

/// A deferred takeover samples CPU and returns grants even after its registration cutoff.
#[test]
fn deferred_batch_steps_takeover_checks_cpu() {
    batch_steps_under_pressure(true, false);
}

/// A deferred fresh start reports a binding refusal instead of a red CI outcome.
#[test]
fn fresh_batch_steps_reports_cpu_refusal_with_exit_two() {
    batch_steps_under_pressure(false, false);
}

/// Exercise both first activation and recovery of a saved admission on a busy host.
fn batch_steps_under_pressure(recover: bool, sampled: bool) {
    use pg_worker_core::{
        executable_test_support::write_private_executable,
        run::{chain_record, group_unix::proc_start_time},
    };
    let fixture = Fixture::new();
    let (mut command, mut request) = standalone_resume(&fixture);
    let proc = fixture.root().join("proc");
    fs::create_dir_all(proc.join("pressure")).unwrap();
    fs::write(proc.join("pressure/cpu"), "some avg60=20.00 total=1\n").unwrap();
    command.env("PLANGRAPH_PROC_ROOT", proc);
    let token = fixture.root().join("token");
    fs::write(&token, "fixture-token").unwrap();
    command
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", &token);
    write_private_executable(
        fixture.root().join("bin/pg"),
        r#"#!/bin/sh
case "$1" in
    whoami) printf '%s' '{"name":"fixture-claimant"}';;
    release)
        case "$3:$PG_EPOCH" in demo:ONE:7|demo:TWO:8) ;; *) exit 97;; esac
        printf '%s\n' "$3:$PG_EPOCH" >> "$PG_TOKEN_FILE.released"
        printf '{"key":"%s"}' "$3";;
    *) exit 99;;
esac
"#,
    );
    write_private_executable(
        fixture.root().join("bin/curl"),
        r#"#!/bin/sh
for arg do
    case "$arg" in
        key=demo:ONE) key=demo:ONE; epoch=7;;
        key=demo:TWO) key=demo:TWO; epoch=8;;
    esac
done
test -n "$key" || exit 99
printf '{"key":"%s","state":"claimed","claimed_by":"fixture-claimant","epoch":%s,"lease_until":"2099-01-01T00:00:00Z"}' "$key" "$epoch"
"#,
    );
    let path = fixture.request().with_file_name("record.json");
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for field in ["batch_steps_file", "cargo_build", "cwd"] {
        record.as_object_mut().unwrap().remove(field);
    }
    record["registration_work_deadline_ns"] = json!(if recover && !sampled {
        1
    } else {
        (admission_cutoff::local_cutoff(60.0) * 1e9) as u64
    });
    let mut child = Command::new("sh")
        .args(["-c", "read -r line || :"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let starter = child.id();
    let started = proc_start_time(Path::new("/proc"), starter).unwrap();
    for (field, value) in [
        ("registration_starter_pid", json!(starter)),
        ("registration_starter_start", json!(started)),
        ("supervisor_pid", json!(starter)),
        ("supervisor_pid_start", json!(started)),
    ] {
        if recover {
            record[field] = value;
        }
    }
    request["card"]["admission_run_id"] = json!("run-fixture");
    request["card"]["batch_id"] = json!("batch-1");
    request["state_root"] = json!(fixture.root());
    if sampled {
        request["start"] = json!(true);
    }
    request["record"] = record.clone();
    fs::write(fixture.request(), request.to_string()).unwrap();
    let receipt: chain_record::Receipt<chain_record::Admission> = serde_json::from_value(json!({
        "schema":1, "batch_id":"batch-1", "writer_run_id":"run-fixture", "repository":"demo/repo",
        "time":chrono::Utc::now(), "attempt":1, "state":"admitted",
        "items":[{"key":"demo:ONE","revision":"r1"},{"key":"demo:TWO","revision":"r2"}],
        "epochs":{"demo:ONE":7,"demo:TWO":8}, "launch_claimed":["demo:ONE","demo:TWO"],
        "claimant":"fixture-claimant", "computer":"fixture", "branch":request["card"]["push_ref"],
        "base_commit":request["card"]["batch_steps"]["base"],
    }))
    .unwrap();
    chain_record::write(fixture.root(), &receipt).unwrap();
    fs::write(&path, record.to_string()).unwrap();
    let live = command.output().unwrap();
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    let activation = if recover {
        assert_eq!(live.status.code(), Some(2), "{live:?}");
        assert!(String::from_utf8_lossy(&live.stderr).contains("writer awaits its supervisor"));
        assert!(!fixture.steps().exists());

        let status = Command::new(spawnd_env::spawnd_binary())
            .env_clear()
            .env("HOME", fixture.root())
            .env("PLANGRAPH_HOST_NAME", "fixture")
            .env("PLANGRAPH_SPAWN_STATE", fixture.root())
            .args(["status", "run-fixture"])
            .output()
            .unwrap();
        let reconciled: serde_json::Value =
            serde_json::from_slice(&status.stdout).unwrap_or_else(|_| panic!("{status:?}"));
        assert_eq!(reconciled["status"], "failed", "{reconciled}");
        assert!(reconciled["reason"]
            .as_str()
            .unwrap()
            .contains("starter exited"));

        command.output().unwrap()
    } else {
        live
    };
    if !sampled {
        assert_eq!(activation.status.code(), Some(2), "{activation:?}");
        assert!(
            String::from_utf8_lossy(&activation.stderr).contains("cpu_short:"),
            "{activation:?}"
        );
        let refused = pg_spawnd::record_file::read_json(&path).unwrap();
        assert_eq!(refused["status"], "refused", "{refused}");
        assert_eq!(refused["exit_code"], 2, "{refused}");
        assert!(!fixture.steps().exists());
        let admission =
            chain_record::read::<chain_record::Admission>(fixture.root(), "run-fixture")
                .unwrap()
                .unwrap();
        assert_eq!(admission.common.state, "released");
        let replay = Command::new(spawnd_env::spawnd_binary())
            .env_clear()
            .env("HOME", fixture.root())
            .arg("native-writer")
            .arg(fixture.request())
            .output()
            .unwrap();
        assert_eq!(replay.status.code(), Some(2), "{replay:?}");
        assert!(
            String::from_utf8_lossy(&replay.stderr).contains("cpu_short:"),
            "{replay:?}"
        );
        let releases = fs::read_to_string(token.with_extension("released"))
            .unwrap_or_else(|error| panic!("{error}: {activation:?}"));
        let mut grants: Vec<_> = releases.lines().collect();
        grants.sort_unstable();
        assert_eq!(grants, ["demo:ONE:7", "demo:TWO:8"]);
        return;
    }
    let steps: serde_json::Value = serde_json::from_slice(
        &fs::read(fixture.steps()).unwrap_or_else(|_| panic!("{activation:?}")),
    )
    .unwrap();
    assert_eq!(steps["rows"][0]["step"]["type"], "claim", "{activation:?}");
    assert_eq!(
        steps["rows"][0]["step"]["result"]["status"], "completed",
        "{steps}"
    );
    assert!(!fixture.root().join("repo/fixture-keeper-calls").exists());
    assert!(!token.with_extension("released").exists());
}

fn standalone_resume(fixture: &Fixture) -> (Command, serde_json::Value) {
    let mut command = real_batch_steps_command(fixture);
    let mount = fixture.root().join("build-mount");
    fs::create_dir(&mount).unwrap();
    command
        .env("PLANGRAPH_BUILD_MOUNTS", &mount)
        .env("PG_TEST_BUILD_MOUNT", &mount);
    let request_path = fixture.request();
    let request: serde_json::Value =
        serde_json::from_slice(&fs::read(&request_path).unwrap()).unwrap();
    let mut record = request["record"].clone();
    record["batch_steps_file"] = json!(fixture.steps());
    record["cargo_build"] = request["cargo_build"].clone();
    record["cwd"] = json!(fixture.root().join("worktree"));
    fs::write(
        request_path.with_file_name("record.json"),
        record.to_string(),
    )
    .unwrap();
    (command, request)
}

#[test]
fn killed_batch_steps_resumes_with_original_session() {
    let fixture = Fixture::new();
    fixture.interrupt("after-review");
    let saved = fs::read(fixture.steps()).unwrap();
    let prefix = fixture.rows();
    let calls = fixture.calls();
    assert_eq!(
        calls,
        ["claim", "worktree", "write", "fast_checks", "review"]
    );
    // Simulate a death after the review row was published but before its intent was cleared.
    fixture.intent(json!({"step":"review","step_index":4,"attempt":1}));
    let finished = fixture.run("accept");
    assert_eq!(finished.stdout.lines().next(), Some("fixture launch began"));
    assert_eq!(finished.stdout.lines().last(), Some("fixture launch ended"));
    let expected = json!({"batch_key":"batch-1", "steps":fixture.steps(),
        "outcome":"joined", "train":"fixture-train", "manifest":"fixture-manifest"});
    finished.receipt(0, expected.clone());
    assert_eq!(&fixture.rows()[..prefix.len()], prefix);
    let resumed = fs::read(fixture.steps()).unwrap();
    let saved_rows = saved.strip_suffix(b"\n  ]\n}").unwrap();
    assert_eq!(
        resumed.strip_prefix(saved_rows).unwrap().first(),
        Some(&b',')
    );
    assert_eq!(
        &fixture.calls()[calls.len()..],
        [
            "fix",
            "fast_checks",
            "review",
            "push",
            "ci_class",
            "train_join"
        ]
    );
    let joined = fixture.rows();
    fixture.run("accept").receipt(0, expected);
    assert_eq!(fixture.rows(), joined);
    assert_eq!(fixture.calls().len(), 11);
}

#[test]
fn batch_steps_refuses_mismatched_or_uncertain_resume() {
    let fixture = Fixture::new();
    fixture.interrupt("after-review");
    let rows = fixture.rows();
    let calls = fixture.calls();
    let mut wrong_base = fixture.args();
    let base = wrong_base.iter_mut().find(|arg| *arg == BASE).unwrap();
    *base = "f".repeat(40);
    fixture.run_args("accept", &wrong_base).refusal("base");
    let mut wrong_request = fixture.args();
    let request = wrong_request
        .iter_mut()
        .find(|arg| Path::new(arg.as_str()) == fixture.request())
        .unwrap();
    *request = fixture
        .root()
        .join("other/native-request.json")
        .to_str()
        .unwrap()
        .into();
    fixture
        .run_args("accept", &wrong_request)
        .refusal("request");
    fs::write(fixture.brief(), "edited\n").unwrap();
    fixture.run("accept").refusal("brief");
    fs::write(fixture.brief(), "fixture prompt\n").unwrap();
    fixture.intent(json!({"step":"fix","step_index":5,"attempt":1}));
    fixture.run("accept").refusal("uncertain");
    assert_eq!(fixture.rows(), rows);
    assert_eq!(fixture.calls(), calls);
    assert!(fixture.root().join("calls").is_file());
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
        .refusal("--train-join-command is required");
    let mut args = fixture.args();
    *args.last_mut().unwrap() = "relative".into();
    fixture.run_args("accept", &args).refusal("absolute");
    let mut args = fixture.args();
    *args.last_mut().unwrap() = fixture
        .root()
        .join("missing-provider")
        .to_str()
        .unwrap()
        .into();
    fixture.run_args("accept", &args).refusal("provider");
    assert!(fixture.calls().is_empty());
    assert!(!fixture.steps().exists());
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
    assert_eq!(fixture.run("accept").json()["outcome"], "joined");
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
    release) test "$PG_EPOCH" = 7 && test "$3" = demo:ONE || exit 94; printf '{"key":"%s"}' "$3";;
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
        "record": request["record"], "places": 1, "cargo_build": request["cargo_build"],
        "admission_until":admission_cutoff::local_cutoff(180.0)
    });
    request["prompt"] = json!("Fixture work\n\nPlan item: demo:ONE");
    let snapshot = json!({"items":[json!({
        "key":"demo:ONE", "state":"claimed", "epoch":7, "claimed_by":"fixture-claimant",
        "lease_until":"2099-01-01T00:00:00Z", "updated_at":"2026-12-26T11:20:30Z"
    })]});
    let command = || {
        let mut command = Command::new(daemon_setup.get_program());
        writer_proc::idle(command.env_clear())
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
    let register = |mut command: Command| {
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
    let output = register(command());
    assert!(output.status.success(), "{output:?}");
    let registration: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(registration["registration"][1], true);

    let run = state.join("runs/run-explicit");
    let path = run.join("record.json");
    if retire {
        let mut row = registration["registration"][0].clone();
        row["registration_deadline"] = json!(0);
        pg_worker_core::run::lifecycle::publish(&state, &path, &row).unwrap();
        let retry = register(command());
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
        let row: Value = serde_json::from_slice(&before).unwrap();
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
