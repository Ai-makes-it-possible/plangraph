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

/// Forwarded registration counts connection time and never uses the dispatcher's wall clock.
#[test]
fn forwarded_batch_uses_the_target_monotonic_budget() {
    use pg_worker_core::executable_test_support::write_script;
    use std::os::unix::ffi::OsStringExt;
    for (skew, slow, budget, starts) in [
        (-70, false, Some("90"), true),
        (70, false, Some("90"), true),
        (-70, true, Some("56"), false),
        (70, true, Some("56"), false),
        (0, false, None, false),
        (0, false, Some("invalid"), false),
        (0, false, Some("-1"), false),
        (0, false, Some("181"), false),
    ] {
        let state = tempfile::tempdir().unwrap();
        let state = state.path();
        let repo = pg_worker_core::git_test_support::main_checkout();
        let batch = keeper_batch(state, repo.path());
        let wall = pg_worker_core::run::finalize::now() + f64::from(skew);
        let target = json!({"card":{"repo":repo.path(),"batch_steps":batch,
            "push_ref":"refs/heads/lane/skew"},"prompt":"Plan item: demo:SKEW",
            "launch":{"start":true,"starter_pid":314159,"places":1,"admission_until":0,"forwarded_run_id":"run-forwarded",
            "record":{"run_id":"run-forwarded","run_kind":"native-codex","role":"implement",
                "status":"running","repo":repo.path(),"started":wall}}});
        write_script(
            state,
            "ssh",
            r#"#!/bin/sh
case "$7" in *'lane-admit --clock'*)
    if [ "$FIXTURE_SLOW" = 1 ]; then
        "$FIXTURE_SPAWND" lane-admit --clock | awk 'NR == 2 {printf "%.2f\n", $1 - 2; next} {print}'
        exit
    fi
    exec "$FIXTURE_SPAWND" lane-admit --clock;;
esac
touch "$PG_TOKEN_FILE.connected"
exec sh -c "$7"
"#,
        );
        write_script(
            state,
            "fixture-launch",
            r#"#!/bin/sh
sed "s/\"starter_pid\":314159/\"starter_pid\":$$/" "$FIXTURE_TARGET" > "$PG_TOKEN_FILE.launch"
"$FIXTURE_SPAWND" lane-admit --state "$FIXTURE_STATE" < "$PG_TOKEN_FILE.launch" > "$PG_TOKEN_FILE.reply"
cat "$FIXTURE_STATE/runs/run-forwarded/record.json"
printf '\nEND\n'
"#,
        );
        std::fs::write(state.join("request"), target.to_string()).unwrap();
        let source = state.join("source");
        let module = source.join("plangraph/spawner");
        std::fs::create_dir_all(&module).unwrap();
        std::fs::write(module.parent().unwrap().join("__init__.py"), []).unwrap();
        std::fs::write(
            module.join("overflow.py"),
            "def native_spawn(): return dict(forwarded_run_id=None)\n",
        )
        .unwrap();
        std::fs::write(
            module.join("cli.py"),
            "import os\n\ndef main(): os.execlp('fixture-launch', 'fixture-launch')\n",
        )
        .unwrap();
        let mut request = json!({"alias":"fixture",
            "command":format!("true && printf '%s\\n' BEGIN && {{ PYTHONPATH=\"$FIXTURE_SOURCE\" PG_SPAWND_BATCH_RUN_ID=run-forwarded PG_SPAWND_BATCH_ADAPTER_UNTIL={} python3 -m plangraph.spawner.cli; }}",budget.unwrap_or("")),
            "step":{"env":{"PYTHONPATH":source,"PG_SPAWND_BATCH_RUN_ID":"run-forwarded"},
                "receipt":{"begin":"BEGIN","end":"END"}}});
        if let Some(budget) = budget {
            request["step"]["env"]["PG_SPAWND_BATCH_ADAPTER_UNTIL"] = json!(budget);
        }
        let mut command = Command::new(binary::spawnd());
        local_lane_environment(&mut command);
        keeper_environment(&mut command, state, "demo:SKEW");
        let mut child = command
            .args(["lane-admit", "--forward"])
            .env("FIXTURE_SPAWND", binary::spawnd())
            .env("FIXTURE_SOURCE", source)
            .env("FIXTURE_STATE", state)
            .env("FIXTURE_TARGET", state.join("request"))
            .env("FIXTURE_SLOW", if slow { "1" } else { "0" })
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
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let output = String::from_utf8(output.stdout).unwrap();
        let reply: Value = serde_json::from_str(
            output
                .strip_prefix("BEGIN\n")
                .unwrap()
                .strip_suffix("\nEND\n")
                .unwrap(),
        )
        .unwrap();
        let path = state.join("runs/run-forwarded/record.json");
        assert_eq!(
            path.exists(),
            starts || slow,
            "skew={skew}, budget={budget:?}: {reply}"
        );
        if starts {
            let row = pg_spawnd::record_file::read_json(&path).unwrap();
            assert_eq!(row["started"], target["launch"]["record"]["started"]);
            assert_ne!(
                row["registration_starter_pid"], row["supervisor_pid"],
                "{row}"
            );
        } else {
            assert_eq!(reply["status"], "refused", "{reply}");
            assert!(!state.join("token.claimed").exists());
            if slow {
                assert!(state.join("token.connected").is_file());
                assert_eq!(reply["run_id"], "run-forwarded");
                assert_eq!(reply["reason"], "writer admission timed out");
                assert_eq!(pg_spawnd::record_file::read_json(&path).unwrap(), reply);
            }
        }
    }
    // A forwarded cutoff and the loaded adapter's identity are both required.
    let repo = pg_worker_core::git_test_support::main_checkout();
    let state = tempfile::tempdir().unwrap();
    let batch = keeper_batch(state.path(), repo.path());
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    let uptime = std::fs::read_to_string("/proc/uptime").unwrap();
    let bound = format!(
        "{}:{}:90",
        boot.trim(),
        uptime.split_whitespace().next().unwrap()
    );
    for (run, budget, reason) in [
        (
            Some("run-noproof"),
            Some(bound.into()),
            "invalid forwarded run id",
        ),
        (Some("run-nobudget"), None, "writer admission timed out"),
        (
            Some("run-badutf8"),
            Some(std::ffi::OsString::from_vec(vec![0xff])),
            "writer admission timed out",
        ),
        (None, Some("90".into()), "writer admission timed out"),
        (None, Some("broken".into()), "writer admission timed out"),
    ] {
        let result = super::lane_request_with(
            state.path(),
            json!({"card":{"repo":repo.path(),"batch_steps":batch,"push_ref":"refs/heads/lane/skew"},
                "prompt":"Plan item: demo:SKEW","launch":{"start":true,"starter_pid":std::process::id(),
                    "record":{"run_id":"run-python","run_kind":"native-codex","role":"implement",
                        "status":"running","repo":repo.path()},"places":1}}),
            |command| {
                keeper_environment(command, state.path(), "demo:SKEW");
                command.env_remove("PG_SPAWND_BATCH_RUN_ID");
                if let Some(run) = run {
                    command.env("PG_SPAWND_BATCH_RUN_ID", run);
                }
                if let Some(budget) = budget {
                    command.env("PG_SPAWND_BATCH_ADAPTER_UNTIL", budget);
                } else {
                    command.env_remove("PG_SPAWND_BATCH_ADAPTER_UNTIL");
                }
            },
        );
        if let Some(run) = run {
            let refused = result.unwrap()["registration"][0].clone();
            assert_eq!(refused["status"], "refused");
            assert_eq!(refused["reason"], reason);
            assert_eq!(refused["run_id"], run);
            let path = state.path().join("runs").join(run).join("record.json");
            assert_eq!(pg_spawnd::record_file::read_json(&path).unwrap(), refused);
        } else {
            assert_eq!(result.unwrap_err(), reason);
        }
        assert!(!state.path().join("runs/run-python").exists());
        assert!(!state.path().join("token.claimed").exists());
    }
}

