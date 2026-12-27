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
    assert_eq!(plan["steps"][0]["argv"], json!(["spawn"]));
    let remaining = plan["steps"][0]["env"][UNTIL]
        .as_str()
        .unwrap()
        .strip_prefix("00000000-0000-0000-0000-000000000000:12.34:")
        .unwrap();
    assert!((80.0..88.0).contains(&remaining.parse::<f64>().unwrap()));
}
