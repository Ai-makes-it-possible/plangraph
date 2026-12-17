//! Exercise the installed owner view through the dispatcher entry points.
#![cfg(unix)]

#[cfg(unix)]
mod common;
#[path = "../../test_support/python.rs"]
mod test_python;

use pg_worker_core::{executable_test_support::write_executable, git_test_support};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// The rollout probe must work with no installed state or service.
#[test]
fn owner_release_layout_before_b16() {
    let home = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .arg("--version")
        .env_clear()
        .env("HOME", home.path())
        .current_dir(home.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        concat!("pg-spawnd ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
    );
    install_release(home.path());
}

/// Exercise public host-sync entry points in a process with disposable configuration.
#[test]
fn fixture_host_sync_command() {
    let Some(mode) = std::env::var_os("FIXTURE_HOST_SYNC_MODE") else {
        return;
    };
    let mut args = vec![mode, std::env::var_os("FIXTURE_RELEASE_REPO").unwrap()];
    if let Some(head) = std::env::var_os("FIXTURE_RELEASE_HEAD") {
        args.push(head);
    }
    std::process::exit(plangraph_cli::host_sync::run_cli(&args));
}

/// Verify the real install receipt and exercise the launcher with a PATH decoy.
fn install_release(home: &Path) -> PathBuf {
    let repo = home.join("release");
    fs::create_dir_all(repo.join("rust")).unwrap();
    fs::create_dir_all(repo.join("deploy")).unwrap();
    let git = |args: &[&str]| {
        let output = git_test_support::command(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = source.join("../../deploy/manifest.toml");
    fs::copy(&manifest, repo.join("deploy/manifest.toml")).unwrap();
    let deployment = plangraph_cli::deploy_manifest::Manifest::load(&manifest).unwrap();
    for role in ["keeper", "worker", "wsl"] {
        let roles = [role.to_owned()].into_iter().collect();
        let paths = |name| {
            deployment
                .binary
                .iter()
                .find(|entry| entry.bin == name)
                .unwrap()
                .install_paths_on(&roles)
        };
        assert_eq!(paths("plangraph-spawn"), ["~/.local/bin/plangraph-spawn"]);
        let spawnd = paths("pg-spawnd");
        assert!(spawnd.contains(&"~/.local/bin/pg-spawnd"));
        assert_eq!(spawnd.contains(&"/usr/local/bin/pg-spawnd"), role == "wsl");
    }
    fs::copy(source.join("Cargo.toml"), repo.join("rust/Cargo.toml")).unwrap();
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "fixture"]);
    let head = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/main", &head]);

    let metadata = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .current_dir(source.parent().unwrap())
        .output()
        .unwrap();
    assert!(metadata.status.success(), "{metadata:?}");
    let mut metadata: Value = serde_json::from_slice(&metadata.stdout).unwrap();
    metadata["packages"]
        .as_array_mut()
        .unwrap()
        .retain(|p| p["name"] == "pg-spawnd");
    let files = home.join("fixture-tools");
    fs::create_dir(&files).unwrap();
    fs::write(files.join("metadata.json"), metadata.to_string()).unwrap();
    write_executable(files.join("pg-spawnd"), "#!/bin/sh\nexit 99\n");
    write_executable(
        files.join("cargo"),
        r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then
    cat "$FIXTURE_TOOLS/metadata.json"
    exit
fi
mkdir -p "$CARGO_TARGET_DIR/release"
while [ "$#" -gt 0 ]; do
    if [ "$1" = --bin ]; then
        shift
        case "$1" in
            pg-spawnd) cp "$FIXTURE_DAEMON" "$CARGO_TARGET_DIR/release/$1" ;;
            plangraph-spawn) cp "$FIXTURE_LAUNCHER" "$CARGO_TARGET_DIR/release/$1" ;;
            *) exit 1 ;;
        esac
    fi
    shift