/// Run the forwarding verb with a scripted clock probe and detect any writer launch.
fn probe_forwarded_budget(budget: &str, probe: &str) -> (Value, bool, Duration) {
    let state = tempfile::tempdir().unwrap();
    pg_worker_core::executable_test_support::write_script(
        state.path(),
        "ssh",
        &format!("#!/bin/sh\ncase \"$7\" in\n*'lane-admit --clock'*) touch \"$PG_TOKEN_FILE.probed\"; {probe};;\n*) touch \"$PG_TOKEN_FILE.launched\";;\nesac\n"),
    );
    let request = json!({"alias":"fixture",
        "command":format!("true && printf '%s\\n' BEGIN && {{ PG_SPAWND_BATCH_ADAPTER_UNTIL={budget} fixture-launch; }}"),
        "step":{"env":{"PYTHONPATH":"/fixture/src","PG_SPAWND_BATCH_RUN_ID":"run-forwarded","PG_SPAWND_BATCH_ADAPTER_UNTIL":budget},
            "receipt":{"begin":"BEGIN","end":"END"}}});
    let mut input = tempfile::tempfile().unwrap();
    write!(input, "{request}").unwrap();
    std::io::Seek::rewind(&mut input).unwrap();
    let mut command = Command::new(binary::spawnd());
    keeper_environment(&mut command, state.path(), "demo:SKEW");
    let started = std::time::Instant::now();
    let output = pg_worker_core::host_command::capture_with_stdin(
        command.args(["lane-admit", "--forward"]).stdin(input),
        started + Duration::from_secs(10),
    )
    .unwrap();
    let elapsed = started.elapsed();
    assert!(output.status.success(), "{output:?}");
    assert!(!state.path().join("token.launched").exists());
    let text = String::from_utf8(output.stdout).unwrap();
    let receipt = text
        .strip_prefix("BEGIN\n")
        .unwrap()
        .strip_suffix("\nEND\n")
        .unwrap();
    (
        serde_json::from_str(receipt).unwrap(),
        state.path().join("token.probed").exists(),
        elapsed,
    )
}

