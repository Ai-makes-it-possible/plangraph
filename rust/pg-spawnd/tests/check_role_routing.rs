#![cfg(unix)]

#[path = "../../test_support/python.rs"]
mod test_python;

use pg_worker_core::{executable_test_support::write_ready_script, git_test_support};
use serde_json::{json, Value};
use std::{fs, path::Path};

fn check(root: &Path, preflight: &str) -> (Value, PathMarker) {
    let repo = root.join("repo");
    fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let output = git_test_support::command(&repo)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "--allow-empty", "-qm", "start"]);
    let head = git(&["rev-parse", "HEAD"]);
    let home = root.join("profile");
    let bin = home.join(".cargo/bin");
    fs::create_dir_all(&bin).unwrap();
    let local_bin = home.join(".local/bin");
    fs::create_dir_all(&local_bin).unwrap();
    let capture = root.join("target-in-child");
    write_ready_script(&local_bin, "plangraph", preflight);
    write_ready_script(
        &bin,
        "cargo",
        "#!/bin/sh\nprintf '%s' \"$CARGO_TARGET_DIR\" > \"$CHECK_CAPTURE\"\n",
    );
    let target = root.join("shared-build");
    let output = test_python::command()
        .args([
            "-c",
            r#"
import asyncio, json, os, shutil, sys
from pathlib import Path
from unittest.mock import patch
from plangraph import fleet_snapshot
from plangraph.spawner import host_ready, overflow
from plangraph.spawner.runner import SpawnerRunner, spawn_service

repo, head, binary, target, capture = sys.argv[1:]
system = Path.cwd() / 'system'
system.mkdir()
(system / 'git').symlink_to(shutil.which('git'))
os.environ['PATH'] = str(system)
os.environ['CHECK_CAPTURE'] = capture
with patch.object(overflow, 'repo_interpreter', return_value=sys.executable), \
     patch.object(overflow, 'registry_caps', return_value={}), \
     patch.object(host_ready, 'cargo_build', return_value={'primary': target}), \
     patch.object(fleet_snapshot, '_projection_binary', return_value=binary):
    supervisor = spawn_service(SpawnerRunner(), Path.cwd() / 'state')
    result = asyncio.run(supervisor._spawn(
        card={'sha': head, 'commands': [['cargo']]},
        role='check', cwd=repo, wait_seconds=None))
    print(json.dumps([result, supervisor.result(result['run_id'])]))
"#,
        ])
        .arg(&repo)
        .arg(&head)
        .arg(env!("CARGO_BIN_EXE_pg-spawnd"))
        .arg(&target)
        .arg(&capture)
        .env("HOME", home)
        .env("XDG_STATE_HOME", root.join("xdg"))
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (
        serde_json::from_slice(&output.stdout).unwrap(),
        (capture, target, head),
    )
}

type PathMarker = (std::path::PathBuf, std::path::PathBuf, String);

#[test]
fn check_role_discovers_cargo_on_bare_path_and_keeps_the_shared_target() {
    let dir = tempfile::tempdir().unwrap();
    let (value, (capture, target, head)) = check(dir.path(), "#!/bin/sh\nexit 0\n");
    assert_eq!(value[0]["status"], "completed", "{}", value[0]["error"]);
    assert_eq!(value[0]["head_sha"], head);
    assert_eq!(value[0]["check_preflight"], "ok");
    assert_eq!(value[0]["chosen_leg"], Value::Null);
    assert_eq!(value[1]["status"], "completed");
    assert_eq!(
        fs::read_to_string(capture).unwrap(),
        target.to_str().unwrap()
    );
}

#[test]
fn check_role_refuses_preflight_before_cargo_is_launched() {
    let dir = tempfile::tempdir().unwrap();
    let (value, (capture, _, _)) = check(
        dir.path(),
        "#!/bin/sh\nprintf 'env check failed: toolchain: fixture\\n' >&2\nexit 20\n",
    );
    assert_eq!(value[0]["status"], "refused", "{}", value[0]["error"]);
    assert_eq!(value[0]["exit_code"], 20);
    assert_eq!(value[0]["check_preflight"], "failed:toolchain");
    assert_eq!(value[1]["status"], "refused");
    assert!(!capture.exists());
}
