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
release)
    printf '%s\n' "$3" >> "$PG_TOKEN_FILE.released"
    test -z "$FIXTURE_FAIL_RELEASE" || exit 91
    printf '{}';;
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
    json!({"repo":"example/repo","base":base,"origin":origin,"batch_key":"fixture"})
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

/// A Git fixture marks the symbolic-ref call and stops answering.
fn hanging_git(state: &Path) -> (std::ffi::OsString, std::path::PathBuf, std::path::PathBuf) {
    pg_worker_core::executable_test_support::write_ready_script(
        state,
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
    let paths =
        std::env::join_paths(std::iter::once(state.to_owned()).chain(std::env::split_paths(&path)))
            .unwrap();
    let entered = state.join("entered");
    (paths, git, entered)
}

/// A wedged Git child cannot hold a batch registration past its remaining caller budget.
#[test]
fn batch_registration_times_out_a_hanging_git_read() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let (paths, git, entered) = hanging_git(state.path());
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

/// Standalone lane checks bound the branch lookup without an admission deadline.
#[test]
fn lane_check_bounds_symbolic_ref_without_a_launch_deadline() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let (paths, git, entered) = hanging_git(state.path());
    let mut input = tempfile::tempfile().unwrap();
    write!(
        input,
        "{}",
        json!({"card":{"repo":repo.path()},"prompt":"Plan item: demo:ONE"})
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
        std::time::Instant::now() + Duration::from_secs(12),
    );
    assert!(entered.exists());
    let output = output.expect("symbolic-ref exceeded the lane check's Git timeout");
    assert!(output.status.success(), "{output:?}");
}

/// The start command hands off to a real supervisor or rolls back its registered claim.
#[test]
fn start_true_hands_off_or_returns_the_stored_rollback() {
    use pg_spawnd::record_file::read_json;
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let batch = keeper_batch(state.path(), repo.path());
    let launch = |id, item: &str, fail_start, fail_release| {
        let directory = state.path().join("runs").join(id);
        if fail_start {
            std::fs::create_dir_all(directory.join("writer-supervisor.lock")).unwrap();
        }
        let request = json!({
            "card":{"repo":repo.path(),"push_ref":format!("refs/heads/lane/{}", item.split_once(':').unwrap().1),"batch_steps":batch},
            "prompt":format!("Plan item: {item}"),
            "launch":{"start":true,"starter_pid":std::process::id(),"places":3,
                "profile":{"project_writer_places":{"demo":1}},
                "record":{"run_id":id,"run_kind":"native-codex","role":"implement",
                    "status":"running","repo":repo.path(),"started":pg_worker_core::run::finalize::now()}},
        });
        let answer = super::lane_request_with(state.path(), request, |command| {
            keeper_environment(command, state.path(), item);
            command
                .env("FLEET_SESSION_NAME", "fixture-parent-0001")
                .env_remove("PLANGRAPH_SPAWN_PARENT_SESSION");
            if fail_release {
                command.env("FIXTURE_FAIL_RELEASE", "1");
            }
        })
        .unwrap();
        (directory, answer)
    };

    let (directory, answer) = launch("run-first", "demo:ONE", true, false);
    let failed = &answer["registration"][0];
    assert_eq!(failed["status"], "failed", "{answer}");
    assert_eq!(failed["exit_code"], 6);
    assert_eq!(*failed, read_json(&directory.join("record.json")).unwrap());
    assert_eq!(
        std::fs::read_to_string(state.path().join("token.released")).unwrap(),
        "demo:ONE\n"
    );
    let journal = pg_worker_core::run::lifecycle::page(state.path(), 0).unwrap();
    let rows = journal["rows"].as_array().unwrap();
    assert_eq!(rows.first().unwrap()["status"], "running", "{journal}");
    assert_eq!(rows.last().unwrap()["status"], "failed", "{journal}");
    let (directory, answer) = launch("run-second", "demo:TWO", false, false);
    let record = &answer["registration"][0];
    assert_eq!(answer["item_keys"], json!(["demo:TWO"]));
    assert_eq!(record["writer_capacity_scope"], "demo");
    assert_eq!(record["parent_session"], "fixture-parent-0001");
    assert_eq!(record["parent_role"], "fixture-parent");
    assert!(record["wait_cmd"]
        .as_str()
        .unwrap()
        .ends_with("wait run-second"));
    assert!(record["supervisor_pid"].is_u64(), "{record}");
    assert_ne!(
        record["supervisor_pid"], record["registration_starter_pid"],
        "{record}"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let final_row = loop {
        let row = read_json(&directory.join("record.json")).unwrap();
        if row["ended"].is_number() {
            break row;
        }
        assert!(std::time::Instant::now() < deadline, "{row}");
        std::thread::sleep(Duration::from_millis(20));
    };
    // The fixture omits a provider so the real child exits before running any writer work.
    assert_eq!(
        final_row["reason"],
        "native batch request missing ci_class_command"
    );
    assert!(directory.join("batch-brief.md").is_file());
    let (directory, answer) = launch("run-third", "demo:THREE", true, true);
    let failed = &answer["registration"][0];
    assert_eq!(failed["status"], "failed", "{answer}");
    assert_eq!(*failed, read_json(&directory.join("record.json")).unwrap());
    assert!(std::fs::read_to_string(state.path().join("token.released"))
        .unwrap()
        .ends_with("demo:THREE\n"));
}

/// A queued batch has a guarded roster and no launch claim.
#[test]
fn batch_queue_checks_ownership_and_extracts_prompt_keys() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let card = json!({"run_kind":"native-codex","repo":repo.path(),"batch_steps":{}});
    let prompt = "Plan item: demo:QUEUED";
    let row = super::lane_admit(state.path(), prompt, card.clone()).unwrap();
    assert_eq!(row["item_keys"], json!(["demo:QUEUED"]));
    assert_eq!(std::fs::read_dir(state.path()).unwrap().count(), 0);
    super::write_run(
        state.path(),
        "run-held",
        &json!({
            "run_id":"run-held","item_key":"demo:QUEUED","role":"implement","status":"running"
        }),
    );
    let error = super::lane_admit(state.path(), prompt, card).unwrap_err();
    assert!(error.contains("held by live lane run-held"), "{error}");
}

/// Scalar records must be refused before the starter fields are set.
#[test]
fn registration_refuses_a_scalar_record() {
    let state = tempfile::tempdir().unwrap();
    let error = super::lane_request_with(
        state.path(),
        json!({
            "card":{"batch_steps":{}}, "prompt":"Plan item: demo:ONE",
            "launch":{"record":1,"start":true,"starter_pid":std::process::id()}
        }),
        |_| {},
    )
    .unwrap_err();
    assert!(error.contains("launch record"), "{error}");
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
