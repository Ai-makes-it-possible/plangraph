use std::process::Command;

#[test]
fn fixround_absent_landing_cli_uses_the_unsupported_journal_status() {
    let state = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .arg("launch-landing-journal")
        .arg(state.path().join("missing-plangraph"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}

#[cfg(unix)]
#[test]
fn fixround_landing_journal_preserves_the_helpers_result_and_streams() {
    use std::{io::Write, process::Stdio};

    let state = tempfile::tempdir().unwrap();
    let helper = state.path().join("plangraph");
    pg_worker_core::executable_test_support::write_private_executable(
        &helper,
        "#!/bin/sh\n[ \"$1 $2\" = 'landing journal' ] || exit 9\nIFS= read -r payload\n[ \"$payload\" = '{\"action\":\"preflight\"}' ] || exit 8\nprintf '{\"problems\":[]}\\n'\n",
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .arg("launch-landing-journal")
        .arg(helper)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"action\":\"preflight\"}\n")
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"{\"problems\":[]}\n");
}

#[cfg(unix)]
#[test]
fn journal_launcher_passes_the_legacy_wire_to_the_existing_landing_fixture() {
    use std::{io::Write, process::Stdio};
    let state = tempfile::tempdir().unwrap();
    let helper = state.path().join("plangraph");
    pg_worker_core::executable_test_support::write_private_executable(
        &helper,
        "#!/bin/sh\n[ \"$1 $2\" = 'landing journal' ] || exit 9\ncat\nexit 7\n",
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args(["launch-landing-journal"])
        .arg(helper)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let ticket = serde_json::json!({"batch_key":"fixture","head":"a".repeat(40),"ready":true});
    let input = serde_json::json!({"action":"acquire","repo":{"repo":"example/project","ticket":ticket},"owner":"a".repeat(32)});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(7));
    let frame: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(frame["repo"], "example/project");
    let envelope: serde_json::Value = serde_json::from_str(
        frame["owner"]
            .as_str()
            .unwrap()
            .strip_prefix("pg-fifo:")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(envelope["ticket"], ticket);
    assert_eq!(envelope["owner"], "a".repeat(32));
}
