use super::{binary, local_lane_environment, test_python};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

/// Supply a pinned checkout and an isolated Keeper that grants the requested fixture item.
fn keeper_batch(state: &Path, repo: &Path) -> Value {
    use pg_worker_core::{executable_test_support::write_private_executable, git_test_support};
    let origin = "https://github.com/example/repo.git";
    assert!(git_test_support::command(repo)
        .args(["remote", "add", "origin", origin])
        .status()
        .unwrap()
        .success());
    let base = git_test_support::command(repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let base = std::str::from_utf8(&base.stdout).unwrap().trim();
    std::fs::write(state.join("token"), "fixture-token").unwrap();
    write_private_executable(
        state.join("pg"),
        r#"#!/bin/sh
case "$1" in
whoami) printf '%s' '{"name":"fixture"}';;
claim-batch) printf '{"results":[{"key":"%s","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}' "$FIXTURE_ITEM";;
release) printf '{}';;
*) exit 99;;
esac
"#,
    );
    write_private_executable(
        state.join("curl"),
        r#"#!/bin/sh
for arg do target=$arg; done
case "$target" in
*/show) printf '%s' '{"work_exists":{"lanes":[]}}';;
*/snapshot) printf '{"items":[{"key":"%s","state":"claimed","claimed_by":"fixture","epoch":7,"lease_until":"2099-01-01T00:00:00Z","updated_at":"r1"}]}' "$FIXTURE_ITEM";;
*) exit 99;;
esac
"#,
    );
    json!({"repo":"example/repo","base":base,"origin":origin})
}

/// Route every claim and lane read to the test double.
fn keeper_environment(command: &mut Command, state: &Path, item: &str) {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let paths =
        std::env::join_paths(std::iter::once(state.to_owned()).chain(std::env::split_paths(&path)))
            .unwrap();
    command
        .env("PATH", paths)
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", state.join("token"))
        .env("FIXTURE_ITEM", item);
}

/// An existing Python holder and the Rust admission subprocess serialize on the same inode.
#[test]
fn registration_waits_for_the_python_admission_lock() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let state = tempfile::tempdir().unwrap();
    let mut lock = test_python::command()
        .env("PYTHONPATH", root.join("src"))
        .arg("-c")
        .arg(
            r#"
import pathlib, sys
from plangraph.spawner.notify import inbox_lock
with inbox_lock(pathlib.Path(sys.argv[1]) / 'native-writer-admission'):
    print('locked', flush=True)
    sys.stdin.read()
"#,
        )
        .arg(state.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(lock.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready.trim(), "locked");
    let repo = pg_worker_core::git_test_support::main_checkout();
    let batch = keeper_batch(state.path(), repo.path());
    let mut command = Command::new(binary::spawnd());
    local_lane_environment(&mut command);
    keeper_environment(&mut command, state.path(), "demo:ONE");
    let mut admission = command
        .current_dir(repo.path())
        .args(["lane-admit", "--state"])
        .arg(state.path())
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(
        admission.stdin.take().unwrap(),
        "{}",
        json!({"card":{"repo":repo.path(),"push_ref":"refs/heads/lane/locked","batch_steps":batch},
            "prompt":"Plan item: demo:ONE","launch":{"record":{"run_id":"run-locked"},"places":0}})
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let while_locked = admission.try_wait().unwrap();
    drop(lock.stdin.take());
    assert!(lock.wait().unwrap().success());
    let refused = admission.wait_with_output().unwrap();
    assert!(while_locked.is_none(), "{refused:?}");
    assert_eq!(refused.status.code(), Some(3));
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .lines()
            .last()
            .unwrap()
            .starts_with("no_writer_place:"),
        "{refused:?}"
    );
}

/// Invalid options never create the shared lock, even with an empty place budget.
#[test]
fn invalid_registration_does_not_touch_state() {
    let state = tempfile::tempdir().unwrap();
    let mut admission = Command::new(binary::spawnd())
        .args(["lane-admit", "--state"])
        .arg(state.path())
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(
        admission.stdin.take().unwrap(),
        "{}",
        json!({"card":{"push_ref":"main","batch_steps":{}},"prompt":"","launch":{"record":{},"places":0}})
    )
    .unwrap();
    let output = admission.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("push_ref must name refs/heads/"));
    assert_eq!(std::fs::read_dir(state.path()).unwrap().count(), 0);
}

