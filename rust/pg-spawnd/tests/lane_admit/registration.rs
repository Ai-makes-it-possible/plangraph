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
claim-batch)
    printf '%s\n' "$FIXTURE_ITEM" >> "$PG_TOKEN_FILE.claimed"
    printf '{"results":[{"key":"%s","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}' "$FIXTURE_ITEM";;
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
cat >/dev/null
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

/// A CPU refusal and a retired failed start both return their claim before a fresh launch.
#[test]
fn cpu_short_returns_the_batch_claim_and_allows_a_new_start() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let state = root.join("state");
    let repo = pg_worker_core::git_test_support::main_checkout();
    let batch = keeper_batch(root, repo.path());
    let proc = root.join("proc");
    std::fs::create_dir_all(proc.join("pressure")).unwrap();
    std::fs::write(proc.join("loadavg"), "0.00 0.00 0.00 1/1 1\n").unwrap();
    let pressure = |value| {
        std::fs::write(
            proc.join("pressure/cpu"),
            format!("some avg10=0.00 avg60={value} avg300=0.00 total=1\n"),
        )
        .unwrap();
    };
    let start = |run, launch| {
        let request = json!({"prompt":"Plan item: demo:ONE", "card":{
            "repo":repo.path(), "push_ref":"refs/heads/lane/fixture", "batch_id":"fixture", "batch_steps":batch
        }, "launch":{"admission_until":super::local_cutoff(180.0), "places":1,
        "start":launch, "starter_pid":std::process::id(), "record":{
            "run_id":run, "role":"implement", "run_kind":"native-codex",
            "status":"running", "repo":repo.path(), "started":1
        }}});
        super::lane_request_with(&state, request, |command| {
            keeper_environment(command, root, "demo:ONE");
            command
                .env("XDG_CONFIG_HOME", root)
                .env("PLANGRAPH_PROC_ROOT", &proc)
                .env_remove("PLANGRAPH_PLACED_HOST")
                .env_remove("PLANGRAPH_PLACEMENT_REASON");
        })
    };
    pressure("20.00");
    let reason = start("run-cpu", true).unwrap_err();
    assert!(reason.starts_with("cpu_short:"), "{reason}");
    assert!(reason.contains("20.00 >= 20.00"), "{reason}");
    assert_eq!(
        std::fs::read_to_string(root.join("token.claimed")).unwrap(),
        "demo:ONE\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("token.released")).unwrap(),
        "demo:ONE\n"
    );
    assert!(!state.join("runs/run-cpu/record.json").exists());
    let released = pg_worker_core::run::chain_record::read::<
        pg_worker_core::run::chain_record::Admission,
    >(&state, "run-cpu")
    .unwrap()
    .unwrap();
    assert_eq!(released.common.state, "released");

    // A deferred registration can expire before a supervisor ever owns it.
    let deferred = start("run-deferred", false).unwrap();
    assert_eq!(deferred["registration"][1], true);
    let path = state.join("runs/run-deferred/record.json");
    let mut expired = deferred["registration"][0].clone();
    expired["registration_deadline"] = json!(0);
    pg_worker_core::run::lifecycle::publish(&state, &path, &expired).unwrap();
    assert_eq!(
        start("run-deferred", false).unwrap_err(),
        "abandoned launch run id already exists; use a new run id"
    );
    let reason = pg_spawnd::lane_launch::start_failure(&path)
        .unwrap()
        .expect("the abandoned registration must be fenced before returning its claim");
    let output = Command::new(binary::spawnd())
        .env("PLANGRAPH_SPAWN_STATE", &state)
        .args(["status", "run-deferred"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    let retired: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(retired["status"], "failed", "{retired}");
    assert_eq!(retired["reason"], reason, "{retired}");
    assert!(retired["ended"].is_number(), "{retired}");
    assert_eq!(
        std::fs::read_to_string(root.join("token.released")).unwrap(),
        "demo:ONE\ndemo:ONE\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("token.claimed")).unwrap(),
        "demo:ONE\ndemo:ONE\n"
    );

    pressure("19.99");
    let replacement = start("run-retry", true).unwrap();
    assert_eq!(replacement["registration"][0]["run_id"], "run-retry");
    assert_eq!(replacement["registration"][1], true);
    assert_eq!(replacement["handed_off"], true, "{replacement}");
    let path = state.join("runs/run-retry/record.json");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let row = pg_spawnd::record_file::read_json(&path).unwrap();
        if !row["ended"].is_null() {
            // The incomplete fixture stops at input binding before starting writer work.
            assert_eq!(row["reason"], "native batch request missing tool_path");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{row}");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        std::fs::read_to_string(root.join("token.claimed")).unwrap(),
        "demo:ONE\ndemo:ONE\ndemo:ONE\n"
    );
}

/// Run the frozen Python acknowledgment path with both real Rust start commands.
#[test]
fn main_python_reports_cpu_refusals_without_queueing() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let batch = keeper_batch(root, repo.path());
    let proc = root.join("proc");
    std::fs::create_dir_all(proc.join("pressure")).unwrap();
    std::fs::write(proc.join("pressure/cpu"), "some avg60=20.00 total=1\n").unwrap();
    let mount = root.join("build");
    std::fs::create_dir(&mount).unwrap();
    let mut command = test_python::command();
    local_lane_environment(&mut command);
    keeper_environment(&mut command, root, "demo:ONE");
    let output = command
        .current_dir(repo.path())
        .env("PYTHONPATH", super::cargo_manifest::manifest_dir().join("../../src"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("PLANGRAPH_PROC_ROOT", proc)
        .env("PLANGRAPH_BUILD_MOUNTS", &mount)
        .env("PG_TEST_BUILD_MOUNT", &mount)
        .env_remove("PLANGRAPH_BUILD_DRIVE_POLICY")
        .env_remove("PLANGRAPH_WORKTREE_MOUNTS")
        .env_remove("PLANGRAPH_WORKTREE_DRIVE_POLICY")
        .env("PLANGRAPH_HOST_NAME", "fixture")
        .env_remove("PLANGRAPH_PLACED_HOST")
        .env_remove("PLANGRAPH_PLACEMENT_REASON")
        .env("FIXTURE_ROOT", root)
        .env("FIXTURE_BATCH", batch.to_string())
        .env("FIXTURE_SPAWND", binary::spawnd())
        .args(["-c", r#"
import asyncio, json, os, pathlib, subprocess
from unittest.mock import AsyncMock, patch
from plangraph.spawner import base_fresh, cli, overflow
from plangraph.spawner.run_refusal import remote_refusal_fields
from plangraph.spawner.service import SpawnService

root = pathlib.Path(os.environ['FIXTURE_ROOT'])
binary = os.environ['FIXTURE_SPAWND']

async def run(*argv, **options):
    if argv[1] == 'native-tools':
        child = AsyncMock(returncode=0)
        child.communicate.return_value = (b'{"tool_path":"/fixture","sandbox_ok":true}', b'')
        return child
    assert argv[1] == 'native-writer', argv
    done = subprocess.run(argv, env=options['env'], capture_output=True, timeout=10)
    assert done.returncode == 3, done
    child = AsyncMock(returncode=done.returncode, pid=os.getpid())
    child.communicate.return_value = (done.stdout, done.stderr)
    return child

async def local_call(call, *args, **kwargs):
    return call(*args, **kwargs)

async def check(batch):
    state = root / ('batch' if batch else 'ordinary')
    service = SpawnService(state=state)
    card = dict(run_kind='native-codex', repo=os.getcwd(), item_key='demo:ONE')
    if batch:
        card.update(batch_steps=json.loads(os.environ['FIXTURE_BATCH']), push_ref='refs/heads/lane/fixture')
    payload = dict(card=card, prompt='Plan item: demo:ONE')
    with patch.object(service, 'admit_spawn', side_effect=[None]) as placement:
        try:
            receipt = await base_fresh.admitted_spawn(service, payload)
        except Exception as error:
            receipt = cli._exception_record(service, error, 'implement', card)
        placement.assert_called_once()
    assert receipt['status'] == 'refused', receipt
    assert receipt['ended'] is not None and receipt['exit_code'] == (2 if batch else 3), receipt
    assert receipt['error'] == 'cpu_short: CPU pressure is too high (some avg60 20.00 >= 20.00 percent).', receipt
    assert remote_refusal_fields(receipt, True, 'sandbox_unavailable')[0] == 'target rejected admission'
    rows = [json.loads(path.read_text()) for path in (state / 'runs').glob('*/record.json')]
    assert len(rows) == 1 and rows[0]['status'] == 'refused' and rows[0]['ended'], rows
    assert not list(state.glob('runs/*/worktree'))

with patch.object(asyncio, 'create_subprocess_exec', run), \
     patch.object(asyncio, 'to_thread', local_call), \
     patch('plangraph.fleet_snapshot._projection_binary', return_value=binary), \
     patch('plangraph.spawner.notify.KeeperSink.identity', return_value={'name': 'fixture'}), \
     patch('plangraph.spawner.exit_outcome.native_harness_fields', return_value={}), \
     patch('plangraph.spawner.host_ready.cargo_child_env', dict), \
     patch.object(overflow, 'registry_caps', return_value={}), \
     patch.object(overflow, 'placement_config', return_value={}), \
     patch.object(overflow, 'placement_policy', return_value=('fixture', False)), \
     patch.object(overflow, 'native_writer_profile', return_value={'writer_places': 1}):
    asyncio.run(check(False))
    assert not (root / 'token.claimed').exists()
    asyncio.run(check(True))
    assert (root / 'token.claimed').read_text() == (root / 'token.released').read_text() == 'demo:ONE\n'
"#])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Both lane-admit requests use the registry's local ID when the environment has no name.
#[test]
fn batch_placement_and_registration_share_the_local_registry_id() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let config = state.join("plangraph");
    std::fs::create_dir(&config).unwrap();
    std::fs::write(
        config.join("hosts.json"),
        include_str!("../../../../docs/schemas/examples/hosts.example.json"),
    )
    .unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let batch = keeper_batch(state, repo.path());
    let request = |pin| {
        json!({"prompt":"Plan item: demo:ONE", "card":{
            "host":pin, "repo":repo.path(), "push_ref":"refs/heads/lane/fixture", "batch_steps":batch
        }})
    };
    let launch = json!({"admission_until":super::local_cutoff(180.0), "places":1, "record":{
        "run_id":"run-localpin", "role":"implement", "run_kind":"native-codex",
        "status":"running", "repo":repo.path(), "started":1
    }});
    let check = |request| {
        super::lane_request_with(state, request, |command| {
            keeper_environment(command, state, "demo:ONE");
            command
                .env("XDG_CONFIG_HOME", state)
                .env_remove("PLANGRAPH_HOST_NAME")
                .env_remove("PLANGRAPH_PLACED_HOST")
                .env_remove("PLANGRAPH_PLACEMENT_REASON");
        })
    };
    for (field, value) in [("placement", json!({})), ("launch", launch)] {
        let mut foreign = request("workstation");
        foreign[field] = value.clone();
        assert!(check(foreign)
            .unwrap_err()
            .contains("assigned to workstation"));
        assert!(!state.join("token.claimed").exists());

        let mut local = request("code");
        local[field] = value;
        let response = check(local).unwrap();
        if field == "placement" {
            assert_eq!(response, json!(["batch-placement-checked"]));
        } else {
            assert_eq!(response["registration"][0]["host"], "code");
            assert_eq!(
                std::fs::read_to_string(state.join("token.claimed")).unwrap(),
                "demo:ONE\n"
            );
        }
    }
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
            "prompt":"Plan item: demo:ONE","launch":{"record":{"run_id":"run-locked"},"places":0,"admission_until":super::local_cutoff(180.0)}})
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
    // Resolve the checkout binary before starting the caller's admission window.
    let spawnd = binary::spawnd();
    let mut input = tempfile::tempfile().unwrap();
    write!(
        input,
        "{}",
        json!({"card":{"repo":repo.path(),"batch_steps":{}},"prompt":"Plan item: demo:ONE",
        "launch":{"record":{"run_id":"run-timeout"},"places":1,
            "admission_until":super::local_cutoff(65.0)}})
    )
    .unwrap();
    std::io::Seek::rewind(&mut input).unwrap();
    let output = pg_worker_core::host_command::capture_with_stdin(
        local_lane_environment(&mut Command::new(spawnd))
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
        let mut pins = batch.clone();
        if !fail_start {
            pins.as_object_mut().unwrap().remove("batch_key");
        }
        let request = json!({
            "card":{"repo":repo.path(),"push_ref":format!("refs/heads/lane/{}", item.split_once(':').unwrap().1),"batch_steps":pins},
            "prompt":format!("Plan item: {item}"),
            "launch":{"start":true,"starter_pid":std::process::id(),"places":3,"admission_until":super::local_cutoff(180.0),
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
    assert_eq!(answer["handed_off"], false);
    assert_eq!(failed["exit_code"], 6);
    assert_eq!(
        read_json(&directory.join("record.json")).unwrap()["status"],
        "running"
    );
    assert_eq!(
        read_json(&directory.join("failed-start.json")).unwrap(),
        failed["reason"]
    );
    assert_eq!(
        std::fs::read_to_string(state.path().join("token.released")).unwrap(),
        "demo:ONE\n"
    );
    let journal = pg_worker_core::run::lifecycle::page(state.path(), 0).unwrap();
    let rows = journal["rows"].as_array().unwrap();
    assert_eq!(rows.first().unwrap()["status"], "running", "{journal}");
    assert_eq!(rows.last().unwrap()["status"], "running", "{journal}");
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
    assert_eq!(answer["handed_off"], true);
    assert_eq!(
        read_json(&directory.join("batch-handoff.json")).unwrap(),
        true
    );
    assert_ne!(
        record["supervisor_pid"], record["registration_starter_pid"],
        "{record}"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let final_row = loop {
        let row = read_json(&directory.join("record.json")).unwrap();
        if row["ended"].is_number() {
            break row;
        }
        assert!(std::time::Instant::now() < deadline, "{row}");
        std::thread::sleep(Duration::from_millis(20));
    };
    // A missing runner pin stops the real child after takeover and before its first step.
    assert_eq!(
        final_row["reason"],
        "native batch request missing batch_key"
    );
    assert!(directory.join("batch-brief.md").is_file());
    let (directory, answer) = launch("run-third", "demo:THREE", true, true);
    let failed = &answer["registration"][0];
    assert_eq!(failed["status"], "failed", "{answer}");
    assert_eq!(
        read_json(&directory.join("record.json")).unwrap()["status"],
        "running"
    );
    assert_eq!(
        read_json(&directory.join("failed-start.json")).unwrap(),
        failed["reason"]
    );
    assert!(std::fs::read_to_string(state.path().join("token.released"))
        .unwrap()
        .ends_with("demo:THREE\n"));
}

/// The detached CLI returns the real claim and run while its Rust writer is still preparing.
#[test]
fn detached_batch_acknowledges_before_slow_base_admission() {
    spawn_with_blocked_batch_base(false, false);
}

/// A waiting caller receives the eventual failure code from the saved run.
#[test]
fn detached_batch_wait_returns_the_later_base_failure() {
    spawn_with_blocked_batch_base(true, false);
}

/// A direct spawn whose wait expires returns the admitted writer's latest record.
#[test]
fn direct_batch_wait_returns_the_live_run_on_timeout() {
    spawn_with_blocked_batch_base(false, true);
}

/// Block the Rust supervisor's first Git read until the caller has its admission reply.
fn spawn_with_blocked_batch_base(wait: bool, direct: bool) {
    use pg_worker_core::{
        executable_test_support::write_private_executable, lockfile::lock_private,
    };

    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let batch = keeper_batch(state, repo.path());
    let git = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("git"))
        .find(|path| pg_worker_core::test_process::executable(path))
        .unwrap();
    write_private_executable(
        state.join("git"),
        r#"#!/bin/sh
case "$(tr '\000' ' ' < "/proc/$PPID/cmdline")" in
    *' native-writer '*) touch "$FIXTURE_GATE.entered"; flock "$FIXTURE_GATE" true; exit 92;;
esac
exec "$FIXTURE_GIT" "$@"
"#,
    );
    let gate = state.join("base-gate");
    let mut hold = Some(lock_private(&gate, Duration::ZERO).unwrap());
    let card = json!({"repo":repo.path(),"run_kind":"native-codex","push_ref":"refs/heads/lane/slow",
        "batch_steps":batch});
    let script = r#"
import asyncio, json, os
from unittest.mock import AsyncMock, patch
from plangraph.spawner import base_fresh, cli, overflow
from plangraph.spawner.service import SpawnService

async def spawn(service, card, prompt, wait_seconds):
    return await overflow.native_spawn(service, card, dict(prompt=prompt, wait_seconds=wait_seconds))

async def local_call(call, *args, **kwargs):
    # The sandbox can stall asyncio's thread wakeup, including during executor shutdown.
    return call(*args, **kwargs)

probe = AsyncMock(returncode=0)
probe.communicate.return_value = (json.dumps(dict(tool_path=os.environ['PATH'], sandbox_ok=True)).encode(), b'')

with patch.object(base_fresh, 'ADMISSION_TIMEOUT', 20), \
     patch.object(SpawnService, 'admit_spawn', return_value=None), \
     patch.object(asyncio, 'create_subprocess_exec', return_value=probe), \
     patch.object(asyncio, 'to_thread', local_call), \
     patch('plangraph.fleet_snapshot._projection_binary', return_value=os.environ['FIXTURE_SPAWND']), \
     patch('plangraph.spawner.notify.KeeperSink.identity', return_value={'name': 'fixture'}), \
     patch('plangraph.spawner.exit_outcome.native_harness_fields', return_value={}), \
     patch('plangraph.spawner.host_ready.cargo_child_env', dict), \
     patch.object(overflow, 'registry_caps', return_value={}), \
     patch.object(overflow, 'placement_config', return_value={}), \
     patch.object(overflow, 'placement_policy', return_value=('fixture-host', False)), \
     patch.object(overflow, 'native_writer_profile', return_value={'writer_places': 1}):
    if os.environ.get('FIXTURE_DIRECT_WAIT') == '1':
        with open(os.environ['FIXTURE_INPUT']) as stream:
            request = json.load(stream)
        service = SpawnService(state=request.pop('state'))
        print(json.dumps(asyncio.run(service.spawn(**request, wait_seconds=0.2))))
    else:
        with patch.object(SpawnService, 'spawn', spawn):
            raise SystemExit(cli.main(['--supervise']))
"#;
    let input = state.join("detach.input");
    std::fs::write(
        &input,
        json!({
            "state":state,"prompt":"Plan item: demo:SLOW","card":card,
        })
        .to_string(),
    )
    .unwrap();
    let adapter = state.join("fixture-adapter");
    write_private_executable(
        &adapter,
        "#!/bin/sh\nexec \"$FIXTURE_PYTHON\" -c \"$FIXTURE_SCRIPT\" < \"$FIXTURE_INPUT\"\n",
    );
    let python = test_python::command();
    let mut spawn = Command::new(binary::spawnd_env::spawn_binary());
    test_python::copy_command_env(&python, &mut spawn);
    local_lane_environment(&mut spawn);
    keeper_environment(&mut spawn, state, "demo:SLOW");
    spawn
        .arg("--state")
        .arg(state)
        .arg("spawn")
        .env("PG_SPAWND_ADAPTER", &adapter)
        .env("FIXTURE_PYTHON", python.get_program())
        .env("FIXTURE_SCRIPT", script)
        .env("FIXTURE_INPUT", &input)
        .env("FIXTURE_SPAWND", binary::spawnd())
        .env("FIXTURE_GIT", git)
        .env("FIXTURE_GATE", &gate)
        .env("PLANGRAPH_HOST_NAME", "fixture-host")
        .env("XDG_CONFIG_HOME", state.join("config"))
        .current_dir(repo.path());
    if wait {
        spawn.arg("--wait=12");
    }
    let stdout = state.join("detach.stdout");
    let stderr = state.join("detach.stderr");
    let mut direct_command = Command::new(&adapter);
    direct_command
        .envs(
            spawn
                .get_envs()
                .filter_map(|(key, value)| value.map(|value| (key, value))),
        )
        .env("FIXTURE_DIRECT_WAIT", "1")
        .current_dir(repo.path());
    let mut command = if direct {
        &mut direct_command
    } else {
        &mut spawn
    }
    .stdout(std::fs::File::create(&stdout).unwrap())
    .stderr(std::fs::File::create(&stderr).unwrap())
    .spawn()
    .unwrap();
    let mut latest = std::time::Instant::now() + Duration::from_secs(15);
    let mut handoff_limit = None;
    let caller_status = loop {
        if let Some(status) = command.try_wait().unwrap() {
            break Some(status);
        }
        if hold.is_some() && gate.with_extension("entered").is_file() {
            handoff_limit.get_or_insert_with(|| std::time::Instant::now() + Duration::from_secs(3));
        }
        let now = std::time::Instant::now();
        if wait && handoff_limit.is_some_and(|limit| now >= limit) {
            drop(hold.take());
            handoff_limit = None;
            latest = now + Duration::from_secs(12);
        }
        if now >= handoff_limit.unwrap_or(latest) {
            command.kill().unwrap();
            command.wait().unwrap();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let diagnostics = std::fs::read_to_string(stderr).unwrap();
    let receipt: Value = serde_json::from_slice(&std::fs::read(stdout).unwrap())
        .unwrap_or_else(|error| panic!("invalid detached receipt ({error}): {diagnostics}"));
    let run = state.join("runs").join(receipt["run_id"].as_str().unwrap());
    let path = run.join("record.json");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !gate.with_extension("entered").is_file() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let saved = pg_spawnd::record_file::read_json(&path).unwrap();
    let base_blocked = gate.with_extension("entered").is_file();
    drop(hold);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let failed = loop {
        let record = pg_spawnd::record_file::read_json(&path).unwrap();
        if !record["ended"].is_null() {
            break record;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "fixture writer did not finish"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let code = caller_status.and_then(|status| status.code());
    assert_eq!(failed["status"], "refused", "{failed}");
    assert!(failed["error"]
        .as_str()
        .unwrap()
        .contains("exit status: 92"));
    if wait {
        let failure = failed["exit_code"].as_i64().unwrap() as i32;
        assert_ne!(failure, 0);
        assert_eq!(code, Some(failure), "{receipt}\n{diagnostics}");
        assert_eq!(receipt["status"], "refused", "{receipt}");
        assert_eq!(receipt["error"], failed["error"]);
    } else {
        assert_eq!(code, Some(0), "{receipt}\n{diagnostics}");
        assert_eq!(receipt["status"], "running", "{receipt}");
        assert_eq!(receipt["run_id"], saved["run_id"]);
        assert_eq!(receipt["supervisor_pid"], saved["supervisor_pid"]);
        if direct {
            assert_eq!(receipt, saved);
        } else {
            assert_eq!(receipt["base_admitted"], true);
        }
        assert_eq!(saved["status"], "running", "{saved}");
        assert!(saved["base_admitted"].is_null());
    }
    assert!(base_blocked);
    assert_eq!(std::fs::read_dir(state.join("runs")).unwrap().count(), 1);
    assert!(run.join("chain/admission.json").is_file());
    assert_eq!(
        std::fs::read_to_string(state.join("token.claimed")).unwrap(),
        "demo:SLOW\n"
    );
    assert!(!diagnostics.contains("base_admission_timeout"));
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
            "launch":{"places":1,"admission_until":super::local_cutoff(180.0),"record":{"run_id":run,"run_kind":"native-codex","role":"implement","status":"running"}}}),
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

/// The owner-incident command gets the caller's shorter budget and returns its claim on timeout.
#[test]
fn owner_incident_timeout_leaves_no_writer_or_claim() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let batch = keeper_batch(state, repo.path());
    pg_worker_core::executable_test_support::write_ready_script(
        state,
        "plangraph",
        "#!/bin/sh\ntest \"$1 $2 $3\" = 'batch admit --record-owner-incident' || exit 91\nprintf '%s\\n' \"$$\" > \"$PG_TOKEN_FILE.incident\"\nexec sleep 20\n",
    );
    // Resolve the checkout binary before starting the caller's admission window.
    binary::spawnd();
    let error = super::lane_request_with(
        state,
        json!({"prompt":"Plan item: demo:INCIDENT","card":{"repo":repo.path(),
            "batch_exception":{"reason":"owner_incident","decision_id":"D-9"},"batch_steps":batch,
            "push_ref":"refs/heads/lane/incident"},"launch":{"places":1,"admission_until":super::local_cutoff(63.0),
            "record":{"run_id":"run-incident","run_kind":"native-codex","role":"implement","status":"running"}}}),
        |command| keeper_environment(command, state, "demo:INCIDENT"),
    )
    .unwrap_err();
    assert!(
        error.contains("owner_incident admission timed out"),
        "{error}"
    );
    let pid = std::fs::read_to_string(state.join("token.incident"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(pg_spawnd::unix_process::pid_gone(pid, None));
    for name in ["token.claimed", "token.released"] {
        assert_eq!(
            std::fs::read_to_string(state.join(name)).unwrap(),
            "demo:INCIDENT\n"
        );
    }
    for name in [
        "record.json",
        "pending-batch-claim.json",
        "native-request.json",
    ] {
        assert!(
            !state.join("runs/run-incident").join(name).exists(),
            "{name}"
        );
    }
    use pg_worker_core::run::chain_record::{self, Admission};
    let admission = chain_record::read::<Admission>(state, "run-incident")
        .unwrap()
        .unwrap();
    assert_eq!(admission.common.state, "released");
}
