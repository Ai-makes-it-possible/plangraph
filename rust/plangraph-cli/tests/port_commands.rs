use std::io::Write;
use std::process::{Command, Stdio};

#[cfg(unix)]
#[path = "../../test_support/python.rs"]
mod test_python;

/// The Windows planner uses the landing CLI and wraps a missing executable in its refusal type.
#[cfg(unix)]
#[test]
fn windows_replay_does_not_require_the_private_projection_resolver() {
    let output = test_python::command()
        .env("PLANGRAPH_BIN", env!("CARGO_BIN_EXE_plangraph"))
        .env_remove("PLANGRAPH_TEST_FLEET_SPAWND")
        .arg("-c")
        .arg(
            r#"
import os
import sys
from unittest.mock import patch
sys.path.insert(0, sys.argv[1])
from merge_batch_plan import windows_commands
from merge_batch_util import MergeBatchError

workflow = "jobs:\n  rust: {steps: []}\n"
with patch("plangraph.fleet_snapshot._projection_binary", side_effect=RuntimeError("helper absent")):
    for binary, reason in [(os.environ["PLANGRAPH_BIN"], "no Windows job"),
                           ("./missing-fixture-binary", "cannot run")]:
        os.environ["PLANGRAPH_BIN"] = binary
        with patch("shutil.which", return_value=None):
            try:
                windows_commands(workflow)
            except MergeBatchError as exc:
                assert reason in str(exc), exc
            else:
                raise AssertionError("workflow was not refused")
"#,
        )
        .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// Keep the Linux scheduler contract and exercise the Windows bridge on the same host.
#[cfg(unix)]
#[test]
fn watchdog_scheduler_uses_systemd_or_the_native_installer() {
    let fixture = tempfile::tempdir().unwrap();
    let checkout = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let output = test_python::command()
        .env("XDG_CONFIG_HOME", fixture.path().join("config"))
        .env_remove("PLANGRAPH_BIN")
        .env_remove("PLANGRAPH_PROBE_HOSTS")
        .env_remove("PLANGRAPH_PROBE_NOTIFY_CMD")
        .args([
            "-c",
            r#"
import json, sys
from pathlib import Path
from plangraph.spawner.stall_watchdog import install

fixture = Path(sys.argv[1])
calls = {}
for host in ("linux", "windows"):
    calls[host] = []
    install(host, fixture / host, python=sys.executable,
            run=lambda args, **kw: calls[host].append(list(map(str, args))))
try:
    install("linux", fixture / "invalid", root=fixture / "with space",
            run=lambda *args, **kw: sys.exit("unexpected scheduler call"))
except ValueError as error:
    assert "whitespace" in str(error), error
else:
    raise AssertionError("invalid checkout path accepted")
print(json.dumps(calls))
"#,
        ])
        .arg(fixture.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let calls: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let linux = fixture.path().join("linux");
    let read = |name| std::fs::read_to_string(linux.join(name)).unwrap();
    let service = read("plangraph-stall-watchdog.service");
    assert!(service.contains("plangraph.spawner.stall_watchdog"));
    assert!(service
        .lines()
        .any(|line| line == format!("WorkingDirectory={}", checkout.display())));
    assert!(!service.contains(&checkout.join("src/src").display().to_string()));
    assert!(read("plangraph-stall-watchdog.timer").contains("OnUnitActiveSec=120"));
    let remote = read("plangraph-remote-probe.service");
    assert!(remote.contains(&format!(
        "Environment=\"PLANGRAPH_PROBE_ROOT={}\"",
        checkout.display()
    )));
    assert!(remote.contains(&format!(
        "EnvironmentFile=-\"{}/config/plangraph/watchdog.env\"",
        fixture.path().display()
    )));
    let linux_calls = calls["linux"].as_array().unwrap();
    for argv in [
        serde_json::json!([
            "systemctl",
            "--user",
            "enable",
            "--now",
            "plangraph-stall-watchdog.timer"
        ]),
        serde_json::json!([
            "systemctl",
            "--user",
            "disable",
            "--now",
            "plangraph-remote-probe.timer"
        ]),
    ] {
        assert!(linux_calls.contains(&argv), "{linux_calls:?}");
    }
    let windows = calls["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 1);
    let command = windows[0].as_array().unwrap();
    assert_eq!(
        &command[..3],
        &[
            serde_json::json!("plangraph"),
            serde_json::json!("windows-watchdog-install"),
            serde_json::json!(checkout)
        ]
    );
    assert_eq!(
        command[4],
        serde_json::json!(fixture.path().join("windows"))
    );
    assert_eq!(command[5], "enabled");
    let linux_bootstrap = std::fs::read_to_string(checkout.join("deploy/bootstrap.sh")).unwrap();
    let windows_bootstrap = std::fs::read_to_string(checkout.join("deploy/bootstrap.ps1")).unwrap();
    assert!(linux_bootstrap.contains("plangraph.spawner.stall_watchdog"));
    assert!(windows_bootstrap.contains("plangraph.spawner.stall_watchdog"));
    assert!(windows_bootstrap.contains("windows-watchdog-install"));
}

/// The installer pins a PATH hit and surfaces registration errors from both streams.
#[cfg(unix)]
#[test]
fn watchdog_install_resolves_command_names_and_preserves_diagnostics() {
    use pg_worker_core::executable_test_support::write_private_executable;
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("bin");
    let root = temp.path().join("checkout");
    std::fs::create_dir(&bin).unwrap();
    std::fs::create_dir_all(root.join("deploy/watchdog")).unwrap();
    std::fs::write(
        root.join("deploy/watchdog/watchdog.xml"),
        include_str!("../../../deploy/watchdog/watchdog.xml"),
    )
    .unwrap();
    let path_cli = bin.join("plangraph");
    write_private_executable(&path_cli, "#!/bin/sh\nexit 0\n");
    write_private_executable(root.join("plangraph"), "#!/bin/sh\nexit 9\n");
    write_private_executable(
        bin.join("schtasks"),
        "#!/bin/sh\nprintf 'invalid definition\\n'\nprintf 'access denied\\n' >&2\nexit 5\n",
    );
    let dest = temp.path().join("task");
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(&root)
        .env("PATH", &bin)
        .env("PLANGRAPH_BIN", "plangraph")
        .arg("windows-watchdog-install")
        .arg(&root)
        .arg("fixture-python")
        .arg(&dest)
        .arg("enabled")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("invalid definition"), "{stderr}");
    assert!(stderr.contains("access denied"), "{stderr}");
    let xml = std::fs::read(dest.join("plangraph-stall-watchdog.xml")).unwrap();
    let xml = String::from_utf16(
        &xml[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    assert!(
        xml.contains(&format!(
            "<Command>{}</Command>",
            path_cli.canonicalize().unwrap().display()
        )),
        "{xml}"
    );
}

/// The Python installer runs the selected Rust CLI even without a Plangraph on PATH.
#[cfg(unix)]
#[test]
fn watchdog_install_uses_the_configured_cli() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let fixture = tempfile::tempdir().unwrap();
    let state = fixture.path().join("state");
    let binary = test_python::cargo_binary("plangraph").expect("built Plangraph CLI");
    write_private_executable(fixture.path().join("schtasks"), "#!/bin/sh\nexit 0\n");

    let output = test_python::command()
        .env("PATH", fixture.path())
        .env("PLANGRAPH_BIN", &binary)
        .env("PLANGRAPH_SPAWN_STATE", &state)
        .args([
            "-m",
            "plangraph.spawner.stall_watchdog",
            "install",
            "--host",
            "windows",
        ])
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert!(state
        .join("watchdog/task/plangraph-stall-watchdog.xml")
        .is_file());
}

/// Legacy review records keep valid effort evidence and tolerate unavailable optional transport.
#[cfg(unix)]
#[test]
fn legacy_review_effort_keeps_valid_evidence_and_tolerates_transport_failures() {
    let bin = tempfile::tempdir().unwrap();
    let plangraph = std::env::var_os("NEXTEST_BIN_EXE_plangraph")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_plangraph").into());
    std::os::unix::fs::symlink(plangraph, bin.path().join("plangraph")).unwrap();
    let output = test_python::command()
        .env("PATH", bin.path())
        .args([
            "-c",
            r#"
import os
import subprocess
from unittest.mock import patch
from plangraph.spawner.item_key import annotate_item

def annotate(role, decision):
    record = {"role": role}
    annotate_item(record, {"item_key": "demo:FIXTURE", "effort_decision": decision})
    assert record["item_key"] == "demo:FIXTURE", record
    return record.get("effort_decision")

assert annotate("review", "D-6804") == "D-6804"
assert annotate("review", "x" * 8192) is None
assert annotate("review", {"invalid": True}) is None
assert annotate("implement", "D-6804") is None
with patch.object(subprocess, "run", side_effect=subprocess.TimeoutExpired("plangraph", 10)):
    assert annotate("review", "D-6804") is None
os.environ["PATH"] = ""
assert annotate("review", "D-6804") is None
"#,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The cleanup caller consumes a boolean on stdout for both outcomes.
#[test]
fn review_cleanup_owner_prints_the_bridge_boolean() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("cancelled");
    for (role, expected) in [("review", "true\n"), ("implement", "false\n")] {
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["review-cleanup-owner", role, "cancelled"])
            .arg(&marker)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    }
}

/// The overflow caller serializes an optional ref as a JSON string or null.
#[test]
fn overflow_placed_base_uses_the_transferred_ref_or_pinned_head() {
    let head = "a".repeat(40);
    for (input, expected) in [
        (r#""refs/heads/fixture""#, "refs/heads/fixture"),
        (r#""""#, head.as_str()),
        ("null", head.as_str()),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["overflow-placed-base", &head])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("{expected}\n")
        );
    }
}