done
"#,
    );
    let path =
        std::env::join_paths([files.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    let launcher = env!("CARGO_BIN_EXE_plangraph-spawn");
    let run = |mode, checked_head: Option<&str>| {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "fixture_host_sync_command", "--nocapture"])
            .env_clear()
            .env("HOME", home)
            .env("PATH", &path)
            .env("PLANGRAPH_CARGO_TARGET_DIR", home.join("fixture-artifacts"))
            // The disposable cargo stand-in copies the real prebuilt binaries here.
            .env("CARGO_TARGET_DIR", home.join("fixture-artifacts"))
            .env("FIXTURE_HOST_SYNC_MODE", mode)
            .env("FIXTURE_RELEASE_REPO", &repo)
            .env("FIXTURE_TOOLS", &files)
            .env("FIXTURE_DAEMON", env!("CARGO_BIN_EXE_pg-spawnd"))
            .env("FIXTURE_LAUNCHER", launcher)
            .current_dir(home)
            .stdin(Stdio::null());
        if let Some(head) = checked_head {
            cmd.env("FIXTURE_RELEASE_HEAD", head);
        }
        let output = cmd.output().unwrap();
        assert!(output.status.success(), "{mode}: {output:?}");
        output.stdout
    };
    run("--install-release", None);
    let checked = run("--check-release", Some(&head));
    let receipt: Value = String::from_utf8(checked)
        .unwrap()
        .lines()
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
        .expect("release receipt");
    assert_eq!(receipt["status"], "current");
    assert_eq!(receipt["binaries"].as_object().unwrap().len(), 2);
    for binary in ["plangraph-spawn", "pg-spawnd"] {
        assert!(receipt["binaries"][binary].is_string());
    }
    let bin = home.join(".local/bin");
    let version = Command::new(bin.join("plangraph-spawn"))
        .arg("--version")
        .env_clear()
        .env("HOME", home)
        .env("PATH", path)
        .current_dir(home)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(version.status.success(), "{version:?}");
    assert_eq!(
        version.stdout,
        concat!("pg-spawnd ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
    );
    bin
}

/// Publish a fixture row using the same journal path as a run owner.
fn publish(state: &Path, record: &Value) {
    let id = record["run_id"].as_str().unwrap();
    let path = state.join("runs").join(id).join("record.json");
    pg_worker_core::run::lifecycle::publish(state, &path, record).unwrap();
}

/// Replay synthetic delivered, live and generation-mismatched records through the installed daemon.
#[test]
fn owner_b16_bundle_replay() {
    let home = tempfile::tempdir().unwrap();
    let mut command = Command::new(install_release(home.path()).join("pg-spawnd"));
    let bundle = home.path().join("bundle");
    let report = home.path().join("report/b16.tsv");
    let write_record = |side: &str, id: &str, row: Value| {
        let dir = bundle.join(side).join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("record.json"), row.to_string()).unwrap();
    };
    for (id, status, ended, generation) in [
        ("run-done", "completed", json!(2), 2),
        ("run-failed", "failed", json!(3), 2),
        ("run-live", "running", Value::Null, 2),
        ("run-stale", "completed", json!(4), 1),
    ] {
        write_record(
            "owner/runs",
            id,
            json!({"run_id":id,"status":status,
            "role":"research","started":1,"ended":ended,"generation":generation}),
        );
        write_record(
            "dispatcher",
            id,
            json!({"run_id":id,"status":"running",
            "role":"research","started":1,"generation":2,"host":"owner-fixture","overflow_remote":true}),
        );
    }
    fs::write(bundle.join("owner/runs/run-done/parent.delivered"), "").unwrap();
    let inventory = "run_id\nrun-done\nrun-failed\nrun-live\nrun-stale\n";
    fs::write(bundle.join("runs.tsv"), inventory).unwrap();
    command.env_clear().arg("replay-b16").arg(&report);
    let skipped = command.output().unwrap();
    assert!(skipped.status.success(), "{skipped:?}");
    assert!(!report.exists());
    let output = command
        .env("PLANGRAPH_B16_BUNDLE", &bundle)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        b"B16 replay: 2 of 4 pairs terminal on the dispatcher side, 1 left running\n"
    );
    assert_eq!(
        fs::read_to_string(&report).unwrap(),
        concat!(
            "run_id\towner_state\tdispatcher_state\n",
            "run-done\tcompleted\tcompleted\nrun-failed\tfailed\tfailed\n",
            "run-live\trunning\trunning\nrun-stale\tcompleted\tunknown\n",
        )
    );
}