/// A refused probe or unreadable answer leaves plenty of admission time but sends no launch.
#[test]
fn forward_reports_probe_failure_with_time_left() {
    for (probe, reason) in [
        ("exit 255", "remote_admission_probe_failed"),
        ("printf 'broken\\n'", "remote_admission_probe_unreadable"),
    ] {
        let (receipt, probed, _) = probe_forwarded_budget("90", probe);
        assert!(probed);
        assert_eq!(receipt["status"], "refused", "{receipt}");
        assert_eq!(receipt["reason"], reason);
        assert!(receipt["run_id"].is_null());
        assert!(receipt["receipt_outstanding"].is_null());
    }
}

/// An exhausted admission cutoff sends neither a probe nor a writer launch.
#[test]
fn forward_reports_an_exhausted_admission_budget() {
    let (receipt, probed, _) = probe_forwarded_budget("0", "exit 255");
    assert!(!probed);
    assert_eq!(receipt["status"], "refused");
    assert_eq!(receipt["reason"], "base_admission_timeout");
}

/// With a 12-second input, the receipt reserves leave 2 seconds for the SSH probe.
#[test]
fn forward_bounds_a_hanging_probe_by_the_remaining_budget() {
    let (receipt, probed, elapsed) = probe_forwarded_budget("12", "exec sleep 30");
    assert!(probed, "the hanging probe must start");
    assert!(
        elapsed < Duration::from_millis(3500),
        "probe exceeded the remaining budget and tolerance: {elapsed:?}"
    );
    assert!(receipt["run_id"].is_null());
    assert_eq!(receipt["status"], "refused");
    assert_eq!(receipt["reason"], "base_admission_timeout");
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
    assert_eq!(answer["handed_off"], true);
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
    let mut batch = keeper_batch(state, repo.path());
    for name in ["ci_class_command", "train_join_command"] {
        batch[name] = json!(state.join("pg"));
    }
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
    let mut spawn = Command::new(env!("CARGO_BIN_EXE_plangraph-spawn"));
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
        .env_remove("PG_SPAWND_BATCH_ADAPTER_UNTIL")
        .env_remove("PG_SPAWND_BATCH_RUN_ID")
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