/// A wedged Git child cannot hold a batch registration past its remaining caller budget.
#[test]
fn batch_registration_times_out_a_hanging_git_read() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    pg_worker_core::executable_test_support::write_ready_script(
        state.path(),
        "git",
        r#"#!/bin/sh
for arg do
    if [ "$arg" = symbolic-ref ]; then
        touch "$FIXTURE_ENTERED"
        exec sleep 90
    fi
done
exec "$FIXTURE_GIT" "$@"
"#,
    );
    let path = std::env::var_os("PATH").unwrap_or_default();
    let git = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|path| pg_worker_core::test_process::executable(path))
        .unwrap();
    let paths = std::env::join_paths(
        std::iter::once(state.path().to_owned()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    let entered = state.path().join("entered");
    let mut input = tempfile::tempfile().unwrap();
    write!(
        input,
        "{}",
        json!({"card":{"repo":repo.path(),"batch_steps":{}},"prompt":"Plan item: demo:ONE",
        "launch":{"record":{"run_id":"run-timeout"},"places":1,
            "admission_until":pg_worker_core::run::finalize::now()+65.0}})
    )
    .unwrap();
    std::io::Seek::rewind(&mut input).unwrap();
    let output = pg_worker_core::host_command::capture_with_stdin(
        local_lane_environment(&mut Command::new(binary::spawnd()))
            .args(["lane-admit", "--state"])
            .arg(state.path())
            .env("PATH", paths)
            .env("FIXTURE_GIT", git)
            .env("FIXTURE_ENTERED", &entered)
            .stdin(input),
        std::time::Instant::now() + Duration::from_secs(15),
    );
    assert!(entered.exists());
    let output = output.expect("registration exceeded its five-second admission cutoff");
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("writer admission timed out"));
    assert!(!state.path().join("runs/run-timeout/record.json").exists());
}

/// A failed supervisor start settles the Rust registration before another writer can take its place.
#[test]
fn a_failed_start_returns_the_registered_place() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let batch = keeper_batch(state.path(), repo.path());
    let path = state.path().join("runs/run-first/record.json");
    let launch = |id, item| {
        let (mut card, prompt) = if item == "ONE" {
            (json!({"repo":repo.path()}), "Plan item: demo:ONE")
        } else {
            (
                json!({"repo":repo.path(),"item_key":"","item":"demo:TWO"}),
                "",
            )
        };
        card["batch_steps"] = batch.clone();
        card["push_ref"] = json!(format!("refs/heads/lane/{item}"));
        json!({
            "card":card,
            "prompt":prompt,
            "launch":{
                "record":{"run_id":id,"run_kind":"native-codex","role":"implement","status":"running"},
                "places":3, "profile":{"project_writer_places":{"demo":1}},
            },
        })
    };
    let send = |body: Value| {
        let mut command = Command::new(binary::spawnd());
        local_lane_environment(&mut command);
        let item = body["card"]["item"].as_str().unwrap_or("demo:ONE");
        keeper_environment(&mut command, state.path(), item);
        let mut child = command
            .env("FLEET_SESSION_NAME", "fixture-parent-0001")
            .env_remove("PLANGRAPH_SPAWN_PARENT_SESSION")
            .args(["lane-admit", "--state"])
            .arg(state.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        write!(child.stdin.take().unwrap(), "{body}").unwrap();
        child.wait_with_output().unwrap()
    };
    let first = send(launch("run-first", "ONE"));
    assert!(first.status.success(), "{first:?}");
    let answer: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(answer["registration"][1], true);
    assert_eq!(answer["item_keys"], json!(["demo:ONE"]));
    assert_eq!(answer["registration"][0]["writer_capacity_scope"], "demo");
    assert_eq!(
        answer["registration"][0]["parent_session"],
        "fixture-parent-0001"
    );
    assert_eq!(answer["registration"][0]["parent_role"], "fixture-parent");
    assert!(answer["registration"][0]["wait_cmd"]
        .as_str()
        .unwrap()
        .ends_with("wait run-first"));
    let replay = send(launch("run-first", "ONE"));
    assert!(replay.status.success(), "{replay:?}");
    let replay: Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(
        replay["registration"],
        json!([answer["registration"][0], false])
    );
    assert_eq!(
        pg_spawnd::record_file::read_json(&path).unwrap(),
        answer["registration"][0]
    );
    assert_eq!(send(launch("run-full", "TWO")).status.code(), Some(3));

    let mut failed = answer["registration"][0].clone();
    failed["status"] = json!("failed");
    failed["reason"] = json!("native worker launch failed");
    failed["exit_code"] = json!(6);
    failed["ended"] = json!(2);
    let abort = send(json!({"launch":{"abort":failed}}));
    assert!(abort.status.success(), "{abort:?}");
    let adapter = state.path().join("adapter");
    pg_worker_core::executable_test_support::write_private_executable(
        &adapter,
        "#!/bin/sh\ncat \"$PLANGRAPH_SPAWN_STATE/runs/run-first/record.json\"\n",
    );
    let waited = Command::new(env!("CARGO_BIN_EXE_plangraph-spawn"))
        .env("PG_SPAWND_ADAPTER", adapter)
        .env("PLANGRAPH_SPAWN_STATE", state.path())
        .args(["spawn", "--wait=1"])
        .output()
        .unwrap();
    assert_eq!(waited.status.code(), Some(6), "{waited:?}");
    assert_eq!(
        String::from_utf8_lossy(&waited.stderr).trim(),
        "native worker launch failed"
    );
    failed["error"] = failed["reason"].clone();
    assert_eq!(
        serde_json::from_slice::<Value>(&waited.stdout).unwrap(),
        failed
    );
    assert_eq!(pg_spawnd::record_file::read_json(&path).unwrap(), failed);
    let journal = pg_worker_core::run::lifecycle::page(state.path(), 0).unwrap();
    let rows = journal["rows"].as_array().unwrap();
    assert_eq!(rows.first().unwrap()["status"], "running", "{journal}");
    assert_eq!(rows.last().unwrap()["status"], "failed", "{journal}");
    let next = send(launch("run-second", "TWO"));
    assert!(next.status.success(), "{next:?}");
    let next: Value = serde_json::from_slice(&next.stdout).unwrap();
    let mut cancelled = next["registration"][0].clone();
    assert_eq!(cancelled["writer_capacity_scope"], "demo");
    let path = state.path().join("runs/run-second/record.json");
    cancelled["status"] = json!("cancelled");
    cancelled["ended"] = json!(3);
    pg_worker_core::run::lifecycle::publish(state.path(), &path, &cancelled).unwrap();
    failed["run_id"] = json!("run-second");
    let abort = send(json!({"launch":{"abort":failed}}));
    assert!(abort.status.success(), "{abort:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&abort.stdout).unwrap(),
        cancelled
    );
    assert_eq!(pg_spawnd::record_file::read_json(&path).unwrap(), cancelled);
}