/// Read owner-backed metadata for an unplaced research run.
#[test]
fn owner_cardless_projection() {
    let root = tempfile::tempdir().unwrap();
    let bin = install_release(root.path());
    let state = root.path().join("state");
    let publisher = root.path().join("owner");
    let run = json!({"run_id":"run-cardless","host":"owner-fixture","role":"research",
        "overflow_remote":true,"status":"running","started":1});
    publish(&state, &run);
    publish(
        &publisher,
        &json!({"run_id":"run-cardless","host":"owner-fixture",
        "role":"research","status":"failed","started":1,"ended":36,"exit_code":7}),
    );
    // Only the SSH process is replaced. The adapter and both journal readers are real.
    let script = r#"#!/bin/sh
set -eu
test "$6" = fixture
case "$7" in
    'pg-spawnd runs --changed-since '*)
        PLANGRAPH_SPAWN_STATE="$FIXTURE_OWNER_STATE" exec pg-spawnd runs --changed-since "${7##* }"
        ;;
    *) exit 1 ;;
esac
"#;
    write_executable(bin.join("ssh"), script);
    let python = test_python::command();
    let python_path = python
        .get_envs()
        .find_map(|(name, value)| (name == "PYTHONPATH").then_some(value).flatten())
        .unwrap();
    let path =
        std::env::join_paths([bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    let invoke = |args: &[&str]| {
        Command::new(bin.join("plangraph-spawn"))
            .env_clear()
            .env("PATH", &path)
            .env("HOME", root.path())
            .env("PG_SPAWND_PYTHON", python.get_program())
            .env("PYTHONPATH", python_path)
            .env("FIXTURE_OWNER_STATE", &publisher)
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .args(args)
            .output()
            .unwrap()
    };
    let config = root.path().join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("ps-hosts.json"),
        r#"{"hosts":[{"name":"owner-fixture","target":"fixture"}]}"#,
    )
    .unwrap();
    let output = invoke(&["status", "run-cardless"]);
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    let row: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(row["status"], "failed");
    assert_eq!(row["ended"], 36);
    let output = invoke(&["wait", "run-cardless", "--timeout", "2"]);
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        row
    );
    let output = invoke(&["result", "run-cardless", "--verbose"]);
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        row
    );
    let output = invoke(&["ps"]);
    assert!(output.status.success(), "{output:?}");
    let rows: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(rows["runs"], json!([]));
}

/// Keep a live child and settle a reused PID with a saved exit.
#[cfg(target_os = "linux")]
#[test]
fn owner_orphan_identity() {
    let root = common::TempDir::new();
    let pid = std::process::id();
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), pid).unwrap();
    for (id, child_start, survivors) in [
        ("run-reused", start + 1, json!([])),
        ("run-live", start, json!([])),
        ("run-survivor", start + 1, json!([{"pid":pid}])),
    ] {
        publish(
            root.path(),
            &json!({"run_id":id,"status":"running","started":1,
            "pid":pid,"pid_start":child_start,"supervisor_pid":pid,
            "supervisor_pid_start":start+1,"exit_code":0,"survivors":survivors}),
        );
    }
    // A missing external roster must not stop local supervisor recovery or the listener.
    publish(
        root.path(),
        &json!({
            "run_id": "run-external", "status":"running", "run_kind":"fleet-session", "started":1,
            "external_owner":{"pid":pid,"start":start},
        }),
    );
    let socket = root.path().join("owner.sock");
    let serve = || {
        let daemon = common::ChildGuard {
            child: Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
                .args(["serve", "--no-scope", "--socket"])
                .arg(&socket)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", root.path())
                .env("PLANGRAPH_SPAWN_STATE", root.path())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        };
        drop(common::wait_connect(
            &socket,
            std::time::Duration::from_secs(5),
        ));
        daemon
    };
    drop(serve());
    let _restarted = serve();
    let read = |id: &str| -> Value {
        serde_json::from_slice(
            &fs::read(root.path().join("runs").join(id).join("record.json")).unwrap(),
        )
        .unwrap()
    };
    assert_eq!(read("run-reused")["status"], "completed");
    assert_eq!(read("run-live")["status"], "running");
    assert_eq!(read("run-survivor")["status"], "running");
    assert_eq!(read("run-external")["status"], "running");
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args(["ps", "--active", "--local"])
        .env("PLANGRAPH_SPAWN_STATE", root.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let rows: Value = serde_json::from_slice(&output.stdout).unwrap();
    let active = rows["runs"].as_array().unwrap();
    assert_eq!(active.len(), 3);
    assert!(active.iter().all(|row| row["status"] == "running"));
}
