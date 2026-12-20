use std::process::Command;

#[test]
fn readiness_rejects_a_cargo_target_blocked_by_a_file() {
    let temp = tempfile::tempdir().unwrap();
    let blocker = temp.path().join("blocker");
    std::fs::write(&blocker, b"keep this file").unwrap();
    let blocked = blocker.join("target");
    let available = temp.path().join("cache").join("target");
    let readiness = |target: &std::path::Path, state: &std::path::Path, pin| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
        command
            .current_dir(temp.path())
            .env("HOME", temp.path())
            .env("XDG_CONFIG_HOME", temp.path().join("config"))
            .args(["host", "startup-writability", "--state"])
            .arg(state)
            .env("PLANGRAPH_CARGO_TARGET_DIR", target)
            .env("PLANGRAPH_SPAWN_STATE", &blocker)
            .env_remove("PLANGRAPH_BUILD_MOUNTS")
            .env_remove("PLANGRAPH_ADMITTED_CARGO_TARGET");
        if let Some(pin) = pin {
            command.env("PLANGRAPH_ADMITTED_CARGO_TARGET", pin);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };

    let cargo_refused = readiness(&blocked, std::path::Path::new("new-state"), None);
    assert_eq!(cargo_refused["run_root_ok"], true);
    assert_eq!(cargo_refused["target_dir_ok"], false);
    let state_refused = readiness(&available, &blocked, None);
    assert_eq!(state_refused["run_root_ok"], false);
    assert_eq!(state_refused["target_dir_ok"], true);
    let pin = pg_worker_core::cargo_build_target::Placement::legacy(blocked);
    let pinned = readiness(
        &available,
        &available,
        Some(serde_json::to_string(&pin).unwrap()),
    );
    assert_eq!(pinned["run_root_ok"], true);
    assert_eq!(pinned["target_dir_ok"], false);
    assert_eq!(std::fs::read(&blocker).unwrap(), b"keep this file");
    assert!(!available.parent().unwrap().exists());
    assert!(!temp.path().join("new-state").exists());
}

#[cfg(unix)]
#[path = "../../test_support/python.rs"]
mod test_python;