/// Owner incidents reach the record gate only with the roster checked by lane admission.
#[test]
fn direct_registration_validates_the_owner_incident_against_the_admitted_roster() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let batch = keeper_batch(state.path(), repo.path());
    pg_worker_core::executable_test_support::write_ready_script(
        state.path(),
        "plangraph",
        r#"#!/bin/sh
test "$1 $2 $3" = "batch admit --record-owner-incident" || exit 91
IFS= read -r card
case "$card" in *'"item_keys":["demo:INCIDENT"]'*) ;; *) exit 92 ;; esac
case "$card" in *'"lane_admitted":true'*) ;; *) exit 93 ;; esac
printf '%s' '{"batch_exception":{"reason":"owner_incident","decision_id":"D-9"},"batch_exception_count":1}'
"#,
    );
    let exception = json!({"reason":"owner_incident","decision_id":"D-9"});
    let launch = |run, prompt, marker: bool| {
        super::lane_request_with(
            state.path(),
            json!({"prompt":prompt,"card":{"repo":repo.path(),"batch_exception":exception,"lane_admitted":marker,
                "push_ref":"refs/heads/lane/incident","batch_steps":batch},
            "launch":{"places":1,"record":{"run_id":run,"run_kind":"native-codex","role":"implement","status":"running"}}}),
            |command| {
                keeper_environment(command, state.path(), "demo:INCIDENT");
            },
        )
    };
    let forged = launch("run-forged", "", true).unwrap_err();
    assert!(forged.contains("requires exactly one item"), "{forged}");
    let admitted = launch("run-incident", "Plan item: demo:INCIDENT", false).unwrap();
    assert_eq!(admitted["registration"][0]["batch_exception"], exception);
    assert_eq!(admitted["registration"][0]["batch_exception_count"], 1);
    assert_eq!(admitted["registration"][0]["lane_admitted"], true);
    assert!(!state.path().join("runs/run-forged/record.json").exists());
}
