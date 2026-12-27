use super::*;

/// Staging that spent the deadline never sends the writer launch.
#[test]
fn an_elapsed_forward_deadline_does_not_contact_the_target() {
    let mut output = Vec::new();
    forward_with(
        &mut output,
        "BEGIN",
        "END",
        "run-fixture",
        Duration::ZERO,
        || panic!("an expired launch reached SSH"),
    )
    .unwrap();
    assert!(String::from_utf8(output)
        .unwrap()
        .contains("\"status\":\"refused\""));
}

/// A missing reply keeps the run ID sent in the request.
#[test]
fn an_unreadable_forward_receipt_keeps_the_target_identity() {
    let mut output = Vec::new();
    forward_with(
        &mut output,
        "BEGIN",
        "END",
        "run-fixture",
        Duration::from_secs(10),
        || Ok((255, b"BEGIN\n".to_vec(), String::new())),
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(valid_receipt(&output, "BEGIN", "END"));
    let row: Value = serde_json::from_str(output.lines().nth(1).unwrap()).unwrap();
    assert_eq!(row["run_id"], "run-fixture");
    assert_eq!(row["receipt_outstanding"], true);
}

/// A bracketed rejection without a run ID leaves no remote owner to wait for.
#[test]
fn a_forwarded_parameter_refusal_has_no_owner() {
    let mut output = Vec::new();
    let reply = b"BEGIN\n{\"status\":\"refused\",\"refusal\":\"ParameterRefused\"}\nEND\n";
    forward_with(
        &mut output,
        "BEGIN",
        "END",
        "run-fixture",
        Duration::from_secs(10),
        || Ok((2, reply.to_vec(), String::new())),
    )
    .unwrap();
    assert_eq!(output, reply);
}

/// The WSL relay samples the guest and puts the bound budget in its step environment.
#[cfg(unix)]
#[test]
fn wsl_forward_binds_the_guest_clock_sample() {
    let remote = "wsl.exe --distribution fixture --exec /usr/bin/env PATH=/usr/bin pg-spawnd steps";
    let step = json!({"env":{(UNTIL):"90","PYTHONPATH":"/fixture/src"},"argv":["spawn"]});
    let body = json!({"cwd":"/fixture","steps":[step]}).to_string();
    let (command, body) = launch_payload(
        remote,
        Some(&body),
        &step,
        "90",
        Instant::now() + Duration::from_secs(90),
        |probe| {
            assert_eq!(probe, remote);
            let mut reply = Command::new("printf");
            reply.args(["%s\n", "00000000-0000-0000-0000-000000000000", "12.34 2.34"]);
            reply
        },
    )
    .unwrap();
    assert_eq!(command, remote);
    let plan: Value = serde_json::from_str(&body.unwrap()).unwrap();
    assert_eq!(plan["cwd"], "/fixture");
    assert_eq!(
        plan["steps"][0]["argv"],
        json!(["/bin/sh", "-c", CHECK_AND_LAUNCH, "sh", "spawn"])
    );
    let cutoff = plan["steps"][0]["env"][UNTIL].as_str().unwrap();
    let remaining = cutoff
        .strip_prefix("00000000-0000-0000-0000-000000000000:12.34:")
        .unwrap();
    assert!((80.0..88.0).contains(&remaining.parse::<f64>().unwrap()));

    let boot = "00000000-0000-0000-0000-000000000000";
    let sampled = Duration::from_millis(12_340);
    let outer = Duration::from_secs(90);
    for delay in [Duration::ZERO, Duration::from_secs(50)] {
        let at_launch = target_remaining_at(cutoff, boot, sampled + delay).unwrap();
        assert!(delay + at_launch <= outer - TRANSPORT_MARGIN);
    }
    assert!(target_remaining_at(cutoff, boot, sampled + outer).is_none());
}

#[cfg(unix)]
#[test]
fn launch_refuses_an_adapter_replaced_at_interpreter_start() {
    use pg_worker_core::executable_test_support::{spawn, write_script};
    use std::{fs, process::Stdio};

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source with spaces");
    let adapter = source.join("plangraph/spawner/overflow.py");
    fs::create_dir_all(adapter.parent().unwrap()).unwrap();
    fs::write(source.join("plangraph/__init__.py"), []).unwrap();
    let compatible = "def native_spawn():\n    return dict(admission_until=1, starter_pid=2, forwarded_run_id=3)\n";
    let previous = "def native_spawn(): pass\n";
    fs::write(
        adapter.with_file_name("cli.py"),
        "def main(): print('launched')\nif __name__ == '__main__': main()\n",
    )
    .unwrap();
    let writer = write_script(
        dir.path(),
        "writer",
        r#"#!/bin/sh
if [ "$SWAP" = 1 ]; then mv "$ADAPTER.previous" "$ADAPTER"; fi
exec python3 "$@"
"#,
    );
    let launch = |swap: &str| {
        fs::write(&adapter, compatible).unwrap();
        fs::write(adapter.with_extension("py.previous"), previous).unwrap();
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", CHECK_AND_LAUNCH, "sh"])
            .arg(&writer)
            .args(["-m", "plangraph.spawner.cli"])
            .env("PYTHONPATH", &source)
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("ADAPTER", &adapter)
            .env("SWAP", swap)
            .env(RUN_ID, "run-fixture")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        spawn(&mut command).unwrap().wait_with_output().unwrap()
    };
    let accepted = launch("0");
    assert!(accepted.status.success(), "{accepted:?}");
    assert_eq!(accepted.stdout, b"launched\n");

    let refused = launch("1");
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    let row: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(row["status"], "refused");
    assert_eq!(row["run_id"], "run-fixture");
}