/// The Python review runner prepares an actual launch environment without Cargo admission.
#[cfg(unix)]
#[test]
fn review_launch_without_a_cargo_pin() {
    let temp = tempfile::tempdir().unwrap();
    let mut command = test_python::command();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    let helper = std::path::Path::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    let path = std::env::join_paths(
        std::iter::once(helper.parent().unwrap().to_owned())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let wrapper = temp.path().join("sccache");
    pg_worker_core::executable_test_support::write_private_executable(&wrapper, "#!/bin/sh\n");
    command
        .env_clear()
        .env("PATH", path)
        .env("PYTHONPATH", source)
        .env("PLANGRAPH_BIN", helper);
    let output = command
        .current_dir(temp.path())
        .env("HOME", temp.path())
        .env("XDG_CONFIG_HOME", temp.path().join("config"))
        .env("CLAUDE_CONFIG_DIR", temp.path().join("claude"))
        .env("RUSTC_WRAPPER", wrapper)
        .env("SCCACHE_DIR", temp.path().join("cache"))
        .env("SCCACHE_CACHE_SIZE", "12G")
        .env("PLANGRAPH_RUST_BUILD_INCREMENTAL", "false")
        .env("TEST_UNLISTED", "fixture")
        .env("PLANGRAPH_BUILD_MOUNTS", temp.path())
        .env("cargo_target_dir", temp.path().join("ambient"))
        .env("CARGO_BUILD_BUILD_DIR", temp.path().join("ambient-build"))
        .env("PLANGRAPH_CARGO_TARGET_DIR", temp.path().join("ambient-pg"))
        .args([
            "-c",
            r#"
import asyncio, json, os
from plangraph.spawner.launch_spec import _LaunchOwned
from plangraph.spawner.runner import SpawnerRunner
os.environ.pop('LC_CTYPE', None)
async def prepare():
    runner = SpawnerRunner(default_cwd=os.getcwd())
    runner._child_envs = _LaunchOwned()
    job = await runner.spawn("Review the fixture", "claude-haiku-5-5", client="claude",
                             role="review", dry_run=True, prepare_launch=True, gateway_online=False)
    env = runner._child_envs[job.job_id]
    return dict(status=job.status, fields=list(env), incremental=env.get('CARGO_INCREMENTAL'), values_ok=all(
        env.get(k) == os.environ[k] for k in ('HOME', 'CLAUDE_CONFIG_DIR', 'XDG_CONFIG_HOME',
                                                 'RUSTC_WRAPPER', 'SCCACHE_CACHE_SIZE'))
        and env['PWD'] == os.getcwd() and env.get('SCCACHE_DIR') == os.environ.get('SCCACHE_DIR'))
print(json.dumps(asyncio.run(prepare())))
"#,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let fields = [
        "CARGO_INCREMENTAL",
        "CLAUDE_CODE_SHELL",
        "CLAUDE_CONFIG_DIR",
        "HOME",
        "PATH",
        "PWD",
        "RUSTC_WRAPPER",
        "SCCACHE_CACHE_SIZE",
        "SCCACHE_DIR",
        "XDG_CONFIG_HOME",
    ];
    assert_eq!(
        result,
        serde_json::json!({"status":"dry_run", "fields":fields, "incremental":"0", "values_ok":true})
    );
}

#[cfg(unix)]
#[test]
fn python_build_target_agrees_with_rust() {
    let temp = tempfile::tempdir().unwrap();
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let binary = env!("CARGO_BIN_EXE_pg-spawnd");
    for (config, mounts) in [
        ("", ""),
        ("relative target", ""),
        ("", "relative-a:relative-b"),
    ] {
        let configure = |cmd: &mut Command| {
            cmd.current_dir(temp.path())
                .env("HOME", temp.path())
                .env("XDG_CONFIG_HOME", temp.path().join("config"))
                .env("PLANGRAPH_BUILD_MOUNTS", mounts)
                .env_remove("PLANGRAPH_DISK_MIN_FREE_PERCENT")
                .env_remove("PLANGRAPH_ADMITTED_CARGO_TARGET")
                .env_remove("PLANGRAPH_CARGO_TARGET_DIR");
            if !config.is_empty() {
                cmd.env("PLANGRAPH_CARGO_TARGET_DIR", config);
            }
        };
        let mut rust = Command::new(binary);
        configure(&mut rust);
        let rust = rust.args(["host", "build-target"]).output().unwrap();
        let mut python = test_python::command();
        configure(&mut python);
        let python = python.env("PYTHONPATH", repo.join("src")).env("PLANGRAPH_TEST_SPAWND", binary)
            .args(["-c", r#"
import os, sys
from unittest.mock import patch
from plangraph.spawner.host_ready import shared_cargo_target
with patch('plangraph.spawner.host_ready_source.build_target_binary', return_value=os.environ['PLANGRAPH_TEST_SPAWND']):
    try:
        print(shared_cargo_target())
    except OSError as exc:
        sys.exit(str(exc))
"#]).output().unwrap();
        assert_eq!(
            python.status.success(),
            rust.status.success(),
            "{python:?} {rust:?}"
        );
        if mounts.is_empty() {
            let row: serde_json::Value = serde_json::from_slice(&rust.stdout).unwrap();
            assert_eq!(
                String::from_utf8_lossy(&python.stdout).trim_end(),
                row["primary"].as_str().unwrap()
            );
        } else {
            assert_eq!(rust.status.code(), Some(2));
            assert!(rust.stdout.is_empty());
            assert_eq!(python.stderr, rust.stderr);
            assert_eq!(
                String::from_utf8_lossy(&rust.stderr),
                "disk_low: no work mount meets 5 GiB and 10% free (relative-a: invalid mount path; relative-b: invalid mount path)\n"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn work_disk_cli_and_native_writer_name_the_unavailable_mount() {
    let temp = tempfile::tempdir().unwrap();
    let mount = temp.path().join("offline");
    let binary = env!("CARGO_BIN_EXE_pg-spawnd");
    let command = || {
        let mut cmd = Command::new(binary);
        cmd.env("HOME", temp.path())
            .env("XDG_CONFIG_HOME", temp.path().join("config"))
            .env("PLANGRAPH_WORKTREE_MOUNTS", &mount)
            .env_remove("PLANGRAPH_DISK_MIN_FREE_PERCENT");
        cmd
    };
    let invalid = command()
        .env("PLANGRAPH_DISK_MIN_FREE_PERCENT", "abc")
        .args(["host", "work-disk"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&invalid.stderr).trim(),
        "disk_low: invalid free percentage"
    );
    let output = command().args(["host", "work-disk"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let reason = String::from_utf8(output.stderr).unwrap();
    assert!(reason.starts_with("disk_low:"));
    assert!(reason.contains(mount.to_str().unwrap()));

    let run = temp.path().join("runs/run-fixture");
    std::fs::create_dir_all(&run).unwrap();
    let record = run.join("record.json");
    let request = run.join("request.json");
    std::fs::write(
        &request,
        serde_json::json!({
            "record": {"repo": temp.path(), "run_id": "run-fixture"},
            "record_path": record,
        })
        .to_string(),
    )
    .unwrap();
    let native = command()
        .arg("native-writer")
        .arg(request)
        .output()
        .unwrap();
    assert!(native.status.success(), "{native:?}");
    let row: serde_json::Value = serde_json::from_slice(&std::fs::read(record).unwrap()).unwrap();
    assert_eq!(row["status"], "refused");
    assert_eq!(row["exit_code"], 8);
    assert_eq!(row["reason"], reason.trim());
    assert!(!run.join("worktree").exists());
}

#[test]
fn wsl_cache_guard_exposes_the_host_command_and_refuses_zero() {
    let help = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args(["host", "wsl-cache-guard", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success(), "{help:?}");
    assert!(String::from_utf8_lossy(&help.stdout).contains("--min-free-mb"));
    let invalid = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args(["host", "wsl-cache-guard", "--min-free-mb", "0"])
        .output()
        .unwrap();
    assert!(!invalid.status.success(), "{invalid:?}");
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("positive integer"));
}

/// A direct launch uses the receiving host profile even with a stale legacy pin.
#[cfg(unix)]
#[test]
fn native_admission_consults_target_profile_without_service_environment() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let config = root.join("config/plangraph");
    let profiles = root.join("configuration/hosts");
    let run = root.join("state/runs/run-profile");
    for directory in [&config, &profiles, &run] {
        std::fs::create_dir_all(directory).unwrap();
    }
    std::fs::write(
        config.join("hosts.json"),
        serde_json::json!({"self":"target-worker", "hosts":[{
            "id":"target-worker", "roles":["implement"], "repos":{"plangraph":{"root":root}}
        }]})
        .to_string(),
    )
    .unwrap();
    let offline = root.join("offline-drive");
    let profile = profiles.join("target-worker.toml");
    std::fs::write(
        &profile,
        format!(
            "host = 'target-worker'\n[[drives]]\npath = '{}'\nroles = ['build']\norder = 1\n",
            offline.display()
        ),
    )
    .unwrap();
    let record = run.join("record.json");
    let request = run.join("native-request.json");
    std::fs::write(
        &request,
        serde_json::json!({
            "record":{"host":"target-worker", "repo": root, "run_id":"run-profile"},
            "record_path":record,
            "cargo_build":pg_worker_core::cargo_build_target::Placement::legacy(root.join("legacy")),
        })
        .to_string(),
    )
    .unwrap();
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .args(args)
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env_remove("PLANGRAPH_BUILD_MOUNTS")
            .env_remove("PLANGRAPH_WORKTREE_MOUNTS")
            .env("PLANGRAPH_HOST_NAME", "ambient-worker")
            .env_remove("PG_TEST_BUILD_MOUNT")
            .env_remove("PLANGRAPH_CARGO_TARGET_DIR")
            .env_remove("PLANGRAPH_DISK_MIN_FREE_PERCENT")
            .output()
            .unwrap()
    };
    let refused = || {
        let output = invoke(&["native-writer", request.to_str().unwrap()]);
        assert!(output.status.success(), "{output:?}");
        let row: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
        assert_eq!(row["status"], "refused", "{row}");
        assert_eq!(row["exit_code"], 8);
        row["reason"].as_str().unwrap().to_owned()
    };
    let reason = refused();
    assert!(reason.contains(offline.to_str().unwrap()), "{reason}");
    let probe = invoke(&["host", "build-target"]);
    assert_eq!(probe.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&probe.stderr).contains(offline.to_str().unwrap()));
    std::fs::remove_file(profile).unwrap();
    let reason = refused();
    assert!(reason.contains("target-worker"), "{reason}");
    assert!(reason.contains("PLANGRAPH_BUILD_MOUNTS"), "{reason}");
    let probe = invoke(&["host", "build-target"]);
    assert_eq!(probe.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&probe.stderr).contains("PLANGRAPH_BUILD_MOUNTS"));
    assert!(!run.join("worktree").exists());
    assert!(!root.join("legacy").exists());
}

/// Both host readiness commands leave the physical host's round-robin cursor untouched.
#[cfg(target_os = "linux")]
#[test]
fn host_readiness_commands_do_not_advance_build_placement() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let mount = root.join("build");
    let config = root.join("config/plangraph");
    let profiles = root.join("configuration/hosts");
    let state = root.join("state");
    for dir in [&mount, &config, &profiles] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(
        config.join("hosts.json"),
        serde_json::json!({
            "self": "fixture", "hosts": [{"id": "fixture", "repos": {"plangraph": {"root": root}}}]
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(profiles.join("fixture.toml"), format!(
        "host = 'fixture'\n[selection]\nbuild = 'round-robin'\n[[drives]]\npath = '{}'\nroles = ['build']\norder = 1\n",
        mount.display()
    )).unwrap();
    for verb in ["build-target", "startup-writability"] {
        let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .args(["host", verb])
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", &state)
            .env("PG_TEST_BUILD_MOUNT", &mount)
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .env_remove("PLANGRAPH_BUILD_MOUNTS")
            .env_remove("PLANGRAPH_ADMITTED_CARGO_TARGET")
            .env_remove("PLANGRAPH_DISK_MIN_FREE_PERCENT")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        if verb == "build-target" {
            assert_eq!(report["mount"], serde_json::json!(mount));
        } else {
            assert_eq!(report["target_dir_ok"], true);
        }
        assert!(!state.join("plangraph/host-profile-cursor").exists());
    }
}
